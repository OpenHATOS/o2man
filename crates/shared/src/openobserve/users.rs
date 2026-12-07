//! User accounts and roles for `OpenObserve`.
//!
//! This server supports only the built-in roles below. Custom roles and
//! per-resource permission editing return `403 Not Supported`, so they are
//! not exposed here. Assigning a role is the permission control available.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::{Client, Error, Method, encode_segment};

/// A built-in `OpenObserve` role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Root,
    Admin,
    Editor,
    Viewer,
    User,
    ServiceAccount,
    SreAgent,
}

impl Role {
    /// Every built-in role, in the order the server documents them.
    pub const ALL: [Role; 7] = [
        Role::Root,
        Role::Admin,
        Role::Editor,
        Role::Viewer,
        Role::User,
        Role::ServiceAccount,
        Role::SreAgent,
    ];

    /// The name the API uses for this role.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Admin => "admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
            Self::User => "user",
            Self::ServiceAccount => "service_account",
            Self::SreAgent => "sre_agent",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Returned when a string is not a built-in role name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownRole(pub String);

impl fmt::Display for UnknownRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known: Vec<&str> = Role::ALL.iter().map(|role| role.as_str()).collect();
        write!(
            f,
            "unknown role `{}`; expected one of {}",
            self.0,
            known.join(", ")
        )
    }
}

impl std::error::Error for UnknownRole {}

impl FromStr for Role {
    type Err = UnknownRole;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Role::ALL
            .into_iter()
            .find(|role| role.as_str() == s)
            .ok_or_else(|| UnknownRole(s.to_owned()))
    }
}

/// A user account in the configured organization.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct User {
    pub email: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    /// Role name as the server reports it. Kept as a string so unknown or
    /// newer roles still display.
    pub role: String,
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub created_at: i64,
}

/// Fields needed to create a user.
#[derive(Debug, Clone, Serialize)]
pub struct NewUser<'a> {
    pub email: &'a str,
    pub password: &'a str,
    pub role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_name: Option<&'a str>,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

impl Client {
    /// Lists users in the configured organization.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails or the login is rejected.
    pub fn list_users(&self) -> Result<Vec<User>, Error> {
        let text = self.request(Method::Get, "/users", None)?;
        let envelope: Envelope<Vec<User>> = serde_json::from_str(&text)?;
        Ok(envelope.data)
    }

    /// Creates a user with a role.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails, or the server rejects the
    /// user (for example, the email already exists).
    pub fn create_user(&self, user: &NewUser<'_>) -> Result<(), Error> {
        let body = serde_json::to_value(user)?;
        self.request(Method::Post, "/users", Some(&body))?;
        Ok(())
    }

    /// Changes an existing user's role.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails or the user does not exist.
    pub fn set_user_role(&self, email: &str, role: Role) -> Result<(), Error> {
        let path = format!("/users/{}", encode_segment(email));
        let body = serde_json::json!({ "role": role.as_str() });
        self.request(Method::Put, &path, Some(&body))?;
        Ok(())
    }

    /// Removes a user from the configured organization.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if the request fails or the user does not exist.
    pub fn remove_user(&self, email: &str) -> Result<(), Error> {
        let path = format!("/users/{}", encode_segment(email));
        self.request(Method::Delete, &path, None)?;
        Ok(())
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
    fn role_names_round_trip() {
        for role in Role::ALL {
            assert_eq!(role.as_str().parse::<Role>(), Ok(role));
        }
    }

    #[test]
    fn unknown_role_lists_valid_names() {
        let err = "superuser".parse::<Role>().unwrap_err();
        assert!(err.to_string().contains("superuser"));
        assert!(err.to_string().contains("service_account"));
    }

    #[test]
    fn user_parses_server_fields_and_tolerates_nulls() {
        let user: User = serde_json::from_str(
            r#"{"email":"a@b.io","first_name":null,"role":"admin","is_external":false,"created_at":1}"#,
        )
        .unwrap();

        assert_eq!(user.email, "a@b.io");
        assert_eq!(user.first_name, None);
        assert_eq!(user.role, "admin");
    }

    #[test]
    fn list_users_reads_data_envelope() {
        let (base, server) = serve_once(
            "200 OK",
            r#"{"data":[{"email":"root@example.com","role":"root","created_at":0}]}"#,
        );

        let users = client_for(&base).list_users().unwrap();
        let request = server.join().unwrap();

        assert_eq!(users.len(), 1);
        assert_eq!(users[0].role, "root");
        assert!(request.starts_with("GET /api/default/users "));
    }

    #[test]
    fn create_user_posts_role_and_omits_missing_names() {
        let (base, server) = serve_once("200 OK", r#"{"code":200}"#);

        client_for(&base)
            .create_user(&NewUser {
                email: "new@example.com",
                password: "secret",
                role: Role::Viewer,
                first_name: None,
                last_name: None,
            })
            .unwrap();
        let request = server.join().unwrap();

        assert!(request.starts_with("POST /api/default/users "));
        assert!(request.contains(r#""role":"viewer""#));
        assert!(!request.contains("first_name"));
    }

    #[test]
    fn set_user_role_encodes_email_in_path() {
        let (base, server) = serve_once("200 OK", r#"{"code":200}"#);

        client_for(&base)
            .set_user_role("a+b@example.com", Role::Editor)
            .unwrap();
        let request = server.join().unwrap();

        assert!(request.starts_with("PUT /api/default/users/a%2Bb%40example.com "));
        assert!(request.contains(r#""role":"editor""#));
    }

    #[test]
    fn remove_user_sends_delete() {
        let (base, server) = serve_once("200 OK", r#"{"code":200}"#);

        client_for(&base).remove_user("gone@example.com").unwrap();
        let request = server.join().unwrap();

        assert!(request.starts_with("DELETE /api/default/users/gone%40example.com "));
    }
}
