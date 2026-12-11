use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, fmt, ops::Range};

/// Exact seconds, normalized to a signed i64 numerator and positive i64 denominator.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(i64, i64)")]
pub struct Time(i64, i64);

impl TryFrom<(i64, i64)> for Time {
    type Error = Error;

    fn try_from((numerator, denominator): (i64, i64)) -> Result<Self> {
        Self::new(numerator, denominator)
    }
}

impl Time {
    pub const ZERO: Self = Self(0, 1);

    pub fn new(numerator: i64, denominator: i64) -> Result<Self> {
        Self::reduce(numerator.into(), denominator.into())
    }

    fn reduce(mut numerator: i128, mut denominator: i128) -> Result<Self> {
        if denominator == 0 {
            return Err(Error::ZeroDenominator);
        }
        if denominator < 0 {
            numerator = -numerator;
            denominator = -denominator;
        }
        let (mut a, mut b) = (numerator.unsigned_abs(), denominator as u128);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let gcd = a as i128;
        let narrow = |value| i64::try_from(value).map_err(|_| Error::Overflow);
        Ok(Self(narrow(numerator / gcd)?, narrow(denominator / gcd)?))
    }

    pub fn parts(self) -> (i64, i64) {
        (self.0, self.1)
    }

    pub fn checked_add(self, rhs: Self) -> Result<Self> {
        let (a, b, denominator) = self.cross(rhs);
        // Each product is below 2^126 in magnitude; the sum fits in i128.
        Self::reduce(a + b, denominator)
    }

    pub fn checked_sub(self, rhs: Self) -> Result<Self> {
        let (a, b, denominator) = self.cross(rhs);
        Self::reduce(a - b, denominator)
    }

    fn cross(self, rhs: Self) -> (i128, i128, i128) {
        (
            i128::from(self.0) * i128::from(rhs.1),
            i128::from(rhs.0) * i128::from(self.1),
            i128::from(self.1) * i128::from(rhs.1),
        )
    }

    /// Absolute sample index at or just after this time, from origin zero.
    /// This policy belongs to such Audio ports; other ports may choose other rules.
    pub fn ceil_sample(self, rate: u32) -> Result<u64> {
        if rate == 0 || self < Self::ZERO {
            return Err(Error::IncompatibleRange);
        }
        let n = i128::from(self.0) * i128::from(rate);
        let d = i128::from(self.1);
        u64::try_from(n / d + i128::from(n % d != 0)).map_err(|_| Error::Overflow)
    }
}

impl Ord for Time {
    fn cmp(&self, rhs: &Self) -> Ordering {
        let (a, b, _) = self.cross(*rhs);
        a.cmp(&b)
    }
}

impl PartialOrd for Time {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.0, self.1)
    }
}

/// Half-open logical interval. Empty intervals have equal boundaries.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "(Time, Time)")]
pub struct Span(Time, Time);

impl TryFrom<(Time, Time)> for Span {
    type Error = Error;

    fn try_from((start, end): (Time, Time)) -> Result<Self> {
        Self::new(start, end)
    }
}

impl Span {
    pub fn new(start: Time, end: Time) -> Result<Self> {
        if start > end {
            return Err(Error::InvalidRange);
        }
        Ok(Self(start, end))
    }

    pub fn start(self) -> Time {
        self.0
    }

    pub fn end(self) -> Time {
        self.1
    }

    pub fn is_empty(self) -> bool {
        self.0 == self.1
    }

    pub fn contains(self, t: Time) -> bool {
        self.0 <= t && t < self.1
    }

    pub fn length(self) -> Result<Time> {
        self.1.checked_sub(self.0)
    }

    pub fn intersection(self, rhs: Self) -> Option<Self> {
        let lo = self.0.max(rhs.0);
        let hi = self.1.min(rhs.1);
        (lo < hi).then_some(Self(lo, hi))
    }

    /// Applies the same zero-origin sample policy to both absolute boundaries.
    pub fn absolute_samples(self, rate: u32) -> Result<Range<u64>> {
        Ok(self.0.ceil_sample(rate)?..self.1.ceil_sample(rate)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_checks_the_reduced_fraction() {
        let max = i64::MAX;
        let min = i64::MIN;
        assert_eq!(Time::new(min, min), Time::new(1, 1));
        assert_eq!(Time::new(2, min).unwrap().parts(), (-1, 1 << 62));
        let almost_max = Time::new(max - 1, max).unwrap();
        assert_eq!(
            almost_max.checked_add(Time::new(1, max).unwrap()),
            Time::new(1, 1)
        );
        assert_eq!(
            almost_max.checked_add(Time::new(1, max - 1).unwrap()),
            Err(Error::Overflow)
        );
        // A large intermediate denominator cancels completely for equal values.
        assert_eq!(almost_max.checked_sub(almost_max), Ok(Time::ZERO));
    }
}
