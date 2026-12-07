# o2man

Tools for managing and querying an [OpenObserve](https://openobserve.ai) server:

- `o2man`: CLI for connection checks, users, roles, and ingestion/RUM tokens
- `o2man-gui`: desktop front end for the same tasks
- `o2man-mcp`: read-only MCP server that lets agents query logs, metrics and traces

## Claude Code plugin

This repo is also a Claude Code plugin marketplace. The plugin adds the `o2man` skill and registers `o2man-mcp` as an MCP server.

1. Install the binaries:

   ```sh
   cargo install --git https://github.com/OpenHATOS/o2man o2man-cli o2man-mcp
   ```

2. Add the marketplace and install the plugin:

   ```sh
   claude plugin marketplace add OpenHATOS/o2man
   claude plugin install o2man@openhatos
   ```

3. Give the MCP server credentials, in any one of these ways:
   - Fill in the plugin options when you enable it, or later with `claude plugin configure o2man@openhatos`. The password goes to Claude Code's secure credential store.
   - Export `OPENOBSERVE_URL`, `OPENOBSERVE_ROOT_EMAIL`, `OPENOBSERVE_ROOT_PASSWORD` (and optionally `OPENOBSERVE_ORG`) before starting Claude Code.
   - Keep those variables in a sops-encrypted env file at `~/secrets/secrets.env`, or point the `sops_file` option at another file.

Restart Claude Code after changing options. The MCP server's tools only read: listing streams, schemas, SQL search (`SELECT`/`WITH` only), PromQL, and traces.

## Building

```sh
cargo build --release
cargo test --workspace
```
