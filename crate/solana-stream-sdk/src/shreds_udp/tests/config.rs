//! What a receiver can be told.

use crate::shreds_udp::{
    config::ShredsUdpConfig,
    state::{RecoveryMode, ShredValidation, ShredsUdpState},
};

#[test]
fn recovery_mode_requires_an_explicit_supported_value() {
    assert_eq!(
        "recover".parse::<RecoveryMode>().unwrap(),
        RecoveryMode::default()
    );
    assert_eq!(
        "data-only".parse::<RecoveryMode>().unwrap(),
        RecoveryMode::DataOnly
    );
    for value in ["", "false", "dataonly"] {
        assert!(value.parse::<RecoveryMode>().is_err(), "{value:?}");
    }
    let cfg = ShredsUdpConfig {
        require_code_match: true,
        ..Default::default()
    };
    assert!(ShredsUdpState::new_with_recovery_mode(
        &cfg,
        ShredValidation::default(),
        RecoveryMode::DataOnly,
    )
    .is_err());
    assert_eq!(
        ShredsUdpState::new(&cfg).recovery_mode(),
        RecoveryMode::Recover
    );
}

#[test]
fn describe_does_not_log_the_rpc_credential() {
    let cfg = ShredsUdpConfig {
        rpc_endpoint: "https://edge.erpc.global?api-key=SECRET".to_string(),
        ..ShredsUdpConfig::default()
    };
    let described = cfg.describe();
    assert!(
        !described.contains("SECRET"),
        "the RPC credential reached the log line: {described}"
    );
    assert!(
        described.contains("rpc=https://edge.erpc.global/…"),
        "{described}"
    );
}
