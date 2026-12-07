# o2man MCP query server — design

Date: 2026-12-07. Status: approved (query-only).

## Intent

Let agents query OpenObserve data directly (logs, metrics, traces) through an
MCP server, instead of only the admin commands the CLI offers.

## Goals / non-goals

- Goal: read-only query tools over stdio MCP, usable from Claude Code and other MCP clients.
- Non-goal (for now): admin actions (users, roles, tokens). The user may revisit this.
- Anti-goal: any tool that changes server state. The server logs in as root, so
  query-only is the safety boundary.

## Approaches considered

- **Query-only MCP server (picked).** Safe with root credentials; destructive
  changes stay behind the CLI's `--yes` confirmations.
- Query plus admin tools. Rejected for now: lets agents reset tokens or remove
  users without a human confirmation.
- `o2man mcp` subcommand instead of a new crate. Rejected: the user asked for a
  crate, and keeping the async MCP runtime out of the CLI keeps the CLI small.

## Design

- New crate `crates/mcp` (`o2man-mcp` package and binary), stdio transport via `rmcp`.
- Query logic lives in `o2man-shared` (new `openobserve/query.rs`), so the CLI and
  GUI can reuse it. The shared client stays blocking; the MCP layer calls it
  through `tokio::task::spawn_blocking`.
- Configuration: the same `OPENOBSERVE_*` environment variables as the CLI.
- Tools (all read-only):
  - `list_streams(stream_type?)` — `GET /streams?type=`
  - `get_stream_schema(stream, stream_type?)` — `GET /streams/{stream}/schema?type=`
  - `search(sql, stream_type?, start?, end?, limit?)` — `POST /_search?type=`
  - `promql_query(query, time?)` — `GET /prometheus/api/v1/query`
  - `promql_range(query, start?, end?, step?)` — `GET /prometheus/api/v1/query_range`
  - `search_traces(stream, filter?, start?, end?, limit?)` — `GET /{stream}/traces/latest`
  - `get_trace(stream, trace_id, start?, end?)` — SQL search on the trace stream
- Time values: relative (`15m`, `24h`, `7d`, meaning "that long ago"), `now`, RFC 3339,
  or integer epoch microseconds. Default range: the last hour.
- Row limit: default 100, hard cap 1000.
- Tool results are the server's JSON response, pretty-printed as text.
  API errors become MCP tool errors carrying the status and message.
- `SKILL.md` gains a section on registering `o2man-mcp` with an MCP client.

## Left to the builder

Exact response shapes beyond what the tools pass through, the error-message
wording, and test layout (follow the existing `serve_once` test pattern).
