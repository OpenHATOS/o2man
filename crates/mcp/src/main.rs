//! `o2man-mcp`: read-only MCP server for `OpenObserve`, over stdio.
//!
//! Reads the same `OPENOBSERVE_*` environment variables as the CLI.
//! Stdout carries only MCP protocol traffic; errors go to stderr.

use std::process::ExitCode;
use std::time::Duration;

use o2man_mcp::QueryServer;
use o2man_shared::openobserve::{Client, Config};
use rmcp::ServiceExt;

/// Searches over days of data can take well over the CLI's 10 seconds.
const QUERY_TIMEOUT: Duration = Duration::from_secs(120);

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let server = QueryServer::new(Client::with_timeout(config, QUERY_TIMEOUT))
        .serve(rmcp::transport::stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}
