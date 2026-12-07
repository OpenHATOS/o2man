//! Read-only queries: logs, metrics and traces.
//!
//! Times are epoch microseconds, which is what `OpenObserve` stores in
//! `_timestamp`.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

/// Accepted time formats, shown in every time-parsing error.
const TIME_FORMATS: &str = "use `now`, a relative time such as `15m`, `24h` or `7d` \
     (units s, m, h, d, w; meaning that long ago), an RFC 3339 timestamp, \
     or epoch microseconds";

/// Default look-back when no start time is given.
const DEFAULT_START: &str = "1h";

/// The kind of data a stream holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamType {
    /// Log records.
    #[default]
    Logs,
    /// Metric samples.
    Metrics,
    /// Trace spans.
    Traces,
}

impl StreamType {
    /// The name `OpenObserve` uses in its `type` query parameter.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Metrics => "metrics",
            Self::Traces => "traces",
        }
    }
}

impl FromStr for StreamType {
    type Err = QueryError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "logs" => Ok(Self::Logs),
            "metrics" => Ok(Self::Metrics),
            "traces" => Ok(Self::Traces),
            other => Err(QueryError::InvalidIdentifier(format!(
                "unknown stream type `{other}`; use logs, metrics or traces"
            ))),
        }
    }
}

/// A rejected query argument. Nothing is sent to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// A time value in none of the accepted formats.
    InvalidTime(String),
    /// The range starts after it ends.
    StartAfterEnd,
    /// A row limit of zero.
    InvalidLimit,
    /// A name or ID that is malformed or unsafe to put in a query.
    InvalidIdentifier(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTime(value) => write!(f, "invalid time `{value}`: {TIME_FORMATS}"),
            Self::StartAfterEnd => write!(f, "start time is after end time"),
            Self::InvalidLimit => write!(f, "limit must be at least 1"),
            Self::InvalidIdentifier(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for QueryError {}

/// A closed time range in epoch microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeRange {
    /// Start, inclusive.
    pub start_us: i64,
    /// End, inclusive.
    pub end_us: i64,
}

impl TimeRange {
    /// Resolves optional start and end strings, defaulting to the last hour.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError::InvalidTime`] for an unparseable value and
    /// [`QueryError::StartAfterEnd`] when the range is backwards.
    pub fn resolve(
        start: Option<&str>,
        end: Option<&str>,
        now_us: i64,
    ) -> Result<Self, QueryError> {
        let start_us = parse_time(start.unwrap_or(DEFAULT_START), now_us)?;
        let end_us = parse_time(end.unwrap_or("now"), now_us)?;
        if start_us > end_us {
            return Err(QueryError::StartAfterEnd);
        }
        Ok(Self { start_us, end_us })
    }
}

/// The current time in epoch microseconds.
#[must_use]
pub fn now_us() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX)
}

/// Parses one time value into epoch microseconds.
///
/// # Errors
///
/// Returns [`QueryError::InvalidTime`] when `input` is in none of the
/// accepted formats, or a relative time would overflow.
pub fn parse_time(input: &str, now_us: i64) -> Result<i64, QueryError> {
    let input = input.trim();
    let invalid = || QueryError::InvalidTime(input.to_owned());

    if input == "now" {
        return Ok(now_us);
    }
    if !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit()) {
        return input.parse::<i64>().map_err(|_| invalid());
    }
    if let Some(at) = parse_relative(input).and_then(|ago| now_us.checked_sub(ago)) {
        return Ok(at);
    }
    input
        .parse::<jiff::Timestamp>()
        .map(jiff::Timestamp::as_microsecond)
        .map_err(|_| invalid())
}

/// Parses `<positive integer><unit>` into microseconds.
///
/// Returns `None` when `input` is not a valid relative time, including a
/// zero amount or one that overflows.
fn parse_relative(input: &str) -> Option<i64> {
    let unit = input.chars().last()?;
    let digits = &input[..input.len() - unit.len_utf8()];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let seconds_per_unit: i64 = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        'w' => 604_800,
        _ => return None,
    };
    digits
        .parse::<i64>()
        .ok()
        .filter(|&n| n > 0)
        .and_then(|n| n.checked_mul(seconds_per_unit))
        .and_then(|s| s.checked_mul(1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000_000;

    #[test]
    fn now_is_now() {
        assert_eq!(parse_time("now", NOW), Ok(NOW));
    }

    #[test]
    fn relative_times_count_back_from_now() {
        assert_eq!(parse_time("30s", NOW), Ok(NOW - 30_000_000));
        assert_eq!(parse_time("15m", NOW), Ok(NOW - 900_000_000));
        assert_eq!(parse_time("2h", NOW), Ok(NOW - 7_200_000_000));
        assert_eq!(parse_time("7d", NOW), Ok(NOW - 604_800_000_000));
        assert_eq!(parse_time("1w", NOW), Ok(NOW - 604_800_000_000));
    }

    #[test]
    fn rfc3339_parses_to_micros() {
        assert_eq!(
            parse_time("2026-12-07T12:00:00Z", NOW),
            Ok(1_796_644_800_000_000)
        );
    }

    #[test]
    fn integer_is_epoch_micros() {
        assert_eq!(
            parse_time("1796644800000000", NOW),
            Ok(1_796_644_800_000_000)
        );
    }

    #[test]
    fn malformed_times_are_rejected_with_help() {
        for bad in ["15x", "-5m", "yesterday", "", "0m", "99999999999999999w"] {
            let err = parse_time(bad, NOW).unwrap_err();
            assert!(matches!(err, QueryError::InvalidTime(_)), "{bad}: {err:?}");
            let text = err.to_string();
            assert!(text.contains("15m") && text.contains("RFC 3339"), "{text}");
        }
    }

    #[test]
    fn default_range_is_last_hour() {
        assert_eq!(
            TimeRange::resolve(None, None, NOW),
            Ok(TimeRange {
                start_us: NOW - 3_600_000_000,
                end_us: NOW
            })
        );
    }

    #[test]
    fn start_after_end_is_rejected() {
        assert_eq!(
            TimeRange::resolve(Some("now"), Some("1h"), NOW),
            Err(QueryError::StartAfterEnd)
        );
    }

    #[test]
    fn stream_type_parses() {
        assert_eq!("traces".parse::<StreamType>(), Ok(StreamType::Traces));
        assert_eq!("metrics".parse::<StreamType>(), Ok(StreamType::Metrics));
        assert_eq!(StreamType::default(), StreamType::Logs);
        assert_eq!(StreamType::Logs.as_str(), "logs");
        assert!("bogus".parse::<StreamType>().is_err());
    }
}
