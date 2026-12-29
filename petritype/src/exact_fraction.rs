//! Exact fractions, 0 or more: what a simulated clock's reading is summed
//! in. A rate times the time passed at it, and the sum of what several rates
//! gave, are no whole number of anything, and rounded at each step they
//! would read a millisecond low or high.
//!
//! The numbers are of any size, since each rate brings a denominator of its
//! own, and the smallest rate a denominator of 324 digits.

use std::cmp::Ordering;

/// The largest denominator of the fraction a rate is read as.
const SMALL: u128 = 1_000_000;

/// A whole number, 0 or more, of any size: its digits in base 2^32, the
/// least first, none of them a leading 0.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Natural(Vec<u32>);

impl Natural {
    fn of(number: u128) -> Natural {
        let digits = (0..4).map(|at| (number >> (32 * at)) as u32).collect();
        Natural(digits).trimmed()
    }

    fn trimmed(mut self) -> Natural {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        self
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    /// This number, where it is below 2^128.
    fn small(&self) -> Option<u128> {
        (self.0.len() <= 4).then(|| {
            let digits = self.0.iter().rev();
            digits.fold(0, |sum, &digit| (sum << 32) | u128::from(digit))
        })
    }

    fn bits(&self) -> usize {
        self.0
            .last()
            .map_or(0, |last| 32 * self.0.len() - last.leading_zeros() as usize)
    }

    fn plus(&self, other: &Natural) -> Natural {
        let mut carry = 0_u64;
        let digit = |of: &Natural, at: usize| of.0.get(at).copied().map_or(0, u64::from);
        let mut digits: Vec<u32> = (0..self.0.len().max(other.0.len()))
            .map(|at| {
                carry += digit(self, at) + digit(other, at);
                let low = carry as u32;
                carry >>= 32;
                low
            })
            .collect();
        digits.push(carry as u32);
        Natural(digits).trimmed()
    }

    /// This number less `other`, which is no more than it.
    fn less(&self, other: &Natural) -> Natural {
        let mut borrowed = false;
        let digits = self.0.iter().enumerate().map(|(at, &digit)| {
            let (once, below) = digit.overflowing_sub(other.0.get(at).copied().unwrap_or(0));
            let (twice, below_again) = once.overflowing_sub(u32::from(borrowed));
            borrowed = below || below_again;
            twice
        });
        let digits = digits.collect();
        debug_assert!(!borrowed, "no more is taken away than there is");
        Natural(digits).trimmed()
    }

    fn times(&self, other: &Natural) -> Natural {
        let mut digits = vec![0_u32; self.0.len() + other.0.len()];
        for (at, &one) in self.0.iter().enumerate() {
            let mut carry = 0_u64;
            for (on, &two) in other.0.iter().enumerate() {
                carry += u64::from(digits[at + on]) + u64::from(one) * u64::from(two);
                digits[at + on] = carry as u32;
                carry >>= 32;
            }
            digits[at + other.0.len()] = carry as u32;
        }
        Natural(digits).trimmed()
    }

    /// This number times 2 to the power of `by`.
    fn doubled(&self, by: usize) -> Natural {
        let mut digits = vec![0; by / 32];
        let mut carry = 0_u64;
        for &digit in &self.0 {
            carry |= u64::from(digit) << (by % 32);
            digits.push(carry as u32);
            carry >>= 32;
        }
        digits.push(carry as u32);
        Natural(digits).trimmed()
    }

    fn halved(mut self) -> Natural {
        let mut above = 0;
        for digit in self.0.iter_mut().rev() {
            let low = *digit & 1;
            *digit = (*digit >> 1) | (above << 31);
            above = low;
        }
        self.trimmed()
    }

    fn ten_to(power: usize) -> Natural {
        (0..power).fold(Natural::of(1), |sum, _| sum.times(&Natural::of(10)))
    }

    /// How many times `by`, which is above 0, goes into this number, and what
    /// is left.
    fn divided(&self, by: &Natural) -> (Natural, Natural) {
        if let (Some(this), Some(by)) = (self.small(), by.small()) {
            return (Natural::of(this / by), Natural::of(this % by));
        }
        let (mut times, mut left) = (Natural::of(0), self.clone());
        let steps = self.bits().saturating_sub(by.bits());
        let mut part = by.doubled(steps);
        for step in (0..=steps).rev() {
            if left >= part {
                left = left.less(&part);
                times = times.plus(&Natural::of(1).doubled(step));
            }
            part = part.halved();
        }
        (times, left)
    }
}

impl Ord for Natural {
    fn cmp(&self, other: &Natural) -> Ordering {
        let by_digits = || self.0.iter().rev().cmp(other.0.iter().rev());
        self.0.len().cmp(&other.0.len()).then_with(by_digits)
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Natural) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A number, 0 or more, exactly: a numerator and a denominator, which is
/// above 0. The two may have a divisor in common until
/// [`reduced`](Fraction::reduced), so that a sum that is only read costs no
/// search for one.
#[derive(Clone, Debug)]
pub(crate) struct Fraction {
    over: Natural,
    under: Natural,
}

impl Fraction {
    pub(crate) fn whole(number: u128) -> Fraction {
        Fraction {
            over: Natural::of(number),
            under: Natural::of(1),
        }
    }

    /// The same number with no divisor in common, for one that is kept.
    pub(crate) fn reduced(&self) -> Fraction {
        let (mut common, mut left) = (self.over.clone(), self.under.clone());
        while !left.is_zero() {
            (common, left) = (left.clone(), common.divided(&left).1);
        }
        Fraction {
            over: self.over.divided(&common).0,
            under: self.under.divided(&common).0,
        }
    }

    /// The number a clock's `rate`, a finite number, 0 or more, stands for:
    /// the fraction of a small denominator it is the nearest `f64` to, `1/3`
    /// for `1.0 / 3.0`, or else the decimal it is written as, `0.1234567`.
    pub(crate) fn of_rate(rate: f64) -> Fraction {
        // `rate` is `bits` times 2 to the power of `by`.
        let (field, low) = (rate.to_bits() >> 52, rate.to_bits() & ((1 << 52) - 1));
        let (bits, by) = match field {
            0 => (low, -1074),
            field => (low | (1 << 52), field as i32 - 1075),
        };
        let bits = Natural::of(u128::from(bits));
        let Ok(halvings) = usize::try_from(-by) else {
            return Fraction {
                over: bits.doubled(by as usize),
                under: Natural::of(1),
            };
        };
        let exact = Fraction {
            over: bits.clone(),
            under: Natural::of(1).doubled(halvings),
        };
        let near = exact.reduced().of_small_denominator();
        // `rate` is the nearest `f64` to `near` where they are less than half of
        // a step between two of them apart. They are never just half of one
        // apart: such a number has a denominator above `SMALL`. Nor is `rate`
        // then a power of 2, below which a step is half as long: one that is no
        // `near` itself is many steps from it.
        let (reads, is) = (near.over.doubled(halvings), bits.times(&near.under));
        let step = near.under.clone();
        let nearest = match reads.cmp(&is) {
            Ordering::Equal => true,
            Ordering::Greater => reads.less(&is).doubled(1) < step,
            Ordering::Less => is.less(&reads).doubled(1) < step,
        };
        if nearest {
            return near;
        }
        let written = format!("{rate:e}");
        let (digits, power) = written.split_once('e').expect("an exponent is written");
        let after_the_point = digits.split_once('.').map_or(0, |(_, after)| after.len());
        let digits: u128 = (digits.replace('.', "").parse()).expect("digits are written");
        let power: i64 = power.parse().expect("an exponent is a whole number");
        let ten_to = |power: i64| Natural::ten_to(usize::try_from(power).unwrap_or(0));
        let power = power - after_the_point as i64;
        Fraction {
            over: Natural::of(digits).times(&ten_to(power)),
            under: ten_to(-power),
        }
        .reduced()
    }

    /// The fraction nearest to this one of those whose denominator is at most
    /// [`SMALL`]: this one, reduced, or the nearer of the two last of its
    /// continued fraction.
    fn of_small_denominator(&self) -> Fraction {
        if self.under <= Natural::of(SMALL) {
            return self.clone();
        }
        let (mut before, mut last) = ((0_u128, 1_u128), (1_u128, 0_u128));
        let (mut over, mut under) = (self.over.clone(), self.under.clone());
        loop {
            let (times, left) = over.divided(&under);
            let next = times.small().and_then(|times| {
                let over = before.0.checked_add(times.checked_mul(last.0)?)?;
                let under = before.1.checked_add(times.checked_mul(last.1)?)?;
                (under <= SMALL).then_some((over, under))
            });
            let Some(next) = next else { break };
            (before, last) = (last, next);
            (over, under) = (under, left);
        }
        let times = (SMALL - before.1) / last.1;
        let between = (before.0 + times * last.0, before.1 + times * last.1);
        let last_is_nearer = under.times(&Natural::of(2 * between.1)) <= self.under;
        let (over, under) = if last_is_nearer { last } else { between };
        Fraction {
            over: Natural::of(over),
            under: Natural::of(under),
        }
    }

    pub(crate) fn plus(&self, other: &Fraction) -> Fraction {
        let over = (self.over.times(&other.under)).plus(&other.over.times(&self.under));
        Fraction {
            over,
            under: self.under.times(&other.under),
        }
    }

    /// This number less `other`, 0 where that is more.
    pub(crate) fn less(&self, other: &Fraction) -> Fraction {
        if self <= other {
            return Fraction::whole(0);
        }
        let over = (self.over.times(&other.under)).less(&other.over.times(&self.under));
        Fraction {
            over,
            under: self.under.times(&other.under),
        }
    }

    pub(crate) fn times(&self, other: &Fraction) -> Fraction {
        Fraction {
            over: self.over.times(&other.over),
            under: self.under.times(&other.under),
        }
    }

    /// This number divided by `other`, which is above 0.
    pub(crate) fn over(&self, other: &Fraction) -> Fraction {
        Fraction {
            over: self.over.times(&other.under),
            under: self.under.times(&other.over),
        }
    }

    /// The whole number at or below this one: `None` from 2^128 on.
    pub(crate) fn down(&self) -> Option<u128> {
        self.over.divided(&self.under).0.small()
    }

    /// The whole number at or above this one: `None` from 2^128 on.
    pub(crate) fn up(&self) -> Option<u128> {
        let (down, left) = self.over.divided(&self.under);
        down.small()?.checked_add(u128::from(!left.is_zero()))
    }
}

impl Ord for Fraction {
    fn cmp(&self, other: &Fraction) -> Ordering {
        (self.over.times(&other.under)).cmp(&other.over.times(&self.under))
    }
}

impl PartialEq for Fraction {
    fn eq(&self, other: &Fraction) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Fraction {}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Fraction) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fraction(over: u128, under: u128) -> Fraction {
        Fraction {
            over: Natural::of(over),
            under: Natural::of(under),
        }
    }

    const RATES: [(f64, u128, u128); 33] = [
        (0.0, 0, 1),
        (1.0, 1, 1),
        (2.0, 2, 1),
        (60.0, 60, 1),
        (0.5, 1, 2),
        (0.3333333333333333, 1, 3),
        (0.016666666666666666, 1, 60),
        (0.333333333333, 333333333333, 1000000000000),
        (0.999, 999, 1000),
        (0.1, 1, 10),
        (7.3, 73, 10),
        (1e-06, 1, 1000000),
        (1e-07, 1, 10000000),
        (0.1234567, 1234567, 10000000),
        (0.6666666666666666, 2, 3),
        (1000000000.3333334, 3000000001, 3),
        (10000000000.3, 2621440000078643, 262144),
        (8589934592.7, 2251799813868749, 262144),
        (1000000000000000.1, 8000000000000001, 8),
        (123456.789012345, 113056171822, 915755),
        (0.999999, 999999, 1000000),
        (1.0000170002890049e-06, 1, 999983),
        (9.99997000009e-07, 999997000009, 1000000000000000000),
        (1.0000000000000002, 5000000000000001, 5000000000000000),
        (0.9999999999999999, 9999999999999999, 10000000000000000),
        // The fraction of a small denominator is two thirds of a step away.
        (83886080.33333334, 4194304016666667, 50000000),
        (83886080.66666666, 4194304033333333, 50000000),
        // The nearer of the two is the last whose denominator is small enough.
        (3825532483.5000005, 3825528657967517, 999999),
        (0.8071067811865476, 2017766952966369, 2500000000000000),
        (1.9073486328125e-06, 1, 524288),
        (9.5367431640625e-07, 1, 1048576),
        (1.5e-15, 3, 2000000000000000),
        (3e-20, 3, 100000000000000000000),
    ];

    /// Each row is what Python's `Fraction(rate).limit_denominator(10**6)`
    /// gives where it is the nearest `f64`, and else `Fraction(repr(rate))`.
    #[test]
    fn a_rate_stands_for_the_number_python_reads_it_as() {
        for (rate, over, under) in RATES {
            let read = Fraction::of_rate(rate);
            assert_eq!(read, fraction(over, under), "{rate:?}");
        }
    }

    /// A number past 128 bits is reckoned as a smaller one is.
    #[test]
    fn a_number_of_any_size_is_divided_and_multiplied() {
        let of = |power: u32| Natural::of(7).doubled(200 + power as usize);
        let by = Natural::ten_to(50).plus(&Natural::of(9));
        let number = of(300).plus(&Natural::of(u128::MAX));
        let (times, left) = number.divided(&by);
        assert!(left < by);
        assert_eq!(times.times(&by).plus(&left), number);
        assert_eq!(number.less(&left), times.times(&by));
        assert_eq!(of(3).divided(&of(0)), (Natural::of(8), Natural::of(0)));
        let five = by.times(&Natural::of(5));
        assert_eq!(five.divided(&by), (Natural::of(5), Natural::of(0)));
        assert_eq!(of(0).small(), None);
        assert_eq!(Natural::of(u128::MAX).small(), Some(u128::MAX));
    }

    #[test]
    fn a_sum_is_rounded_down_or_up_and_reduced() {
        let sum = fraction(1, 3).plus(&fraction(1, 7));
        let whole = sum.plus(&fraction(11, 21));
        assert_eq!((whole.down(), whole.up()), (Some(1), Some(1)));
        assert_eq!((sum.down(), sum.up()), (Some(0), Some(1)));
        let reduced = whole.reduced();
        assert_eq!(
            (reduced.over, reduced.under),
            (Natural::of(1), Natural::of(1))
        );
        assert_eq!(sum.less(&whole), Fraction::whole(0), "never below 0");
        assert_eq!(whole.less(&sum), fraction(11, 21));
        assert_eq!(fraction(2, 3).over(&fraction(4, 9)), fraction(3, 2));
        assert_eq!(Fraction::of_rate(f64::MAX).down(), None);
    }
}
