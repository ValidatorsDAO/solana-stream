//! TLS 1.3 root store and optional pinned Ed25519 certificate verification for Shreds QUIC v1.

use std::sync::Arc;

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, RootCertStore, SignatureScheme,
};

/// ASN.1 DER `AlgorithmIdentifier` for `id-Ed25519` (OID `1.3.101.112`, RFC 8410).
const ED25519_ALGORITHM: [u8; 7] = [0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70];

/// Builds a TLS 1.3 [`RootCertStore`] combining Mozilla's `webpki-roots` bundle with any native
/// platform CA roots discovered via `rustls-native-certs`.
pub(crate) fn default_root_store() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in rustls_native_certs::load_native_certs().certs {
        let _ = roots.add(cert);
    }
    roots
}

/// Extracts the 32-byte Ed25519 public key from a DER X.509 certificate's
/// `TBSCertificate.subjectPublicKeyInfo` by walking strict ASN.1 DER TLVs.
pub(crate) fn extract_spki_ed25519_pubkey(certificate: &[u8]) -> Option<[u8; 32]> {
    let (cert_seq, outer_rest) = read_der_tlv(certificate, 0x30)?;
    if !outer_rest.is_empty() {
        return None;
    }
    let (mut tbs, _) = read_der_tlv(cert_seq, 0x30)?;
    if tbs.first() == Some(&0xa0) {
        tbs = read_der_tlv(tbs, 0xa0)?.1;
    }
    // RFC 5280 TBSCertificate: serialNumber (INTEGER), signature, issuer, validity, subject
    for tag in [0x02, 0x30, 0x30, 0x30, 0x30] {
        tbs = read_der_tlv(tbs, tag)?.1;
    }
    let (spki, _) = read_der_tlv(tbs, 0x30)?;
    let alg = spki.get(..ED25519_ALGORITHM.len())?;
    if alg != ED25519_ALGORITHM {
        return None;
    }
    let (bits, spki_rest) = read_der_tlv(&spki[ED25519_ALGORITHM.len()..], 0x03)?;
    if !spki_rest.is_empty() || bits.len() != 33 || bits[0] != 0 {
        return None;
    }
    bits[1..].try_into().ok()
}

fn read_der_tlv(input: &[u8], expected_tag: u8) -> Option<(&[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    if tag != expected_tag {
        return None;
    }
    let (&first_len, rest) = rest.split_first()?;
    let (len, rest) = match first_len {
        0x00..=0x7f => (usize::from(first_len), rest),
        0x81 => {
            let (&b, rest) = rest.split_first()?;
            if b < 0x80 {
                return None;
            }
            (usize::from(b), rest)
        }
        0x82 => {
            let bytes = rest.get(..2)?;
            let n = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
            if n < 0x0100 {
                return None;
            }
            (n, &rest[2..])
        }
        _ => return None,
    };
    if rest.len() < len {
        return None;
    }
    Some(rest.split_at(len))
}

#[derive(Debug)]
pub(crate) struct SelfSignedEd25519Verifier {
    pub(crate) provider: Arc<CryptoProvider>,
    pub(crate) pinned: Option<[u8; 32]>,
}

impl ServerCertVerifier for SelfSignedEd25519Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let Some(actual_pubkey) = extract_spki_ed25519_pubkey(end_entity.as_ref()) else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        };
        if let Some(expected) = &self.pinned {
            if &actual_pubkey != expected {
                return Err(rustls::Error::InvalidCertificate(
                    rustls::CertificateError::ApplicationVerificationFailure,
                ));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}
