//! The arithmetic of the erasure codec, with the SIMD instructions of the processor.
//!
//! `reed-solomon-erasure` looks up one byte at a time, and so does this where there is no SIMD. Its own SIMD code is C that is built
//! for Haswell, and a binary with it stops on an x86-64 processor without AVX2. Here the
//! processor is asked when the program runs.

use std::sync::LazyLock;

use reed_solomon_erasure::galois_8;

/// GF(2^8) as `reed-solomon-erasure` defines it. Only the work on slices differs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field;

impl reed_solomon_erasure::Field for Field {
    const ORDER: usize = 256;
    type Elem = u8;

    fn add(a: u8, b: u8) -> u8 {
        galois_8::add(a, b)
    }
    fn mul(a: u8, b: u8) -> u8 {
        galois_8::mul(a, b)
    }
    fn div(a: u8, b: u8) -> u8 {
        galois_8::div(a, b)
    }
    fn exp(a: u8, n: usize) -> u8 {
        galois_8::exp(a, n)
    }
    fn zero() -> u8 {
        0
    }
    fn one() -> u8 {
        1
    }
    fn nth_internal(n: usize) -> u8 {
        n as u8
    }
    fn mul_slice(c: u8, input: &[u8], out: &mut [u8]) {
        out.fill(0);
        mul_add(c, input, out);
    }
    fn mul_slice_add(c: u8, input: &[u8], out: &mut [u8]) {
        mul_add(c, input, out);
    }
}

/// For each constant, its products with the 16 values of the low half of a byte and of the high
/// half. A product with the byte is the xor of the two. One instruction looks up 16 or 32.
static PRODUCTS: LazyLock<[([u8; 16], [u8; 16]); 256]> = LazyLock::new(|| {
    let row = |c, shift| std::array::from_fn(|half| galois_8::mul(c, (half as u8) << shift));
    std::array::from_fn(|c| (row(c as u8, 0), row(c as u8, 4)))
});

/// `out[i] ^= c * input[i]`
fn mul_add(c: u8, input: &[u8], out: &mut [u8]) {
    assert_eq!(input.len(), out.len());
    let (low, high) = &PRODUCTS[usize::from(c)];
    let done = simd::mul_add(low, high, input, out);
    mul_add_by_byte(c, &input[done..], &mut out[done..]);
}

/// The end of a slice, or all of it where there is no SIMD. One lookup for each byte, as in
/// `reed-solomon-erasure`, and four bytes in a round, without which it takes longer.
fn mul_add_by_byte(c: u8, input: &[u8], out: &mut [u8]) {
    let products = &galois_8::MUL_TABLE[usize::from(c)];
    let (fours, rest) = input.as_chunks::<4>();
    let (out_fours, out_rest) = out.as_chunks_mut::<4>();
    for (i, o) in fours.iter().zip(out_fours) {
        for (i, o) in i.iter().zip(o) {
            *o ^= products[usize::from(*i)];
        }
    }
    for (i, o) in rest.iter().zip(out_rest) {
        *o ^= products[usize::from(*i)];
    }
}

#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;

    /// Returns how many bytes it did.
    pub fn mul_add(low: &[u8; 16], high: &[u8; 16], input: &[u8], out: &mut [u8]) -> usize {
        if !is_x86_feature_detected!("avx2") {
            return 0;
        }
        // SAFETY: the processor has AVX2.
        unsafe { avx2(low, high, input, out) }
    }

    #[target_feature(enable = "avx2")]
    fn avx2(low: &[u8; 16], high: &[u8; 16], input: &[u8], out: &mut [u8]) -> usize {
        // SAFETY: a `[u8; 16]` has the 16 bytes that are read.
        let table = |t: &[u8; 16]| unsafe {
            _mm256_broadcastsi128_si256(_mm_loadu_si128(t.as_ptr().cast()))
        };
        let (low, high) = (table(low), table(high));
        let half = _mm256_set1_epi8(15);
        let (input, _) = input.as_chunks::<32>();
        let (out, _) = out.as_chunks_mut::<32>();
        for (i, o) in input.iter().zip(out.iter_mut()) {
            // SAFETY: both chunks have the 32 bytes that are read and written.
            unsafe {
                let i = _mm256_loadu_si256(i.as_ptr().cast());
                let l = _mm256_shuffle_epi8(low, _mm256_and_si256(i, half));
                let h = _mm256_and_si256(_mm256_srli_epi64::<4>(i), half);
                let product = _mm256_xor_si256(l, _mm256_shuffle_epi8(high, h));
                let sum = _mm256_xor_si256(product, _mm256_loadu_si256(o.as_ptr().cast()));
                _mm256_storeu_si256(o.as_mut_ptr().cast(), sum);
            }
        }
        input.len().min(out.len()) * 32
    }
}

#[cfg(target_arch = "aarch64")]
mod simd {
    use std::arch::aarch64::*;

    /// Returns how many bytes it did. Every AArch64 processor that runs `std` has NEON.
    pub fn mul_add(low: &[u8; 16], high: &[u8; 16], input: &[u8], out: &mut [u8]) -> usize {
        let (input, _) = input.as_chunks::<16>();
        let (out, _) = out.as_chunks_mut::<16>();
        // SAFETY: NEON is there, and every array has the 16 bytes that are read and written.
        unsafe {
            let (low, high) = (vld1q_u8(low.as_ptr()), vld1q_u8(high.as_ptr()));
            for (i, o) in input.iter().zip(out.iter_mut()) {
                let i = vld1q_u8(i.as_ptr());
                let l = vqtbl1q_u8(low, vandq_u8(i, vdupq_n_u8(15)));
                let h = vqtbl1q_u8(high, vshrq_n_u8::<4>(i));
                let sum = veorq_u8(vld1q_u8(o.as_ptr()), veorq_u8(l, h));
                vst1q_u8(o.as_mut_ptr(), sum);
            }
        }
        input.len().min(out.len()) * 16
    }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
mod simd {
    pub fn mul_add(_: &[u8; 16], _: &[u8; 16], _: &[u8], _: &mut [u8]) -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slice_gives_the_same_bytes_as_one_byte_at_a_time() {
        let input: Vec<u8> = (0..300u32).map(|i| (i * 167 + i / 256) as u8).collect();
        let before: Vec<u8> = (0..300u32).map(|i| (i * 91 + 5) as u8).collect();
        for mul_add in [mul_add, mul_add_by_byte] {
            for c in 0..=255 {
                // Every place in a register that the slice can end at, and one that it starts at.
                for (from, to) in (0..=99).map(|to| (0, to)).chain([(1, 300)]) {
                    let mut out = before.clone();
                    mul_add(c, &input[from..to], &mut out[from..to]);
                    for at in 0..300 {
                        let product = galois_8::mul(c, input[at]);
                        let changed = (from..to).contains(&at);
                        let expected = before[at] ^ if changed { product } else { 0 };
                        assert_eq!(out[at], expected, "{c} * [{from}..{to}] at {at}");
                    }
                }
            }
        }
    }
}
