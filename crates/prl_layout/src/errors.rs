//! Error types of this crate.

use std::fmt::{self, Display, Formatter};

/// The result type used throughout this crate.
pub type Result<T> = std::result::Result<T, LayoutError>;

/// Errors produced while laying out a parse tree or writing its output.
#[derive(Debug)]
pub enum LayoutError {
    /// The tree itself is not valid for layout (empty, unreachable nodes, …)
    /// or the requested operation lacks required configuration.
    Description(String),
    /// A filesystem error while writing the rendered output.
    Io(std::io::Error),
}

impl Display for LayoutError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Description(message) => write!(f, "{message}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
        }
    }
}

impl std::error::Error for LayoutError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Description(_) => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl From<std::io::Error> for LayoutError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
