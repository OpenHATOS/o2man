//! Read-only MCP server for `OpenObserve`.
//!
//! Every tool only reads: it lists streams, reads schemas, or runs a query.
//! Nothing here changes users, roles, tokens or data.

use o2man_shared::openobserve::query::{self, StreamType, TimeRange};
use o2man_shared::openobserve::{Client, Error};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

const INSTRUCTIONS: &str = "Read-only access to OpenObserve logs, metrics and traces. \
Call list_streams, then get_stream_schema, before writing SQL. \
Times accept `now`, a relative time such as `15m`, `24h` or `7d` (that long ago), \
an RFC 3339 timestamp, or epoch microseconds. The default range is the last hour. \
Results return at most 1000 rows; the default is 100.";

/// Arguments for `list_streams`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListStreamsArgs {
    /// `logs` (default), `metrics` or `traces`.
    pub stream_type: Option<String>,
}

/// Arguments for `get_stream_schema`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct StreamSchemaArgs {
    /// Stream name, as `list_streams` returns it.
    pub stream: String,
    /// `logs` (default), `metrics` or `traces`.
    pub stream_type: Option<String>,
}

/// Arguments for `search`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// SQL, for example `SELECT * FROM "default" WHERE level = 'error' ORDER BY _timestamp DESC`.
    pub sql: String,
    /// `logs` (default), `metrics` or `traces`.
    pub stream_type: Option<String>,
    /// Range start. Default `1h`.
    pub start: Option<String>,
    /// Range end. Default `now`.
    pub end: Option<String>,
    /// Maximum rows, 1 to 1000. Default 100.
    pub limit: Option<u32>,
}

/// Arguments for `promql_query`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PromqlQueryArgs {
    /// `PromQL` expression.
    pub query: String,
    /// Evaluation time. Default `now`.
    pub time: Option<String>,
}

/// Arguments for `promql_range`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct PromqlRangeArgs {
    /// `PromQL` expression.
    pub query: String,
    /// Range start. Default `1h`.
    pub start: Option<String>,
    /// Range end. Default `now`.
    pub end: Option<String>,
    /// Seconds between points. Default: about 300 points, at least 15s.
    pub step_seconds: Option<u64>,
}

/// Arguments for `search_traces`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchTracesArgs {
    /// Trace stream name.
    pub stream: String,
    /// Optional SQL `WHERE` condition, for example `service_name = 'api'`.
    pub filter: Option<String>,
    /// Range start. Default `1h`.
    pub start: Option<String>,
    /// Range end. Default `now`.
    pub end: Option<String>,
    /// Maximum traces, 1 to 1000. Default 100.
    pub limit: Option<u32>,
}

/// Arguments for `get_trace`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetTraceArgs {
    /// Trace stream name.
    pub stream: String,
    /// Hexadecimal trace ID.
    pub trace_id: String,
    /// Range start. Default `1h`; widen it for older traces.
    pub start: Option<String>,
    /// Range end. Default `now`.
    pub end: Option<String>,
}

/// MCP server exposing read-only `OpenObserve` queries.
#[derive(Debug, Clone)]
pub struct QueryServer {
    client: Client,
    #[expect(dead_code, reason = "read by the code #[tool_handler] generates")]
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl QueryServer {
    /// Creates a server that queries through `client`.
    #[must_use]
    pub fn new(client: Client) -> Self {
        Self {
            client,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "List streams of one type (logs, metrics or traces) with their stats. Read-only."
    )]
    async fn list_streams(
        &self,
        Parameters(args): Parameters<ListStreamsArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let stream_type = stream_type(args.stream_type.as_deref())?;
        self.run(move |client| client.streams(stream_type)).await
    }

    #[tool(
        description = "Show a stream's field names and types. Read-only. Call before writing SQL."
    )]
    async fn get_stream_schema(
        &self,
        Parameters(args): Parameters<StreamSchemaArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let stream_type = stream_type(args.stream_type.as_deref())?;
        self.run(move |client| client.stream_schema(&args.stream, stream_type))
            .await
    }

    #[tool(
        description = "Run an SQL query over logs, metrics or traces in a time range. Read-only. \
Quote stream names in double quotes. `_timestamp` is epoch microseconds. \
Times: `now`, `15m`/`24h`/`7d` ago, RFC 3339, or epoch microseconds. Default range: last hour. \
Limit 1-1000, default 100."
    )]
    async fn search(
        &self,
        Parameters(args): Parameters<SearchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let stream_type = stream_type(args.stream_type.as_deref())?;
        let range = range(args.start.as_deref(), args.end.as_deref())?;
        let limit = query::clamp_limit(args.limit).map_err(invalid)?;
        self.run(move |client| client.search(&args.sql, stream_type, range, limit))
            .await
    }

    #[tool(
        description = "Evaluate a PromQL expression over metrics at one instant. Read-only. \
OpenObserve requires a metric name in every selector: `rate(http_requests_total[5m])` works, \
`{__name__=~\"http_.*\"}` is rejected. Use list_streams with stream_type metrics to find names. \
Time: `now` (default), `15m`/`24h` ago, RFC 3339, or epoch microseconds."
    )]
    async fn promql_query(
        &self,
        Parameters(args): Parameters<PromqlQueryArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let now = query::now_us();
        let time =
            query::parse_time(args.time.as_deref().unwrap_or("now"), now).map_err(invalid)?;
        self.run(move |client| client.promql_query(&args.query, time))
            .await
    }

    #[tool(
        description = "Evaluate a PromQL expression over metrics across a time range. Read-only. \
OpenObserve requires a metric name in every selector: `rate(http_requests_total[5m])` works, \
`{__name__=~\"http_.*\"}` is rejected. Use list_streams with stream_type metrics to find names. \
Times: `now`, `15m`/`24h`/`7d` ago, RFC 3339, or epoch microseconds. Default range: last hour."
    )]
    async fn promql_range(
        &self,
        Parameters(args): Parameters<PromqlRangeArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let range = range(args.start.as_deref(), args.end.as_deref())?;
        self.run(move |client| client.promql_range(&args.query, range, args.step_seconds))
            .await
    }

    #[tool(
        description = "List recent traces in a trace stream, optionally filtered by an SQL condition. Read-only. \
Times: `now`, `15m`/`24h`/`7d` ago, RFC 3339, or epoch microseconds. Default range: last hour. \
Limit 1-1000, default 100."
    )]
    async fn search_traces(
        &self,
        Parameters(args): Parameters<SearchTracesArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let range = range(args.start.as_deref(), args.end.as_deref())?;
        let limit = query::clamp_limit(args.limit).map_err(invalid)?;
        self.run(move |client| {
            client.search_traces(&args.stream, args.filter.as_deref(), range, limit)
        })
        .await
    }

    #[tool(
        description = "Get every span of one trace by its hexadecimal trace ID, oldest first. Read-only. \
Default range: last hour; pass an earlier `start` for older traces."
    )]
    async fn get_trace(
        &self,
        Parameters(args): Parameters<GetTraceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let range = range(args.start.as_deref(), args.end.as_deref())?;
        self.run(move |client| client.get_trace(&args.stream, &args.trace_id, range))
            .await
    }
}

impl QueryServer {
    /// Runs a blocking query off the async runtime and formats the outcome.
    async fn run<F>(&self, query: F) -> Result<CallToolResult, ErrorData>
    where
        F: FnOnce(&Client) -> Result<Value, Error> + Send + 'static,
    {
        let client = self.client.clone();
        let outcome = tokio::task::spawn_blocking(move || query(&client))
            .await
            .map_err(|err| ErrorData::internal_error(format!("query task failed: {err}"), None))?;
        match outcome {
            Ok(value) => {
                let text = serde_json::to_string_pretty(&value)
                    .map_err(|err| ErrorData::internal_error(err.to_string(), None))?;
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
            }
            Err(Error::InvalidQuery(err)) => Err(invalid(err)),
            Err(err) => Ok(CallToolResult::error(vec![ContentBlock::text(
                err.to_string(),
            )])),
        }
    }
}

// The macro generates async trait methods that do not await.
#[allow(clippy::unused_async_trait_impl)]
#[tool_handler]
impl ServerHandler for QueryServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("o2man-mcp", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

fn invalid(err: impl std::fmt::Display) -> ErrorData {
    ErrorData::invalid_params(err.to_string(), None)
}

fn stream_type(value: Option<&str>) -> Result<StreamType, ErrorData> {
    value.map_or(Ok(StreamType::default()), |v| v.parse().map_err(invalid))
}

fn range(start: Option<&str>, end: Option<&str>) -> Result<TimeRange, ErrorData> {
    TimeRange::resolve(start, end, query::now_us()).map_err(invalid)
}
