//! The erasure code of a set: 32 data shreds and 32 coding shreds.
//!
//! At each byte, the 64 shards are the values of one polynomial of degree 31 or less over
//! GF(2^8), at the points 0 to 63. So any 32 of them give the others: Lagrange's formula makes
//! each a sum of the 32, with a factor for each. That is the code of `reed-solomon-erasure`,
//! which Agave uses. That crate finds the factors by inverting a matrix of 32 by 32.

use std::sync::LazyLock;

mod sum;

/// How many shards are known, and how many are made from them.
const HALF: usize = 32;

/// The powers of 2 modulo x^8 + x^4 + x^3 + x^2 + 1, and the exponents that lead to them.
static POWERS: LazyLock<([u8; 255], [u8; 256])> = LazyLock::new(|| {
    let (mut powers, mut exponents) = ([0; 255], [0; 256]);
    let mut power = 1u8;
    for exponent in 0..255 {
        powers[usize::from(exponent)] = power;
        exponents[usize::from(power)] = exponent;
        let carry = if power >= 128 { 0x1d } else { 0 };
        power = (power << 1) ^ carry;
    }
    (powers, exponents)
});

fn multiply(a: u8, b: u8) -> u8 {
    let (powers, exponents) = &*POWERS;
    if a == 0 || b == 0 {
        return 0;
    }
    let exponent = |value| usize::from(exponents[usize::from(value)]);
    powers[(exponent(a) + exponent(b)) % 255]
}

/// `factors[m][k]` times the shard at `known[k]`, summed over `k`, is the shard at `missing[m]`:
/// the product of `(m - i) / (k - i)` over every other known point `i`. A difference is a xor
/// here, and never zero, so a product is a sum of exponents.
fn factors(known: &[u8; HALF], missing: &[u8; HALF]) -> [[u8; HALF]; HALF] {
    let (powers, exponents) = &*POWERS;
    let difference = |a: u8, b: u8| u32::from(exponents[usize::from(a ^ b)]);
    let below = known.map(|k| {
        known
            .iter()
            .filter(|i| **i != k)
            .map(|i| difference(k, *i))
            .sum::<u32>()
    });
    missing.map(|m| {
        let above: u32 = known.iter().map(|i| difference(m, *i)).sum();
        std::array::from_fn(|k| {
            // 34 times 255 is more than what is taken away, and changes nothing.
            let exponent = above + 34 * 255 - difference(m, known[k]) - below[k];
            powers[exponent as usize % 255]
        })
    })
}

/// Fills the shards that are missing. Each shard is with its point, and all are equally long.
pub fn complete(known: &[(u8, &[u8]); HALF], missing: &mut [(u8, &mut [u8]); HALF]) {
    let points = std::array::from_fn(|m| missing[m].0);
    let factors = factors(&known.map(|(point, _)| point), &points);
    let known = known.map(|(_, shard)| shard);
    let missing = missing.each_mut().map(|(_, shard)| &mut **shard);
    sum::fill(&factors, &known, missing);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The value at `point` of the polynomial with these coefficients, the constant one first.
    fn value(coefficients: &[u8], point: u8) -> u8 {
        coefficients
            .iter()
            .rev()
            .fold(0, |sum, c| multiply(sum, point) ^ c)
    }

    #[test]
    fn any_32_shards_give_the_others() {
        // Shorter than a register, and longer than two with a rest.
        for length in [1, 77] {
            let shards: Vec<Vec<u8>> = (0..64)
                .map(|point| {
                    let byte = |at: usize| {
                        let c = std::array::from_fn::<u8, 32, _>(|c| (c * 37 + at * 11 + 3) as u8);
                        value(&c, point)
                    };
                    (0..length).map(byte).collect()
                })
                .collect();
            // Which 32 are known: neighbours from every place on, and scattered ones.
            for (step, from) in [1, 3, 11, 29]
                .into_iter()
                .flat_map(|s| (0..64).map(move |f| (s, f)))
            {
                let order: Vec<_> = (0..64).map(|i| (from + i * step) % 64).collect();
                let known = std::array::from_fn(|k| (order[k] as u8, &shards[order[k]][..]));
                let mut filled = vec![vec![9; length]; HALF];
                let mut missing = filled.iter_mut().zip(&order[HALF..]);
                let mut missing = std::array::from_fn(|_| {
                    let (shard, point) = missing.next().unwrap();
                    (*point as u8, &mut shard[..])
                });
                complete(&known, &mut missing);
                for (shard, point) in filled.iter().zip(&order[HALF..]) {
                    assert_eq!(shard, &shards[*point], "{point} of step {step} from {from}");
                }
            }
        }
    }
}
