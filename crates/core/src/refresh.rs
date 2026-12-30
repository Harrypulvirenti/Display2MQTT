use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "[u32;2]", into = "[u32;2]")]
pub struct RefreshRate(u32, u32);

impl RefreshRate {
    pub fn new(n: u32, d: u32) -> Result<Self, &'static str> {
        Self::reduced(n.into(), d.into())
    }
    fn reduced(n: u64, d: u64) -> Result<Self, &'static str> {
        if n == 0 || d == 0 {
            return Err("use a positive rate and denominator");
        }
        let (mut a, mut b) = (n, d);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let narrow = |v: u64| u32::try_from(v / a).map_err(|_| "reduced refresh rate out of range");
        Ok(Self(narrow(n)?, narrow(d)?))
    }
    pub fn numerator(self) -> u32 {
        self.0
    }
    pub fn denominator(self) -> u32 {
        self.1
    }
    pub fn matches(self, other: Self) -> bool {
        // Cross products fit in 64 bits, scaling the difference by 100 needs more.
        let (a, b, c, d) = (
            self.0 as u128,
            self.1 as u128,
            other.0 as u128,
            other.1 as u128,
        );
        (a * d).abs_diff(c * b) * 100 <= b * d
    }
}
impl TryFrom<[u32; 2]> for RefreshRate {
    type Error = &'static str;
    fn try_from([n, d]: [u32; 2]) -> Result<Self, Self::Error> {
        Self::new(n, d)
    }
}
impl From<RefreshRate> for [u32; 2] {
    fn from(r: RefreshRate) -> Self {
        [r.0, r.1]
    }
}
impl fmt::Display for RefreshRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.0, self.1)
    }
}
impl FromStr for RefreshRate {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        const HELP: &str = "use 144, 59.94 or 60000/1001";
        fn number<T: FromStr>(s: &str) -> Result<T, &'static str> {
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err(HELP);
            }
            s.parse().map_err(|_| HELP)
        }
        if let Some((n, d)) = s.split_once('/') {
            return Self::new(number(n)?, number(d)?);
        }
        if let Some((whole, part)) = s.split_once('.') {
            if part.is_empty() {
                return Err(HELP);
            }
            let part = part.trim_end_matches('0');
            let d = 10u64
                .checked_pow(part.len().try_into().map_err(|_| HELP)?)
                .ok_or(HELP)?;
            let fraction = if part.is_empty() { 0 } else { number(part)? };
            let n = number::<u64>(whole)?
                .checked_mul(d)
                .and_then(|v| v.checked_add(fraction))
                .ok_or(HELP)?;
            return Self::reduced(n, d);
        }
        Self::new(number(s)?, 1)
    }
}
