//! Drives `QueryServer` through a real MCP client over an in-memory pipe.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use o2man_mcp::QueryServer;
use o2man_shared::openobserve::{Client, Config};
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{Value, json};

/// Answers one HTTP request with a canned response.
fn serve_once(status_line: &'static str, body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 8192];
        // One read is enough for these small requests; the reply closes the connection.
        let _ = stream.read(&mut buf).unwrap();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    format!("http://{addr}")
}

async fn connect(base: &str) -> RunningService<RoleClient, ()> {
    let client = Client::new(Config::new(base, "default", "root@example.com", "pw"));
    let (server_io, client_io) = tokio::io::duplex(65_536);
    tokio::spawn(async move {
        let running = QueryServer::new(client).serve(server_io).await.unwrap();
        let _ = running.waiting().await;
    });
    ().serve(client_io).await.unwrap()
}

fn args(value: &Value) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn first_text(result: &rmcp::model::CallToolResult) -> String {
    result
        .content
        .first()
        .and_then(|content| content.as_text())
        .map(|text| text.text.clone())
        .expect("text content")
}

#[tokio::test]
async fn lists_exactly_the_read_only_tools() {
    let client = connect("http://127.0.0.1:9").await;
    let mut names: Vec<String> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "get_stream_schema",
            "get_trace",
            "list_streams",
            "promql_query",
            "promql_range",
            "search",
            "search_traces"
        ]
    );
}

#[tokio::test]
async fn search_returns_pretty_json() {
    let base = serve_once("200 OK", r#"{"hits":[{"a":1}]}"#);
    let client = connect(&base).await;
    let result = client
        .call_tool(
            CallToolRequestParams::new("search").with_arguments(args(&json!({"sql": "SELECT 1"}))),
        )
        .await
        .unwrap();
    assert_ne!(result.is_error, Some(true));
    let text = first_text(&result);
    assert!(text.contains('\n'), "expected pretty-printed JSON: {text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"hits":[{"a":1}]})
    );
}

#[tokio::test]
async fn api_error_is_tool_error() {
    let base = serve_once("400 Bad Request", r#"{"message":"bad sql"}"#);
    let client = connect(&base).await;
    let result = client
        .call_tool(
            CallToolRequestParams::new("search")
                .with_arguments(args(&json!({"sql": "SELECT nope"}))),
        )
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    let text = first_text(&result);
    assert!(
        text.contains("HTTP 400") && text.contains("bad sql"),
        "{text}"
    );
}

#[tokio::test]
async fn bad_time_is_invalid_params() {
    let client = connect("http://127.0.0.1:9").await;
    let outcome = client
        .call_tool(
            CallToolRequestParams::new("search")
                .with_arguments(args(&json!({"sql": "SELECT 1", "start": "yesterday"}))),
        )
        .await;
    let err = outcome.expect_err("a bad time should be a protocol error");
    assert!(err.to_string().contains("RFC 3339"), "{err}");
}

#[tokio::test]
async fn unknown_stream_type_is_invalid_params() {
    let client = connect("http://127.0.0.1:9").await;
    let outcome = client
        .call_tool(
            CallToolRequestParams::new("list_streams")
                .with_arguments(args(&json!({"stream_type": "bogus"}))),
        )
        .await;
    assert!(outcome.is_err());
}

#[tokio::test]
async fn writing_sql_is_invalid_params() {
    let client = connect("http://127.0.0.1:9").await;
    let outcome = client
        .call_tool(
            CallToolRequestParams::new("search")
                .with_arguments(args(&json!({"sql": "DROP TABLE logs"}))),
        )
        .await;
    let err = outcome.expect_err("a write should be refused before sending");
    assert!(err.to_string().contains("SELECT"), "{err}");
}

#[tokio::test]
async fn promql_tools_say_a_metric_name_is_required() {
    let client = connect("http://127.0.0.1:9").await;
    for tool in client.list_all_tools().await.unwrap() {
        if tool.name.starts_with("promql_") {
            let description = tool.description.as_deref().unwrap_or_default();
            assert!(
                description.contains("metric name"),
                "{}: {description}",
                tool.name
            );
        }
    }
}
