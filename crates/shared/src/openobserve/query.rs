//! Read-only queries: logs, metrics and traces.
//!
//! Times are epoch microseconds, which is what `OpenObserve` stores in
//! `_timestamp`.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Client, Error, Method, encode_segment};

/// Accepted time formats, shown in every time-parsing error.
const TIME_FORMATS: &str = "use `now`, a relative time such as `15m`, `24h` or `7d` \
     (units s, m, h, d, w; meaning that long ago), an RFC 3339 timestamp, \
     or epoch microseconds";

/// Epoch microseconds below this (early 1973) are almost certainly seconds
/// or milliseconds passed by mistake.
const MIN_EPOCH_MICROS: i64 = 100_000_000_000_000;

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
    /// SQL that is not a single read-only query.
    NotReadOnly(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTime(value) => {
                write!(f, "invalid time `{value}`: {TIME_FORMATS}")?;
                if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
                    write!(f, " (this looks like epoch seconds or milliseconds)")?;
                }
                Ok(())
            }
            Self::StartAfterEnd => write!(f, "start time is after end time"),
            Self::InvalidLimit => write!(f, "limit must be at least 1"),
            Self::InvalidIdentifier(message) => write!(f, "{message}"),
            Self::NotReadOnly(reason) => {
                write!(f, "only a single SELECT or WITH query is allowed: {reason}")
            }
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
        let micros = input.parse::<i64>().map_err(|_| invalid())?;
        if micros < MIN_EPOCH_MICROS {
            return Err(invalid());
        }
        return Ok(micros);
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

/// Rows returned when no limit is given.
pub const DEFAULT_LIMIT: u32 = 100;
/// The most rows any query returns.
pub const MAX_LIMIT: u32 = 1000;

/// A default `PromQL` step aims for this many points, and is at least this many seconds.
const TARGET_POINTS: u64 = 300;
const MIN_STEP_SECS: u64 = 15;

/// Applies the default row limit and the hard cap.
///
/// # Errors
///
/// Returns [`QueryError::InvalidLimit`] for a limit of zero.
pub fn clamp_limit(limit: Option<u32>) -> Result<u32, QueryError> {
    match limit {
        None => Ok(DEFAULT_LIMIT),
        Some(0) => Err(QueryError::InvalidLimit),
        Some(n) => Ok(n.min(MAX_LIMIT)),
    }
}

/// Checks that `sql` is one statement starting with `SELECT` or `WITH`.
///
/// This is a guard on top of the server's own checks: the client logs in as
/// root, so a write must never reach the server by accident.
///
/// # Errors
///
/// Returns [`QueryError::NotReadOnly`] for any other first keyword, or for a
/// `;` outside quotes that is followed by more text.
pub fn check_read_only_sql(sql: &str) -> Result<(), QueryError> {
    let body = skip_comments(sql);
    let keyword: String = body
        .chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_uppercase();
    if keyword != "SELECT" && keyword != "WITH" {
        return Err(QueryError::NotReadOnly(if keyword.is_empty() {
            "no statement found".to_owned()
        } else {
            format!("statement starts with `{keyword}`")
        }));
    }
    let mut quote: Option<char> = None;
    for (index, ch) in body.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (None, '\'' | '"') => quote = Some(ch),
            (None, ';') if !body[index + 1..].trim().is_empty() => {
                return Err(QueryError::NotReadOnly(
                    "more than one statement".to_owned(),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Returns `sql` without leading whitespace, `--` comments and `/* */` comments.
fn skip_comments(mut sql: &str) -> &str {
    loop {
        sql = sql.trim_start();
        if let Some(rest) = sql.strip_prefix("--") {
            sql = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = sql.strip_prefix("/*") {
            sql = rest.split_once("*/").map_or("", |(_, after)| after);
        } else {
            return sql;
        }
    }
}

fn to_secs(us: i64) -> i64 {
    us.div_euclid(1_000_000)
}

/// Every method is read-only. Each returns the server's JSON response as is.
impl Client {
    /// Lists streams of one type, with their stats.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status.
    pub fn streams(&self, stream_type: StreamType) -> Result<Value, Error> {
        self.get_json(&format!("/streams?type={}", stream_type.as_str()))
    }

    /// Returns a stream's field names and types.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status.
    pub fn stream_schema(&self, stream: &str, stream_type: StreamType) -> Result<Value, Error> {
        self.get_json(&format!(
            "/streams/{}/schema?type={}",
            encode_segment(stream),
            stream_type.as_str()
        ))
    }

    /// Runs an SQL query over one time range.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status,
    /// which includes SQL the server rejects.
    pub fn search(
        &self,
        sql: &str,
        stream_type: StreamType,
        range: TimeRange,
        limit: u32,
    ) -> Result<Value, Error> {
        check_read_only_sql(sql)?;
        let body = json!({
            "query": {
                "sql": sql,
                "start_time": range.start_us,
                "end_time": range.end_us,
                "from": 0,
                "size": limit,
            }
        });
        let text = self.request(
            Method::Post,
            &format!("/_search?type={}", stream_type.as_str()),
            Some(&body),
        )?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Evaluates a `PromQL` expression at one instant.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status.
    pub fn promql_query(&self, query: &str, time_us: i64) -> Result<Value, Error> {
        self.get_json(&format!(
            "/prometheus/api/v1/query?query={}&time={}",
            encode_segment(query),
            to_secs(time_us)
        ))
    }

    /// Evaluates a `PromQL` expression over a range.
    ///
    /// Without a step, picks one that gives about 300 points, at least 15s.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status.
    pub fn promql_range(
        &self,
        query: &str,
        range: TimeRange,
        step_secs: Option<u64>,
    ) -> Result<Value, Error> {
        let start = to_secs(range.start_us);
        let end = to_secs(range.end_us);
        let step = step_secs.unwrap_or_else(|| {
            let span = u64::try_from(end - start).unwrap_or(0);
            span.div_ceil(TARGET_POINTS).max(MIN_STEP_SECS)
        });
        self.get_json(&format!(
            "/prometheus/api/v1/query_range?query={}&start={start}&end={end}&step={step}s",
            encode_segment(query)
        ))
    }

    /// Lists recent traces in a trace stream.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures or a non-success status.
    pub fn search_traces(
        &self,
        stream: &str,
        filter: Option<&str>,
        range: TimeRange,
        limit: u32,
    ) -> Result<Value, Error> {
        let filter = filter
            .map(|f| format!("filter={}&", encode_segment(f)))
            .unwrap_or_default();
        self.get_json(&format!(
            "/{}/traces/latest?{filter}start_time={}&end_time={}&from=0&size={limit}",
            encode_segment(stream),
            range.start_us,
            range.end_us
        ))
    }

    /// Returns every span of one trace, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidQuery`] without sending anything when
    /// `trace_id` is not hex or `stream` contains a double quote, and any
    /// other [`Error`] the search returns.
    pub fn get_trace(
        &self,
        stream: &str,
        trace_id: &str,
        range: TimeRange,
    ) -> Result<Value, Error> {
        if trace_id.is_empty() || !trace_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(QueryError::InvalidIdentifier(format!(
                "trace_id must be hexadecimal, got `{trace_id}`"
            ))
            .into());
        }
        if stream.is_empty() || stream.contains('"') {
            return Err(
                QueryError::InvalidIdentifier(format!("invalid stream name `{stream}`")).into(),
            );
        }
        let sql =
            format!("SELECT * FROM \"{stream}\" WHERE trace_id = '{trace_id}' ORDER BY start_time");
        self.search(&sql, StreamType::Traces, range, MAX_LIMIT)
    }

    fn get_json(&self, path: &str) -> Result<Value, Error> {
        let text = self.request(Method::Get, path, None)?;
        Ok(serde_json::from_str(&text)?)
    }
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

    #[test]
    fn small_integers_are_rejected_as_likely_seconds() {
        let err = parse_time("1796644800", NOW).unwrap_err();
        assert!(matches!(err, QueryError::InvalidTime(_)), "{err:?}");
        assert!(
            err.to_string().contains("looks like epoch seconds"),
            "{err}"
        );
        assert!(parse_time("1796644800000", NOW).is_err());
    }

    #[test]
    fn read_only_sql_is_accepted() {
        for sql in [
            "SELECT 1",
            "  -- note\n/* block */ select count(*) FROM \"logs\"",
            "WITH a AS (SELECT 1) SELECT * FROM a",
            "SELECT ';' AS semi, \"a;b\" FROM t",
            "SELECT 1;  ",
        ] {
            assert_eq!(check_read_only_sql(sql), Ok(()), "{sql}");
        }
    }

    #[test]
    fn writing_sql_is_rejected() {
        for sql in [
            "",
            "DELETE FROM x",
            "CREATE TABLE t AS SELECT 1",
            "COPY (SELECT 1) TO '/tmp/x'",
            "SELECT 1; DROP TABLE x",
            "/* SELECT */ INSERT INTO x VALUES (1)",
            "SELECTED",
        ] {
            assert!(
                matches!(check_read_only_sql(sql), Err(QueryError::NotReadOnly(_))),
                "{sql}"
            );
        }
    }
}

#[cfg(test)]
mod client_tests {
    use serde_json::json;

    use super::super::test_support::serve_once;
    use super::super::{Client, Config, Error};
    use super::*;

    const RANGE: TimeRange = TimeRange {
        start_us: 1,
        end_us: 2,
    };

    fn client_for(base: &str) -> Client {
        Client::new(Config::new(base, "default", "root@example.com", "pw"))
    }

    fn hour_range() -> TimeRange {
        TimeRange {
            start_us: 0,
            end_us: 3_600_000_000,
        }
    }

    #[test]
    fn streams_sends_type() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base).streams(StreamType::Metrics).unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /api/default/streams?type=metrics "),
            "{request}"
        );
    }

    #[test]
    fn stream_schema_encodes_name() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .stream_schema("my logs/x", StreamType::Logs)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("GET /api/default/streams/my%20logs%2Fx/schema?type=logs "),
            "{request}"
        );
    }

    #[test]
    fn search_posts_query_body() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        let value = client_for(&base)
            .search("SELECT 1", StreamType::Logs, RANGE, DEFAULT_LIMIT)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /api/default/_search?type=logs "),
            "{request}"
        );
        for part in [
            r#""sql":"SELECT 1""#,
            r#""start_time":1"#,
            r#""end_time":2"#,
            r#""size":100"#,
        ] {
            assert!(request.contains(part), "missing {part} in {request}");
        }
        assert_eq!(value, json!({"ok": true}));
    }

    #[test]
    fn promql_query_sends_seconds() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .promql_query("up == 1", 1_796_644_800_000_000)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with(
                "GET /api/default/prometheus/api/v1/query?query=up%20%3D%3D%201&time=1796644800 "
            ),
            "{request}"
        );
    }

    #[test]
    fn promql_range_default_step_for_one_hour() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .promql_range("up", hour_range(), None)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with(
                "GET /api/default/prometheus/api/v1/query_range?query=up&start=0&end=3600&step=15s "
            ),
            "{request}"
        );
    }

    #[test]
    fn promql_range_default_step_for_seven_days() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        let week = TimeRange {
            start_us: 0,
            end_us: 7 * 86_400 * 1_000_000,
        };
        client_for(&base).promql_range("up", week, None).unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("&step=2016s "), "{request}");
    }

    #[test]
    fn promql_range_uses_given_step() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .promql_range("up", hour_range(), Some(60))
            .unwrap();
        let request = server.join().unwrap();
        assert!(request.contains("&step=60s "), "{request}");
    }

    #[test]
    fn search_traces_omits_missing_filter() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .search_traces("default", None, RANGE, 10)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with(
                "GET /api/default/default/traces/latest?start_time=1&end_time=2&from=0&size=10 "
            ),
            "{request}"
        );
    }

    #[test]
    fn search_traces_encodes_filter() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .search_traces("default", Some("service_name='api'"), RANGE, 10)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.contains("?filter=service_name%3D%27api%27&start_time=1"),
            "{request}"
        );
    }

    #[test]
    fn get_trace_rejects_quote_injection() {
        // Nothing listens on port 9, so a sent request would fail differently.
        let err = client_for("http://127.0.0.1:9")
            .get_trace("default", "x' OR '1'='1", RANGE)
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidQuery(QueryError::InvalidIdentifier(_))),
            "{err:?}"
        );
    }

    #[test]
    fn get_trace_rejects_quoted_stream() {
        let err = client_for("http://127.0.0.1:9")
            .get_trace("a\" OR 1=1 --", "abc123", RANGE)
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidQuery(QueryError::InvalidIdentifier(_))),
            "{err:?}"
        );
    }

    #[test]
    fn get_trace_builds_sql() {
        let (base, server) = serve_once("200 OK", r#"{"ok":true}"#);
        client_for(&base)
            .get_trace("default", "abc123", RANGE)
            .unwrap();
        let request = server.join().unwrap();
        assert!(
            request.starts_with("POST /api/default/_search?type=traces "),
            "{request}"
        );
        assert!(
            request.contains(
                r#"SELECT * FROM \"default\" WHERE trace_id = 'abc123' ORDER BY start_time"#
            ),
            "{request}"
        );
        assert!(request.contains(r#""size":1000"#), "{request}");
    }

    #[test]
    fn clamp_limit_defaults_caps_and_rejects_zero() {
        assert_eq!(clamp_limit(None), Ok(100));
        assert_eq!(clamp_limit(Some(5000)), Ok(1000));
        assert_eq!(clamp_limit(Some(7)), Ok(7));
        assert_eq!(clamp_limit(Some(0)), Err(QueryError::InvalidLimit));
    }

    #[test]
    fn search_rejects_writing_sql_without_sending() {
        let err = client_for("http://127.0.0.1:9")
            .search("DROP TABLE x", StreamType::Logs, RANGE, 10)
            .unwrap_err();
        assert!(
            matches!(err, Error::InvalidQuery(QueryError::NotReadOnly(_))),
            "{err:?}"
        );
    }

    #[test]
    fn api_error_passes_status() {
        let (base, server) = serve_once("400 Bad Request", r#"{"message":"bad sql"}"#);
        let err = client_for(&base)
            .search("SELECT nope", StreamType::Logs, RANGE, 10)
            .unwrap_err();
        server.join().unwrap();
        assert!(
            matches!(&err, Error::Api { status: 400, message } if message == "bad sql"),
            "{err:?}"
        );
    }
}
