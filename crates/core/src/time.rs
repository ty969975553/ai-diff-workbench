//! UTC 时间戳：Unix 毫秒 + 无额外依赖的 RFC 3339 格式化和解析。
//!
//! JSON 序列化使用 RFC 3339 UTC 字符串（整秒时不带小数，否则带 3 位毫秒），
//! 保证与 Unix 毫秒一一往返。

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::DomainError;

const MILLIS_PER_SECOND: i64 = 1000;
const MILLIS_PER_MINUTE: i64 = 60 * MILLIS_PER_SECOND;
const MILLIS_PER_HOUR: i64 = 60 * MILLIS_PER_MINUTE;
const MILLIS_PER_DAY: i64 = 24 * MILLIS_PER_HOUR;

/// UTC 时间戳，精度为毫秒。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

impl Timestamp {
    /// Unix 纪元（1970-01-01T00:00:00Z）。
    pub const EPOCH: Self = Self(0);

    /// 当前系统时间（UTC Unix 毫秒）；系统时钟早于纪元时饱和为纪元。
    pub fn now() -> Self {
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0);
        Self(millis)
    }

    /// 从 UTC Unix 毫秒构造。
    pub const fn from_unix_millis(millis: i64) -> Self {
        Self(millis)
    }

    /// 返回 UTC Unix 毫秒。
    pub const fn as_unix_millis(&self) -> i64 {
        self.0
    }

    /// 格式化为 RFC 3339 UTC 字符串，例如 `2026-12-15T10:00:00Z` 或 `2026-12-15T10:00:00.123Z`。
    pub fn to_rfc3339(&self) -> String {
        let days = self.0.div_euclid(MILLIS_PER_DAY);
        let millis_of_day = self.0.rem_euclid(MILLIS_PER_DAY);
        let (year, month, day) = civil_from_days(days);
        let seconds_of_day = millis_of_day / 1000;
        let millis = millis_of_day % 1000;
        let hour = seconds_of_day / 3600;
        let minute = (seconds_of_day % 3600) / 60;
        let second = seconds_of_day % 60;
        if millis == 0 {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
        } else {
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
        }
    }

    /// 解析 RFC 3339 时间戳（支持 `Z` 与 `±HH:MM` 时区、1–9 位小数秒，统一换算为 UTC 毫秒）。
    pub fn parse_rfc3339(input: &str) -> Result<Self, DomainError> {
        parse_rfc3339(input).ok_or_else(|| DomainError::InvalidTimestamp(input.to_owned()))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_rfc3339())
    }
}

impl FromStr for Timestamp {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_rfc3339(s)
    }
}

impl Serialize for Timestamp {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_rfc3339())
    }
}

impl<'de> Deserialize<'de> for Timestamp {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Self::parse_rfc3339(&text).map_err(DeError::custom)
    }
}

fn parse_digits(bytes: &[u8], start: usize, len: usize) -> Option<i64> {
    let end = start.checked_add(len)?;
    let slice = bytes.get(start..end)?;
    let mut value: i64 = 0;
    for &byte in slice {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    Some(value)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> Option<i64> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

/// 解析时区部分（`Z` 或 `±HH:MM`），返回相对 UTC 的偏移毫秒数。
fn parse_zone(zone: &[u8]) -> Option<i64> {
    match zone {
        [b'Z'] | [b'z'] => Some(0),
        [sign, h1, h2, b':', m1, m2] => {
            let hour = parse_digits(&[*h1, *h2], 0, 2)?;
            let minute = parse_digits(&[*m1, *m2], 0, 2)?;
            if hour > 23 || minute > 59 {
                return None;
            }
            let magnitude = hour
                .checked_mul(MILLIS_PER_HOUR)?
                .checked_add(minute.checked_mul(MILLIS_PER_MINUTE)?)?;
            match *sign {
                b'+' => Some(magnitude),
                b'-' => Some(-magnitude),
                _ => None,
            }
        }
        _ => None,
    }
}

/// 解析小数秒（不含前导点），返回毫秒数（丢弃亚毫秒精度）。
fn parse_fraction(digits: &[u8]) -> Option<i64> {
    if digits.is_empty() || digits.len() > 9 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut millis = 0_i64;
    for position in 0..3 {
        let digit = digits.get(position).copied().unwrap_or(b'0');
        millis = millis * 10 + i64::from(digit - b'0');
    }
    Some(millis)
}

fn parse_rfc3339(input: &str) -> Option<Timestamp> {
    let bytes = input.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't'))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = parse_digits(bytes, 0, 4)?;
    let month = parse_digits(bytes, 5, 2)?;
    let day = parse_digits(bytes, 8, 2)?;
    let hour = parse_digits(bytes, 11, 2)?;
    let minute = parse_digits(bytes, 14, 2)?;
    let second = parse_digits(bytes, 17, 2)?;
    let max_day = days_in_month(year, month)?;
    if day < 1 || day > max_day || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let (millis, zone_start) = match bytes.get(19) {
        Some(b'.') => {
            let zone_offset = bytes[20..].iter().position(|byte| !byte.is_ascii_digit())?;
            let digits = bytes.get(20..20 + zone_offset)?;
            (parse_fraction(digits)?, 20 + zone_offset)
        }
        Some(_) => (0, 19),
        None => return None,
    };
    let offset_millis = parse_zone(bytes.get(zone_start..)?)?;
    let days = days_from_civil(year, month as u32, day as u32);
    let local_millis = days
        .checked_mul(MILLIS_PER_DAY)?
        .checked_add(hour.checked_mul(MILLIS_PER_HOUR)?)?
        .checked_add(minute.checked_mul(MILLIS_PER_MINUTE)?)?
        .checked_add(second.checked_mul(MILLIS_PER_SECOND)?)?
        .checked_add(millis)?;
    local_millis.checked_sub(offset_millis).map(Timestamp)
}

/// 由 Unix 天数计算公历日期（Howard Hinnant 算法）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    (year, month as u32, day as u32)
}

/// 由公历日期计算 Unix 天数（Howard Hinnant 算法）。
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_and_known_date_format() {
        assert_eq!(Timestamp::EPOCH.to_rfc3339(), "1970-01-01T00:00:00Z");
        let y2k = Timestamp::from_unix_millis(946_684_800_000);
        assert_eq!(y2k.to_rfc3339(), "2000-01-01T00:00:00Z");
        assert_eq!(
            Timestamp::parse_rfc3339("2000-01-01T00:00:00Z").unwrap(),
            y2k
        );
    }

    #[test]
    fn parse_fraction_offset_and_roundtrip() {
        let parsed = Timestamp::parse_rfc3339("2024-02-29T12:34:56.789Z").unwrap();
        assert_eq!(parsed.to_rfc3339(), "2024-02-29T12:34:56.789Z");
        let with_offset = Timestamp::parse_rfc3339("2024-02-29T20:34:56.789+08:00").unwrap();
        assert_eq!(with_offset, parsed);
        let json = serde_json::to_string(&parsed).unwrap();
        assert_eq!(json, "\"2024-02-29T12:34:56.789Z\"");
        let back: Timestamp = serde_json::from_str(&json).unwrap();
        assert_eq!(back, parsed);
        assert_eq!(
            Timestamp::parse_rfc3339("1970-01-01T00:00:00.001Z")
                .unwrap()
                .as_unix_millis(),
            1
        );
    }

    #[test]
    fn rejects_invalid_timestamps() {
        for bad in [
            "",
            "2024-13-01T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2024-01-01 00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00",
            "2024-01-01T00:00:00.Z",
            "2024-01-01T00:00:00.1234567890Z",
            "2024-01-01T00:00:00+25:00",
        ] {
            assert!(
                Timestamp::parse_rfc3339(bad).is_err(),
                "should reject {bad}"
            );
        }
    }
}
