//! Source location information for tokens.
//!
//! A [`Location`] is cheap to copy and stores byte offsets plus line/column
//! numbers so that error reporting does not need the original source text.

use std::fmt::{self, Display, Formatter};
use std::sync::Arc;

/// The name of the scanned file. Wrapped in an `Arc` so that many tokens can
/// share the same file name without cloning the string.
pub type FileName = Arc<str>;

/// A location in the scanned input.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Location {
    /// Name of the scanned file.
    pub file_name: FileName,
    /// Start byte offset (inclusive).
    pub start: u32,
    /// End byte offset (exclusive).
    pub end: u32,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based start column.
    pub start_column: u32,
    /// 1-based end line.
    pub end_line: u32,
    /// 1-based end column.
    pub end_column: u32,
}

impl Location {
    /// Creates a new location.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        file_name: FileName,
        start: u32,
        end: u32,
        start_line: u32,
        start_column: u32,
        end_line: u32,
        end_column: u32,
    ) -> Self {
        Self {
            file_name,
            start,
            end,
            start_line,
            start_column,
            end_line,
            end_column,
        }
    }

    /// Returns the byte length of the located text.
    pub fn len(&self) -> u32 {
        self.end - self.start
    }

    /// Returns true if the location covers no text.
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Merges this location with a following one, spanning both.
    pub fn merge(&self, other: &Location) -> Location {
        Location {
            file_name: Arc::clone(&self.file_name),
            start: self.start.min(other.start),
            end: self.end.max(other.end),
            start_line: self.start_line,
            start_column: self.start_column,
            end_line: other.end_line,
            end_column: other.end_column,
        }
    }
}

impl Display for Location {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}",
            self.file_name,
            match self.start_line {
                0 => 0,
                n => n + 1,
            },
            self.start_column
        )
    }
}
