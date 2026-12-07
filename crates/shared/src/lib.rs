//! Shared domain logic for `o2man`.
//!
//! This crate must not depend on any UI crate. The CLI and GUI both build on
//! top of it, so keep business rules, persistence, and validation here.

pub mod openobserve;

/// Errors returned by the shared domain logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The supplied name was empty or only whitespace.
    EmptyName,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => write!(f, "name must not be empty"),
        }
    }
}

impl std::error::Error for Error {}

/// Builds a greeting for `name`.
///
/// # Errors
///
/// Returns [`Error::EmptyName`] if `name` is empty after trimming whitespace.
pub fn greeting(name: &str) -> Result<String, Error> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::EmptyName);
    }
    Ok(format!("Hello, {name}!"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets_by_name() {
        assert_eq!(greeting("Ada").unwrap(), "Hello, Ada!");
    }

    #[test]
    fn trims_whitespace() {
        assert_eq!(greeting("  Ada  ").unwrap(), "Hello, Ada!");
    }

    #[test]
    fn rejects_empty_name() {
        assert_eq!(greeting("   "), Err(Error::EmptyName));
    }
}
