//! Ingestion and RUM tokens for `OpenObserve`.
//!
//! These tokens belong to the logged-in user. They are secrets: their values
//! are redacted from `Debug` output. Resetting a token replaces it on the
//! server, so anything still using the old value stops working.

use std::fmt;

use serde::Deserialize;

use super::{Client, Error, Method};

/// The user's ingestion passcode, used to send data to `OpenObserve`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct IngestionToken {
    pub user: String,
    pub passcode: String,
}

impl fmt::Debug for IngestionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IngestionToken")
            .field("user", &self.user)
            .field("passcode", &"<redacted>")
            .finish()
    }
}

/// The user's RUM (real user monitoring) ingestion token.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct RumToken {
    pub user: String,
    /// `None` until a token has been created.
    #[serde(default)]
    pub rum_token: Option<String>,
}

impl fmt::Debug for RumToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RumToken")
            .field("user", &self.user)
            .field("rum_token", &self.rum_token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

impl Client {
    /// Returns the logged-in user's ingestion passcode.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails or the login is rejected.
    pub fn ingestion_token(&self) -> Result<IngestionToken, Error> {
        let text = self.request(Method::Get, "/passcode", None)?;
        let envelope: Envelope<IngestionToken> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }

    /// Replaces the logged-in user's ingestion passcode with a new one.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails.
    pub fn reset_ingestion_token(&self) -> Result<IngestionToken, Error> {
        let text = self.request(Method::Put, "/passcode", None)?;
        let envelope: Envelope<IngestionToken> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }

    /// Returns the logged-in user's RUM token.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails or the login is rejected.
    pub fn rum_token(&self) -> Result<RumToken, Error> {
        let text = self.request(Method::Get, "/rumtoken", None)?;
        let envelope: Envelope<RumToken> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }

    /// Creates the logged-in user's RUM token.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails.
    pub fn create_rum_token(&self) -> Result<RumToken, Error> {
        let text = self.request(Method::Post, "/rumtoken", None)?;
        let envelope: Envelope<RumToken> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }

    /// Replaces the logged-in user's RUM token.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails.
    pub fn reset_rum_token(&self) -> Result<RumToken, Error> {
        let text = self.request(Method::Put, "/rumtoken", None)?;
        let envelope: Envelope<RumToken> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Config;
    use super::super::test_support::serve_once;
    use super::*;

    fn client_for(base: &str) -> Client {
        Client::new(Config::new(base, "default", "root@example.com", "pw"))
    }

    #[test]
    fn ingestion_token_debug_hides_passcode() {
        let token = IngestionToken {
            user: "root@example.com".to_owned(),
            passcode: "super-secret".to_owned(),
        };
        let debug = format!("{token:?}");

        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("<redacted>"));
    }

    #[test]
    fn rum_token_debug_hides_value_but_shows_absence() {
        let set = RumToken {
            user: "u".to_owned(),
            rum_token: Some("rum-secret".to_owned()),
        };
        let unset = RumToken {
            user: "u".to_owned(),
            rum_token: None,
        };

        assert!(!format!("{set:?}").contains("rum-secret"));
        assert!(format!("{unset:?}").contains("None"));
    }

    #[test]
    fn ingestion_token_reads_data_envelope() {
        let (base, server) = serve_once(
            "200 OK",
            r#"{"data":{"passcode":"abc123","user":"root@example.com"}}"#,
        );

        let token = client_for(&base).ingestion_token().unwrap();
        let request = server.join().unwrap();

        assert_eq!(token.passcode, "abc123");
        assert!(request.starts_with("GET /api/default/passcode "));
    }

    #[test]
    fn reset_ingestion_token_uses_put() {
        let (base, server) = serve_once(
            "200 OK",
            r#"{"data":{"passcode":"new","user":"root@example.com"}}"#,
        );

        let token = client_for(&base).reset_ingestion_token().unwrap();
        let request = server.join().unwrap();

        assert_eq!(token.passcode, "new");
        assert!(request.starts_with("PUT /api/default/passcode "));
    }

    #[test]
    fn rum_token_without_value_parses_as_none() {
        let (base, server) = serve_once("200 OK", r#"{"data":{"user":"root@example.com"}}"#);

        let token = client_for(&base).rum_token().unwrap();
        server.join().unwrap();

        assert_eq!(token.rum_token, None);
    }
}
