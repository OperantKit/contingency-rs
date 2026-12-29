//! Exact arithmetic on the decimal numbers that `f64` values print as.
//!
//! In floating point `10 * (1 - 8/10)` is slightly below 2. The decimal form
//! (the shortest digits that read back as the same `f64`, as Python `repr`)
//! is used rather than the binary value of the `f64`, because the binary
//! value of `0.1` is slightly above one tenth, so `10 * (1 - 0.1)` would be
//! slightly below 9 and `10 * (1 - 0.9)` slightly above 1.

#[allow(unused_imports)]
use crate::prelude::*;

use core::cmp::Ordering;

/// A finite `f64` as `mantissa * 10^exponent` with its shortest digits.
#[derive(Clone, Copy)]
struct Decimal {
    mantissa: i128,
    exponent: i32,
}

impl Decimal {
    fn new(value: f64) -> Self {
        let text = format!("{value:e}");
        let (digits, exponent) = text.split_once('e').expect("finite f64 in e notation");
        let mut mantissa: i128 = 0;
        let mut decimals = 0;
        let mut after_point = false;
        for byte in digits.bytes() {
            match byte {
                b'.' => after_point = true,
                b'0'..=b'9' => {
                    mantissa = mantissa * 10 + i128::from(byte - b'0');
                    decimals += i32::from(after_point);
                }
                _ => {} // the sign
            }
        }
        if value < 0.0 {
            mantissa = -mantissa;
        }
        let exponent: i32 = exponent.parse().expect("exponent of an f64");
        Self {
            mantissa,
            exponent: exponent - decimals,
        }
    }

    /// `self / 10^exponent` as an integer; `None` if it overflows.
    fn scaled(self, exponent: i32) -> Option<i128> {
        if self.mantissa == 0 {
            return Some(0);
        }
        let shift = u32::try_from(self.exponent - exponent).ok()?;
        10_i128.checked_pow(shift)?.checked_mul(self.mantissa)
    }
}

/// The smallest whole number `n` with
/// `n * window >= initial * (window - (now - anchor))`, or 0 when the right
/// side is not positive.
///
/// `anchor`, `now` and `window` must be finite, with `anchor <= now` and
/// `window > 0`.
pub(crate) fn linear_decay_ceil(initial: u64, anchor: f64, now: f64, window: f64) -> u64 {
    let anchor = Decimal::new(anchor);
    let now = Decimal::new(now);
    let window = Decimal::new(window);
    let exponent = [anchor, now, window]
        .iter()
        .filter(|d| d.mantissa != 0)
        .map(|d| d.exponent)
        .min()
        .unwrap_or(0);
    decay_ceil_i128(initial, anchor, now, window, exponent)
        .unwrap_or_else(|| decay_ceil_wide(initial, anchor, now, window, exponent))
}

fn decay_ceil_i128(
    initial: u64,
    anchor: Decimal,
    now: Decimal,
    window: Decimal,
    exponent: i32,
) -> Option<u64> {
    let window = window.scaled(exponent)?;
    let elapsed = now
        .scaled(exponent)?
        .checked_sub(anchor.scaled(exponent)?)?;
    let remaining = window.checked_sub(elapsed)?;
    if remaining <= 0 {
        return Some(0);
    }
    let needed = i128::from(initial).checked_mul(remaining)?;
    let whole = needed / window;
    u64::try_from(whole + i128::from(needed % window != 0)).ok()
}

/// The same value for numbers too far apart in size for `i128`.
fn decay_ceil_wide(
    initial: u64,
    anchor: Decimal,
    now: Decimal,
    window: Decimal,
    exponent: i32,
) -> u64 {
    let now_size = Wide::new(now, exponent);
    let anchor_size = Wide::new(anchor, exponent);
    let elapsed = match (now.mantissa < 0, anchor.mantissa < 0) {
        (false, true) => now_size.add(&anchor_size),
        (true, true) => anchor_size.sub(&now_size),
        _ => now_size.sub(&anchor_size),
    };
    let window = Wide::new(window, exponent);
    let total = window.mul(initial);
    let decayed = elapsed.mul(initial);
    // The smallest q with q * window + initial * elapsed >= initial * window.
    let (mut low, mut high) = (0_u64, initial);
    while low < high {
        let mid = low + (high - low) / 2;
        if window.mul(mid).add(&decayed).compare(&total) == Ordering::Less {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

/// A non-negative integer: 64-bit limbs, least significant first, without
/// leading zero limbs.
struct Wide(Vec<u64>);

impl Wide {
    /// The size (without the sign) of `value / 10^exponent`.
    fn new(value: Decimal, exponent: i32) -> Self {
        // The digits of an f64 fit in 64 bits.
        let mut out = Wide(vec![value.mantissa.unsigned_abs() as u64]).trimmed();
        if !out.0.is_empty() {
            for _ in exponent..value.exponent {
                out = out.mul(10);
            }
        }
        out
    }

    fn trimmed(mut self) -> Self {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        self
    }

    fn mul(&self, factor: u64) -> Self {
        let mut carry = 0_u128;
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for &limb in &self.0 {
            let product = u128::from(limb) * u128::from(factor) + carry;
            out.push(product as u64);
            carry = product >> 64;
        }
        out.push(carry as u64);
        Wide(out).trimmed()
    }

    fn add(&self, other: &Self) -> Self {
        let mut carry = 0_u128;
        let len = self.0.len().max(other.0.len());
        let mut out = Vec::with_capacity(len + 1);
        for i in 0..len {
            let sum = u128::from(self.0.get(i).copied().unwrap_or(0))
                + u128::from(other.0.get(i).copied().unwrap_or(0))
                + carry;
            out.push(sum as u64);
            carry = sum >> 64;
        }
        out.push(carry as u64);
        Wide(out).trimmed()
    }

    /// `self - other`; `other` must not be larger.
    fn sub(&self, other: &Self) -> Self {
        let mut borrow = false;
        let mut out = Vec::with_capacity(self.0.len());
        for (i, &limb) in self.0.iter().enumerate() {
            let (diff, under) = limb.overflowing_sub(other.0.get(i).copied().unwrap_or(0));
            let (diff, under_borrow) = diff.overflowing_sub(u64::from(borrow));
            out.push(diff);
            borrow = under || under_borrow;
        }
        Wide(out).trimmed()
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(initial: u64, anchor: f64, now: f64, window: f64) -> (Option<u64>, u64) {
        let (a, n, w) = (
            Decimal::new(anchor),
            Decimal::new(now),
            Decimal::new(window),
        );
        let exponent = a.exponent.min(n.exponent).min(w.exponent);
        (
            decay_ceil_i128(initial, a, n, w, exponent),
            decay_ceil_wide(initial, a, n, w, exponent),
        )
    }

    #[test]
    fn both_paths_agree() {
        let times = [-12.5, -0.1, 0.0, 0.1, 0.30000000000000004, 3.7, 1234.5678];
        for initial in [1, 2, 10, 97, 1_000_000_007] {
            for (i, &anchor) in times.iter().enumerate() {
                for &now in &times[i..] {
                    for window in [0.25, 1.0, 13.0, 2000.0] {
                        let (narrow, wide) = both(initial, anchor, now, window);
                        assert_eq!(narrow, Some(wide), "{initial} {anchor} {now} {window}");
                    }
                }
            }
        }
    }

    #[test]
    fn numbers_too_far_apart_for_i128_use_the_wide_path() {
        let (narrow, wide) = both(10, 0.0, 5e-324, 1.0);
        assert_eq!(narrow, None);
        assert_eq!(wide, 10);
        assert_eq!(linear_decay_ceil(10, 0.0, 5e-324, 1.0), 10);
        assert_eq!(linear_decay_ceil(10, -f64::MAX, f64::MAX, f64::MAX), 0);
        assert_eq!(linear_decay_ceil(10, -1e300, -9e299, 1e300), 9);
        assert_eq!(linear_decay_ceil(10, -1e300, -8.5e299, 1e300), 9);
        assert_eq!(linear_decay_ceil(u64::MAX, 1.5, 1.5, 5e-324), u64::MAX);
    }

    #[test]
    fn rounds_up_only_when_there_is_a_remainder() {
        assert_eq!(linear_decay_ceil(10, 0.0, 8.0, 10.0), 2);
        assert_eq!(linear_decay_ceil(10, 0.0, 7.5, 10.0), 3);
        assert_eq!(linear_decay_ceil(10, 0.1, 0.9, 1.0), 2);
        assert_eq!(linear_decay_ceil(10, 0.0, 0.95, 1.0), 1);
        assert_eq!(linear_decay_ceil(10, 0.0, 1.0, 1.0), 0);
    }
}
