//! `o2man-mcp`: read-only MCP server for `OpenObserve`, over stdio.
//!
//! Reads the same `OPENOBSERVE_*` environment variables as the CLI.
//! Stdout carries only MCP protocol traffic; errors go to stderr.

use std::process::ExitCode;

use o2man_mcp::QueryServer;
use o2man_shared::openobserve::{Client, Config};
use rmcp::ServiceExt;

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
    let server = QueryServer::new(Client::new(config))
        .serve(rmcp::transport::stdio())
        .await?;
    server.waiting().await?;
    Ok(())
}
