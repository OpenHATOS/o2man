# o2man MCP Query Server Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an `o2man-mcp` stdio MCP server that gives agents read-only query access to OpenObserve logs, metrics and traces.

**Architecture:** Query logic (time parsing, request building) goes in `o2man-shared` as blocking methods on the existing `Client` that return the server's JSON as `serde_json::Value`. A new `crates/mcp` crate wraps those in `rmcp` tools and calls them through `tokio::task::spawn_blocking`.

**Tech Stack:** Rust 2024 (workspace MSRV 1.88), `ureq` 3 (existing), `jiff` 1.1 (RFC 3339 parsing), `rmcp` 3.12 (`server`, `macros`, `transport-io`), `tokio` 1, `schemars` 1.

**Spec:** `docs/superpowers/specs/2026-12-07-mcp-query-server-design.md`

## Global Constraints

- Every tool is read-only. No tool may call PUT, DELETE, or any users/tokens endpoint. The only POST allowed is `/_search`.
- Configuration comes from the same env vars as the CLI: `OPENOBSERVE_URL`, `OPENOBSERVE_ROOT_EMAIL`, `OPENOBSERVE_ROOT_PASSWORD`, `OPENOBSERVE_ORG` (via `Config::from_env()`).
- Time values: relative `15m` / `24h` / `7d` (units `s`, `m`, `h`, `d`, `w`; means "that long ago"), `now`, RFC 3339, or integer epoch microseconds. Default range is the last hour.
- Row limit: default 100, hard cap 1000.
- Tool output is the server's JSON response, pretty-printed as text. API errors become MCP tool errors that carry the HTTP status and message.
- Workspace lints apply (`clippy::pedantic` warns, `unsafe_code` forbidden). `cargo clippy --workspace --all-targets` must be warning-free.
- Never log or return the password. `Config`'s `Debug` already redacts it; don't add any other path that prints it.

## Review Focus

1. **Quotes in `trace_id` or the stream name for `get_trace`.** These get put into SQL, so a value like `x' OR '1'='1` must be rejected before any request. `trace_id` must be ASCII hex; the stream name must not contain `"`. Test in Task 2.
2. **`start` later than `end`.** Expect a clear invalid-argument error, with no request sent. Test in Task 1.
3. **`limit` of 0 or 5000.** 0 is rejected; anything over 1000 is clamped to 1000. Test in Task 2.
4. **Stream names with spaces or `/` in path-based calls** (`get_stream_schema`, `search_traces`). They must be percent-encoded with the existing `encode_segment`. Test in Task 2.
5. **Malformed time strings** (`15x`, `-5m`, `yesterday`). Expect an error that lists the accepted formats, not a panic or a silent default. Test in Task 1.

---

### Task 1: Time ranges and stream types in `o2man-shared`

**Files:**
- Create: `crates/shared/src/openobserve/query.rs` (types and parsing in this task; client methods in Task 2)
- Modify: `crates/shared/src/openobserve.rs` (add `pub mod query;`)
- Modify: `crates/shared/Cargo.toml` (add `jiff = "1.1.0"`)

**Interfaces:**
- Produces:
  - `pub enum StreamType { Logs, Metrics, Traces }` with `as_str(self) -> &'static str` (`"logs"`, `"metrics"`, `"traces"`), `Default` = `Logs`, and `serde::Deserialize` (lowercase) plus `FromStr`.
  - `pub struct TimeRange { pub start_us: i64, pub end_us: i64 }`
  - `pub fn parse_time(input: &str, now_us: i64) -> Result<i64, QueryError>`: returns epoch microseconds.
  - `impl TimeRange { pub fn resolve(start: Option<&str>, end: Option<&str>, now_us: i64) -> Result<Self, QueryError> }`: defaults are start = `1h`, end = `now`.
  - `pub fn now_us() -> i64` (from `SystemTime`).
  - `pub enum QueryError { InvalidTime(String), StartAfterEnd, InvalidLimit, InvalidIdentifier(String) }` implementing `Display` and `std::error::Error`.
  - Add `Error::InvalidQuery(QueryError)` to the existing `openobserve::Error` (include it in `Display` and `source`), plus `From<QueryError> for Error`.

- [ ] **Step 1: Write the failing tests** in `query.rs`'s `mod tests`, using `const NOW: i64 = 1_800_000_000_000_000;`:
  - `parse_time("now", NOW) == Ok(NOW)`
  - `parse_time("15m", NOW) == Ok(NOW - 900_000_000)`; also `"2h"`, `"7d"`, `"1w"`, `"30s"`
  - `parse_time("2026-12-07T12:00:00Z", NOW) == Ok(1_796_644_800_000_000)`
  - `parse_time("1796644800000000", NOW) == Ok(1_796_644_800_000_000)`
  - `"15x"`, `"-5m"`, `"yesterday"`, `""` all return `Err(QueryError::InvalidTime(_))`, and the `Display` text contains `"15m"` and `"RFC 3339"`
  - `TimeRange::resolve(None, None, NOW) == Ok(TimeRange { start_us: NOW - 3_600_000_000, end_us: NOW })`
  - `TimeRange::resolve(Some("now"), Some("1h"), NOW) == Err(QueryError::StartAfterEnd)`
  - `"traces".parse::<StreamType>() == Ok(StreamType::Traces)`, and `"bogus"` is an error

- [ ] **Step 2: Run** `cargo test -p o2man-shared query::`. Expected: FAIL to compile (module missing).

- [ ] **Step 3: Implement** the types and functions above. Parse RFC 3339 with `jiff::Timestamp`, using `as_microsecond()`. Relative: digits followed by exactly one unit char; the number must be > 0; use checked arithmetic and map overflow to `InvalidTime`.

- [ ] **Step 4: Run** `cargo test -p o2man-shared`. Expected: all pass, including the existing tests.

- [ ] **Step 5: Commit** with `git commit -m "feat(shared): add time range and stream type parsing for queries"`

### Task 2: Query client methods in `o2man-shared`

**Files:**
- Modify: `crates/shared/src/openobserve/query.rs`

**Interfaces:**
- Consumes: Task 1 types; `Client::request(Method, &str, Option<&Value>)`, `encode_segment`, and `test_support::serve_once` from `openobserve.rs`.
- Produces (all `&self` on `Client`, all returning `Result<serde_json::Value, Error>`):
  - `pub const DEFAULT_LIMIT: u32 = 100; pub const MAX_LIMIT: u32 = 1000;`
  - `pub fn clamp_limit(limit: Option<u32>) -> Result<u32, QueryError>`: `None` gives 100, `0` is `InvalidLimit`, `>1000` gives 1000.
  - `streams(stream_type: StreamType)` → `GET /streams?type={t}`
  - `stream_schema(stream: &str, stream_type: StreamType)` → `GET /streams/{enc}/schema?type={t}`
  - `search(sql: &str, stream_type: StreamType, range: TimeRange, limit: u32)` → `POST /_search?type={t}` with body `{"query":{"sql":sql,"start_time":start_us,"end_time":end_us,"from":0,"size":limit}}`
  - `promql_query(query: &str, time_us: i64)` → `GET /prometheus/api/v1/query?query={enc}&time={secs}`
  - `promql_range(query: &str, range: TimeRange, step_secs: Option<u64>)` → `GET /prometheus/api/v1/query_range?query={enc}&start={secs}&end={secs}&step={step}s`. The default step is `max(15, ceil(range_secs / 300))`.
  - `search_traces(stream: &str, filter: Option<&str>, range: TimeRange, limit: u32)` → `GET /{enc}/traces/latest?filter={enc}&start_time={us}&end_time={us}&from=0&size={limit}`. Leave out `filter=` when it is `None`.
  - `get_trace(stream: &str, trace_id: &str, range: TimeRange)`: checks `trace_id` is non-empty ASCII hex and `stream` has no `"` (otherwise `InvalidIdentifier`), then calls `search` with SQL `SELECT * FROM "{stream}" WHERE trace_id = '{trace_id}' ORDER BY start_time`, `StreamType::Traces`, and `MAX_LIMIT`.
  - Percent-encode query-string values with `encode_segment`. Seconds are `us / 1_000_000`.

- [ ] **Step 1: Write the failing tests**, one per method, using `serve_once("200 OK", r#"{"ok":true}"#)` and a `client_for` helper like the one in `users.rs`. Assert on the captured request text:
  - `streams_sends_type`: starts with `GET /api/default/streams?type=metrics `
  - `stream_schema_encodes_name`: stream `"my logs/x"` gives a line starting with `GET /api/default/streams/my%20logs%2Fx/schema?type=logs `
  - `search_posts_query_body`: starts with `POST /api/default/_search?type=logs `; the body contains `"sql":"SELECT 1"`, `"start_time":1`, `"end_time":2`, `"size":100`; the returned value equals `json!({"ok":true})`
  - `promql_range_default_step`: a range of 1h gives `step=15s`; a range of 7d gives `step=2016s`
  - `search_traces_omits_missing_filter`: the request line contains no `filter=`
  - `get_trace_rejects_quote_injection`: `trace_id = "x' OR '1'='1"` gives `Err(Error::InvalidQuery(QueryError::InvalidIdentifier(_)))` and no server is contacted (use an unbound URL such as `http://127.0.0.1:9`, so any request would fail with a different error)
  - `get_trace_builds_sql`: the body contains `WHERE trace_id = 'abc123'`
  - `clamp_limit`: `None`→100, `Some(5000)`→1000, `Some(0)`→`Err(InvalidLimit)`
  - `api_error_passes_status`: `serve_once("400 Bad Request", r#"{"message":"bad sql"}"#)` with `search` gives `Error::Api { status: 400, message: "bad sql" }`

- [ ] **Step 2: Run** `cargo test -p o2man-shared query::`. Expected: FAIL (methods missing).

- [ ] **Step 3: Implement** the methods in an `impl Client` block in `query.rs`.

- [ ] **Step 4: Run** `cargo test -p o2man-shared && cargo clippy -p o2man-shared --all-targets`. Expected: pass, no warnings.

- [ ] **Step 5: Commit** with `git commit -m "feat(shared): add read-only OpenObserve query methods"`

### Task 3: `o2man-mcp` crate and tools

**Files:**
- Create: `crates/mcp/Cargo.toml` (package `o2man-mcp`, `[[bin]] name = "o2man-mcp"`, workspace package fields and lints, same layout as `crates/cli/Cargo.toml`)
- Create: `crates/mcp/src/lib.rs` (the `QueryServer` type and tools, so tests can reach it)
- Create: `crates/mcp/src/main.rs` (loads config, serves on stdio)
- Create: `crates/mcp/tests/server.rs`
- Modify: `Cargo.toml` (add `"crates/mcp"` to `members`)

Dependencies: `o2man-shared.workspace = true`, `rmcp = { version = "3.12.1", default-features = false, features = ["base64", "macros", "server", "transport-io"] }` (this drops chrono, see the rmcp README), `tokio = { version = "1.54.1", features = ["macros", "rt-multi-thread", "io-std"] }`, `schemars = "1.2.3"`, `serde`, `serde_json`. Dev-dependencies: rmcp with `client` added, and tokio `io-util`.

**Interfaces:**
- Consumes: everything Task 2 produces.
- Produces: `pub struct QueryServer` with `pub fn new(client: o2man_shared::openobserve::Client) -> Self`, implementing `rmcp::ServerHandler` via `#[tool_router]` / `#[tool_handler]`. Tool names and argument structs (`Deserialize + JsonSchema`, optional fields as `Option`):
  - `list_streams { stream_type: Option<String> }`
  - `get_stream_schema { stream: String, stream_type: Option<String> }`
  - `search { sql: String, stream_type: Option<String>, start: Option<String>, end: Option<String>, limit: Option<u32> }`
  - `promql_query { query: String, time: Option<String> }`
  - `promql_range { query: String, start: Option<String>, end: Option<String>, step_seconds: Option<u64> }`
  - `search_traces { stream: String, filter: Option<String>, start: Option<String>, end: Option<String>, limit: Option<u32> }`
  - `get_trace { stream: String, trace_id: String, start: Option<String>, end: Option<String> }`
- Each tool's description says it is read-only, lists the accepted time formats, and (for `search`) notes that OpenObserve SQL quotes stream names in double quotes and uses `_timestamp` in microseconds. `get_info` sets instructions telling the agent to call `list_streams` and `get_stream_schema` before writing SQL.
- Error mapping: bad arguments (`QueryError`, unknown `stream_type`) become `ErrorData::invalid_params`. `Error::Api` / `Request` / `Json` become a `CallToolResult::error` whose text is the error's `Display`. Success is `CallToolResult::success(vec![Content::text(serde_json::to_string_pretty(&value))])`.
- Each tool clones the `Client` (it is `Clone`; if not, wrap it in `Arc`) into `tokio::task::spawn_blocking`.

- [ ] **Step 1: Write the failing tests** in `crates/mcp/tests/server.rs`. Connect an rmcp client to `QueryServer` over `tokio::io::duplex(65536)`, following the pattern in rmcp's `tests/test_progress_subscriber.rs`. Write a small local one-shot HTTP stub, since `serve_once` is test-only in the shared crate.
  - `lists_exactly_the_read_only_tools`: `list_all_tools()` names, sorted, equal `["get_stream_schema","get_trace","list_streams","promql_query","promql_range","search","search_traces"]`
  - `search_returns_pretty_json`: with the stub returning `{"hits":[{"a":1}]}`, `call_tool("search", {"sql":"SELECT 1"})` text content parses back to that JSON, and `is_error != Some(true)`
  - `api_error_is_tool_error`: with the stub returning `400` and `{"message":"bad sql"}`, `is_error == Some(true)` and the text contains `HTTP 400` and `bad sql`
  - `bad_time_is_invalid_params`: `start: "yesterday"` gives an `Err` from `call_tool` (a protocol error, not a tool result)

- [ ] **Step 2: Run** `cargo test -p o2man-mcp`. Expected: FAIL (crate does not compile yet).

- [ ] **Step 3: Implement** `lib.rs`, then `main.rs`. `main.rs` builds `Config::from_env()`. If that fails, it prints `error: <msg>` to stderr and exits 1. Otherwise it runs `QueryServer::new(Client::new(cfg)).serve(rmcp::transport::stdio()).await?.waiting().await`. Write nothing to stdout except protocol traffic.

- [ ] **Step 4: Run** `cargo test --workspace && cargo clippy --workspace --all-targets`. Expected: pass, no warnings.

- [ ] **Step 5: Smoke test** over stdio, without a server: `printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' | OPENOBSERVE_URL=http://127.0.0.1:9 OPENOBSERVE_ROOT_EMAIL=a@b.c OPENOBSERVE_ROOT_PASSWORD=x cargo run -q -p o2man-mcp`. Expected: one JSON-RPC result line containing `"serverInfo"`.

- [ ] **Step 6: Commit** with `git commit -m "feat(mcp): add read-only o2man-mcp server"`

### Task 4: Docs and install

**Files:**
- Modify: `skills/o2man/SKILL.md` (new `## MCP server` section)

- [ ] **Step 1: Write the section.** Say that `o2man-mcp` is a read-only query server for logs, metrics and traces, that it uses the same env vars, and that it has the same rule about never printing them. Give the registration command, which injects secrets through sops: `claude mcp add o2man -- sops exec-env "$HOME/secrets/secrets.env" o2man-mcp`. Include the tool list with one line each, and the time-format and limit rules from Global Constraints.

- [ ] **Step 2: Build and link.** Run `cargo build --release`, then `ln -sfn "$PWD/target/release/o2man-mcp" ~/.cargo/bin/o2man-mcp`. This is a symlink, the same as the existing `o2man` and `o2man-gui` links; the user chose symlinks over `cargo install`. Verify: `ls -l ~/.cargo/bin/o2man-mcp` points into `target/release`.

- [ ] **Step 3: Live check, if credentials are available.** Run `sops exec-env "$HOME/secrets/secrets.env" 'o2man ping'`. If it succeeds, send `initialize`, `notifications/initialized` and `tools/call list_streams` through `o2man-mcp` the same way and confirm that streams come back. Report the result without printing any env values. If no credentials are available, skip this and say so.

- [ ] **Step 4: Commit** with `git commit -m "docs: document o2man-mcp in the o2man skill"`
