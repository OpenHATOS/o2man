//! Connection settings and HTTP client for `OpenObserve`.
//!
//! Settings are read from environment variables so no secret is stored in
//! source or on disk:
//!
//! | Variable                   | Required | Meaning                                  |
//! |----------------------------|----------|------------------------------------------|
//! | `OPENOBSERVE_URL`          | yes      | Base URL, e.g. `http://localhost:5080`   |
//! | `OPENOBSERVE_ROOT_EMAIL`   | yes      | Login email                              |
//! | `OPENOBSERVE_ROOT_PASSWORD`| yes      | Login password                           |
//! | `OPENOBSERVE_ORG`          | no       | Organization, defaults to `default`      |
//!
//! Run the binaries with the secrets file injected into their environment:
//!
//! ```sh
//! sops exec-env "$HOME/secrets/secrets.env" 'cargo run -p o2man-cli -- ping'
//! ```

pub mod query;
pub mod tokens;
pub mod users;

use std::fmt::{self, Write as _};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;

/// Organization used when `OPENOBSERVE_ORG` is not set.
pub const DEFAULT_ORG: &str = "default";

const URL_VAR: &str = "OPENOBSERVE_URL";
const EMAIL_VAR: &str = "OPENOBSERVE_ROOT_EMAIL";
const PASSWORD_VAR: &str = "OPENOBSERVE_ROOT_PASSWORD";
const ORG_VAR: &str = "OPENOBSERVE_ORG";

/// Errors from loading configuration or talking to `OpenObserve`.
#[derive(Debug)]
pub enum Error {
    /// A required environment variable is unset or empty.
    MissingVar(&'static str),
    /// The request never completed: DNS, TLS, timeout, or connection failure.
    Request(ureq::Error),
    /// The server answered with a non-success status.
    Api {
        /// HTTP status code.
        status: u16,
        /// Message from the server, or its raw body when it has no JSON message.
        message: String,
    },
    /// The server answered, but the body was not the JSON we expected.
    Json(serde_json::Error),
    /// A query argument was rejected before any request was sent.
    InvalidQuery(query::QueryError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVar(name) => write!(f, "missing environment variable {name}"),
            Self::Request(err) => write!(f, "OpenObserve request failed: {err}"),
            Self::Api { status, message } => {
                write!(f, "OpenObserve returned HTTP {status}: {message}")
            }
            Self::Json(err) => write!(f, "unexpected OpenObserve response: {err}"),
            Self::InvalidQuery(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MissingVar(_) | Self::Api { .. } => None,
            Self::Request(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::InvalidQuery(err) => Some(err),
        }
    }
}

impl From<ureq::Error> for Error {
    fn from(err: ureq::Error) -> Self {
        Self::Request(err)
    }
}

impl From<query::QueryError> for Error {
    fn from(err: query::QueryError) -> Self {
        Self::InvalidQuery(err)
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

/// Connection settings for one `OpenObserve` server.
///
/// The password is redacted from `Debug` output so it cannot leak into logs.
#[derive(Clone)]
pub struct Config {
    url: String,
    org: String,
    email: String,
    password: String,
}

impl Config {
    /// Creates a config directly. A trailing `/` on `url` is removed.
    pub fn new(
        url: impl Into<String>,
        org: impl Into<String>,
        email: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            url: url.into().trim_end_matches('/').to_owned(),
            org: org.into(),
            email: email.into(),
            password: password.into(),
        }
    }

    /// Reads the config from the process environment.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingVar`] if a required variable is unset or empty.
    pub fn from_env() -> Result<Self, Error> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the config using `lookup` to resolve variable names.
    ///
    /// Separated from [`Config::from_env`] so tests need not touch the real
    /// environment.
    ///
    /// # Errors
    ///
    /// Returns [`Error::MissingVar`] if a required variable is missing or empty.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let required = |name: &'static str| {
            lookup(name)
                .filter(|value| !value.trim().is_empty())
                .ok_or(Error::MissingVar(name))
        };

        let url = required(URL_VAR)?;
        let email = required(EMAIL_VAR)?;
        let password = required(PASSWORD_VAR)?;
        let org = lookup(ORG_VAR)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ORG.to_owned());

        Ok(Self::new(url, org, email, password))
    }

    /// Base URL without a trailing slash.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Organization name.
    #[must_use]
    pub fn org(&self) -> &str {
        &self.org
    }

    /// Login email. Safe to display.
    #[must_use]
    pub fn email(&self) -> &str {
        &self.email
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("url", &self.url)
            .field("org", &self.org)
            .field("email", &self.email)
            .field("password", &"<redacted>")
            .finish()
    }
}

/// HTTP method used by the internal request helper.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Method {
    Get,
    Post,
    Put,
    Delete,
}

/// Blocking HTTP client for `OpenObserve`.
///
/// Calls block the current thread. In a GUI, run them off the UI thread.
#[derive(Debug, Clone)]
pub struct Client {
    config: Config,
    agent: ureq::Agent,
}

impl Client {
    /// Creates a client with a 10-second overall request timeout.
    ///
    /// Non-success HTTP statuses are not treated as transport errors, so the
    /// server's message can be reported in [`Error::Api`].
    #[must_use]
    pub fn new(config: Config) -> Self {
        Self::with_timeout(config, Duration::from_secs(10))
    }

    /// Creates a client with a custom overall request timeout, for slow
    /// calls such as searches over long time ranges.
    #[must_use]
    pub fn with_timeout(config: Config, timeout: Duration) -> Self {
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(timeout))
                .http_status_as_error(false)
                .build(),
        );
        Self { config, agent }
    }

    /// Returns the config this client was built with.
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Lists the stream names in the configured organization.
    ///
    /// This call needs a valid login, so it confirms both reachability and
    /// credentials.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] for network failures, a rejected login, or any
    /// other non-success status.
    pub fn list_streams(&self) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct StreamsResponse {
            list: Vec<Stream>,
        }

        #[derive(Deserialize)]
        struct Stream {
            name: String,
        }

        let text = self.request(Method::Get, "/streams", None)?;
        let body: StreamsResponse = serde_json::from_str(&text)?;
        Ok(body.list.into_iter().map(|stream| stream.name).collect())
    }

    /// Sends one request to `/api/{org}{path}` and returns the response body.
    ///
    /// Any status outside 2xx becomes [`Error::Api`].
    pub(crate) fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<String, Error> {
        let url = format!("{}/api/{}{path}", self.config.url, self.config.org);
        let auth = self.basic_auth();
        let payload = match body {
            Some(value) => serde_json::to_string(value)?,
            None => String::new(),
        };

        let mut response = match method {
            Method::Get => self.agent.get(&url).header("Authorization", auth).call()?,
            Method::Delete => self
                .agent
                .delete(&url)
                .header("Authorization", auth)
                .call()?,
            Method::Post => self
                .agent
                .post(&url)
                .header("Authorization", auth)
                .header("Content-Type", "application/json")
                .send(payload)?,
            Method::Put => self
                .agent
                .put(&url)
                .header("Authorization", auth)
                .header("Content-Type", "application/json")
                .send(payload)?,
        };

        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string()?;
        if (200..300).contains(&status) {
            Ok(text)
        } else {
            Err(Error::Api {
                status,
                message: api_message(&text),
            })
        }
    }

    fn basic_auth(&self) -> String {
        let credentials = format!("{}:{}", self.config.email, self.config.password);
        format!("Basic {}", STANDARD.encode(credentials))
    }
}

/// Extracts `message` from a JSON error body, falling back to the raw text.
fn api_message(body: &str) -> String {
    #[derive(Deserialize)]
    struct ErrorBody {
        message: String,
    }

    if let Ok(parsed) = serde_json::from_str::<ErrorBody>(body) {
        return parsed.message;
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        "no details returned".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Percent-encodes a value for use as one URL path segment, such as an email.
pub(crate) fn encode_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            // Writing to a String cannot fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    /// Serves one canned HTTP response and returns the captured request text.
    pub(crate) fn serve_once(
        status_line: &'static str,
        body: &'static str,
    ) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_request(&mut stream);

            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            request
        });

        (format!("http://{addr}"), handle)
    }

    /// Reads headers and then the body, which clients often send in a separate
    /// write. Reads exactly `Content-Length` body bytes.
    fn read_request(stream: &mut impl Read) -> String {
        let mut data = Vec::new();
        let mut chunk = [0u8; 1024];
        let header_end = loop {
            if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            let n = stream.read(&mut chunk).unwrap();
            assert!(n > 0, "client closed before sending headers");
            data.extend_from_slice(&chunk[..n]);
        };

        let headers = String::from_utf8_lossy(&data[..header_end]).into_owned();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);

        while data.len() < header_end + content_length {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n]);
        }
        String::from_utf8_lossy(&data).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::serve_once;
    use super::*;

    fn lookup_from(
        pairs: &'static [(&'static str, &'static str)],
    ) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    fn client_for(base: &str) -> Client {
        Client::new(Config::new(base, "default", "root@example.com", "pw"))
    }

    #[test]
    fn with_timeout_gives_up_on_a_silent_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // Accept the connection but never answer.
        let _hold = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_secs(5));
            drop(stream);
        });
        let client = Client::with_timeout(
            Config::new(&base, "default", "root@example.com", "pw"),
            Duration::from_millis(200),
        );
        let started = std::time::Instant::now();
        let err = client.list_streams().unwrap_err();
        assert!(matches!(err, Error::Request(_)), "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    fn assert_basic_auth(request: &str) {
        // Header names are case-insensitive; the base64 value is case-sensitive.
        let expected_value = format!("Basic {}", STANDARD.encode("root@example.com:pw"));
        let has_auth = request.lines().any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.trim().eq_ignore_ascii_case("authorization") && value.trim() == expected_value
            })
        });
        assert!(has_auth, "missing Basic auth header in request:\n{request}");
    }

    #[test]
    fn from_lookup_reads_all_variables() {
        let config = Config::from_lookup(lookup_from(&[
            ("OPENOBSERVE_URL", "http://localhost:5080/"),
            ("OPENOBSERVE_ROOT_EMAIL", "root@example.com"),
            ("OPENOBSERVE_ROOT_PASSWORD", "pw"),
            ("OPENOBSERVE_ORG", "ops"),
        ]))
        .unwrap();

        assert_eq!(config.url(), "http://localhost:5080");
        assert_eq!(config.org(), "ops");
        assert_eq!(config.email(), "root@example.com");
    }

    #[test]
    fn org_defaults_when_unset() {
        let config = Config::from_lookup(lookup_from(&[
            ("OPENOBSERVE_URL", "http://localhost:5080"),
            ("OPENOBSERVE_ROOT_EMAIL", "root@example.com"),
            ("OPENOBSERVE_ROOT_PASSWORD", "pw"),
        ]))
        .unwrap();

        assert_eq!(config.org(), DEFAULT_ORG);
    }

    #[test]
    fn missing_password_is_reported_by_name() {
        let err = Config::from_lookup(lookup_from(&[
            ("OPENOBSERVE_URL", "http://localhost:5080"),
            ("OPENOBSERVE_ROOT_EMAIL", "root@example.com"),
        ]))
        .unwrap_err();

        assert_eq!(
            err.to_string(),
            "missing environment variable OPENOBSERVE_ROOT_PASSWORD"
        );
    }

    #[test]
    fn empty_value_counts_as_missing() {
        let err = Config::from_lookup(lookup_from(&[
            ("OPENOBSERVE_URL", "   "),
            ("OPENOBSERVE_ROOT_EMAIL", "root@example.com"),
            ("OPENOBSERVE_ROOT_PASSWORD", "pw"),
        ]))
        .unwrap_err();

        assert!(matches!(err, Error::MissingVar("OPENOBSERVE_URL")));
    }

    #[test]
    fn debug_output_hides_password() {
        let config = Config::new(
            "http://localhost:5080",
            "default",
            "root@example.com",
            "hunter2",
        );
        let debug = format!("{config:?}");

        assert!(!debug.contains("hunter2"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn list_streams_sends_basic_auth_and_parses_names() {
        let (base, server) =
            serve_once("200 OK", r#"{"list":[{"name":"logs"},{"name":"traces"}]}"#);

        let streams = client_for(&base).list_streams().unwrap();
        let request = server.join().unwrap();

        assert_eq!(streams, vec!["logs", "traces"]);
        assert!(request.starts_with("GET /api/default/streams "));
        assert_basic_auth(&request);
    }

    #[test]
    fn error_status_reports_server_message() {
        let (base, server) =
            serve_once("403 Forbidden", r#"{"code":403,"message":"Not Supported"}"#);

        let err = client_for(&base).list_streams().unwrap_err();
        server.join().unwrap();

        assert_eq!(
            err.to_string(),
            "OpenObserve returned HTTP 403: Not Supported"
        );
    }

    #[test]
    fn encode_segment_escapes_reserved_characters() {
        assert_eq!(encode_segment("a+b@x.io"), "a%2Bb%40x.io");
        assert_eq!(encode_segment("plain-name.1_2~"), "plain-name.1_2~");
    }
}
