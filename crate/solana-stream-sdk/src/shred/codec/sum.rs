//! Sums of shards, each multiplied by a factor, with the SIMD instructions of the processor.
//!
//! The processor is asked when the program runs, so a binary runs where AVX2 is missing.

use std::sync::LazyLock;

use super::{multiply, HALF};

/// How many sums are made at once. They share the work on the bytes of a shard.
const ROWS: usize = 4;

/// How many bytes the widest register holds.
const WIDTH: usize = 32;

/// The product of every two bytes.
static PRODUCTS: LazyLock<Box<[[u8; 256]; 256]>> = LazyLock::new(|| {
    let row = |a| std::array::from_fn(|b| multiply(a, b as u8));
    let rows: Vec<[u8; 256]> = (0..=255).map(row).collect();
    rows.try_into().expect("256 rows")
});

/// For each factor, its products with the 16 values of the low half of a byte and of the high
/// half. A product with the byte is the xor of the two. One instruction looks up 16 or 32.
type Halves = [[u8; 16]; 2];
static HALVES: LazyLock<[Halves; 256]> = LazyLock::new(|| {
    std::array::from_fn(|factor| {
        [0, 4].map(|shift| std::array::from_fn(|half| PRODUCTS[factor][half << shift]))
    })
});

/// `sums[r][i]` becomes the xor of `factors[r][s] * shards[s][i]` over `s`.
pub fn fill(factors: &[[u8; HALF]; HALF], shards: &[&[u8]; HALF], mut sums: [&mut [u8]; HALF]) {
    let length = shards[0].len();
    assert!(shards.iter().all(|shard| shard.len() == length));
    assert!(sums.iter().all(|sum| sum.len() == length));
    // The end of a shard is made longer with zeros. It is quicker than one byte at a time.
    let (whole, rest) = (length / WIDTH * WIDTH, length % WIDTH);
    let ends = shards.map(|shard| {
        let mut end = [0; WIDTH];
        end[..rest].copy_from_slice(&shard[whole..]);
        end
    });
    let shards = shards.map(|shard| shard[..whole].as_chunks().0);
    let ends = ends.each_ref().map(std::slice::from_ref);

    let (factors, _) = factors.as_chunks::<ROWS>();
    let (sums, _) = sums.as_chunks_mut::<ROWS>();
    for (factors, sums) in factors.iter().zip(sums) {
        sums.iter_mut().for_each(|sum| sum.fill(0));
        let mut sum_ends = [[0; WIDTH]; ROWS];
        add(
            factors,
            &shards,
            sums.each_mut().map(|sum| sum[..whole].as_chunks_mut().0),
        );
        add(
            factors,
            &ends,
            sum_ends.each_mut().map(std::slice::from_mut),
        );
        for (sum, end) in sums.iter_mut().zip(&sum_ends) {
            sum[whole..].copy_from_slice(&end[..rest]);
        }
    }
}

/// `sums[r][i] ^= factors[r][s] * shards[s][i]` for every `s`. All slices have the same length.
fn add(
    factors: &[[u8; HALF]; ROWS],
    shards: &[&[[u8; WIDTH]]; HALF],
    sums: [&mut [[u8; WIDTH]]; ROWS],
) {
    #[cfg(target_arch = "aarch64")]
    return neon(factors, shards, sums);
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2.
        return unsafe { avx2(factors, shards, sums) };
    }
    #[cfg(not(target_arch = "aarch64"))]
    by_byte(factors, shards, sums);
}

/// Four bytes in a round, without which it takes longer.
#[cfg(any(test, not(target_arch = "aarch64")))]
fn by_byte(
    factors: &[[u8; HALF]; ROWS],
    shards: &[&[[u8; WIDTH]]; HALF],
    sums: [&mut [[u8; WIDTH]]; ROWS],
) {
    for (factors, sum) in factors.iter().zip(sums) {
        for (factor, shard) in factors.iter().zip(shards) {
            let products = &PRODUCTS[usize::from(*factor)];
            let fours = shard.as_flattened().as_chunks::<4>().0;
            let sum_fours = sum.as_flattened_mut().as_chunks_mut::<4>().0;
            for (input, sum) in fours.iter().zip(sum_fours) {
                for (input, sum) in input.iter().zip(sum) {
                    *sum ^= products[usize::from(*input)];
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn avx2(
    factors: &[[u8; HALF]; ROWS],
    shards: &[&[[u8; WIDTH]]; HALF],
    sums: [&mut [[u8; WIDTH]]; ROWS],
) {
    use std::arch::x86_64::*;

    // SAFETY: a `[u8; 16]` has the 16 bytes that are read.
    let table =
        |t: &[u8; 16]| unsafe { _mm256_broadcastsi128_si256(_mm_loadu_si128(t.as_ptr().cast())) };
    let half = _mm256_set1_epi8(15);
    let [a, b, c, d] = sums;
    for (s, shard) in shards.iter().enumerate() {
        let tables = factors.map(|factors| {
            let [low, high] = &HALVES[usize::from(factors[s])];
            (table(low), table(high))
        });
        let sums = a.iter_mut().zip(&mut *b).zip(&mut *c).zip(&mut *d);
        for (input, (((a, b), c), d)) in shard.iter().zip(sums) {
            // SAFETY: a chunk has the 32 bytes that are read.
            let input = unsafe { _mm256_loadu_si256(input.as_ptr().cast()) };
            let low = _mm256_and_si256(input, half);
            let high = _mm256_and_si256(_mm256_srli_epi64::<4>(input), half);
            for (sum, tables) in [a, b, c, d].into_iter().zip(&tables) {
                let products = (
                    _mm256_shuffle_epi8(tables.0, low),
                    _mm256_shuffle_epi8(tables.1, high),
                );
                let product = _mm256_xor_si256(products.0, products.1);
                // SAFETY: a chunk has the 32 bytes that are read and written.
                unsafe {
                    let before = _mm256_loadu_si256(sum.as_ptr().cast());
                    _mm256_storeu_si256(sum.as_mut_ptr().cast(), _mm256_xor_si256(before, product));
                }
            }
        }
    }
}

/// Every AArch64 processor that runs `std` has NEON.
#[cfg(target_arch = "aarch64")]
fn neon(
    factors: &[[u8; HALF]; ROWS],
    shards: &[&[[u8; WIDTH]]; HALF],
    sums: [&mut [[u8; WIDTH]]; ROWS],
) {
    use std::arch::aarch64::*;

    let [a, b, c, d] = sums.map(|sum| sum.as_flattened_mut().as_chunks_mut::<16>().0);
    for (s, shard) in shards.iter().enumerate() {
        let shard = shard.as_flattened().as_chunks::<16>().0;
        let sums = a.iter_mut().zip(&mut *b).zip(&mut *c).zip(&mut *d);
        // SAFETY: NEON is there, and every array has the 16 bytes that are read and written.
        unsafe {
            let tables = factors.map(|factors| {
                let [low, high] = &HALVES[usize::from(factors[s])];
                (vld1q_u8(low.as_ptr()), vld1q_u8(high.as_ptr()))
            });
            for (input, (((a, b), c), d)) in shard.iter().zip(sums) {
                let input = vld1q_u8(input.as_ptr());
                let (low, high) = (vandq_u8(input, vdupq_n_u8(15)), vshrq_n_u8::<4>(input));
                for (sum, tables) in [a, b, c, d].into_iter().zip(&tables) {
                    let product = veorq_u8(vqtbl1q_u8(tables.0, low), vqtbl1q_u8(tables.1, high));
                    vst1q_u8(sum.as_mut_ptr(), veorq_u8(vld1q_u8(sum.as_ptr()), product));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_to_add_gives_the_products() {
        let bytes = |shard: usize| -> [[u8; WIDTH]; 3] {
            std::array::from_fn(|chunk| {
                std::array::from_fn(|i| (chunk * 32 + i * 167 + shard * 91) as u8)
            })
        };
        let shards: [_; HALF] = std::array::from_fn(bytes);
        let shards = shards.each_ref().map(|shard| &shard[..]);
        for first in (0..=255).step_by(HALF) {
            // All 256 factors, in every row at another shard.
            let factor = |row: usize, s: usize| (first + (s + row * 5) % HALF) as u8;
            let factors = std::array::from_fn(|row| std::array::from_fn(|s| factor(row, s)));
            let before: [_; ROWS] = std::array::from_fn(|row| bytes(row + 50));
            for add in [add, by_byte] {
                let mut sums = before;
                add(&factors, &shards, sums.each_mut().map(|sum| &mut sum[..]));
                for (row, sum) in sums.iter().enumerate() {
                    for (chunk, i) in (0..3).flat_map(|chunk| (0..WIDTH).map(move |i| (chunk, i))) {
                        let products =
                            (0..HALF).map(|s| multiply(factors[row][s], shards[s][chunk][i]));
                        let expected = products.fold(before[row][chunk][i], |sum, p| sum ^ p);
                        assert_eq!(sum[chunk][i], expected, "row {row}, factors from {first}");
                    }
                }
            }
        }
    }
}
