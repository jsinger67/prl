//! The drawer abstraction: turns an [`Embedding`] into a concrete output.

use std::path::Path;

use crate::{EmbeddedNode, Result};

/// Renders an embedded tree into some output format.
///
/// [`SvgDrawer`](crate::SvgDrawer) is the built-in implementation writing
/// SVG files; implement this trait to plug in your own presentation, e.g.
/// for bitmap export, and pass it to the layout via
/// [`Layouter::with_drawer`](crate::Layouter::with_drawer).
pub trait Drawer {
    /// Writes `embedding` to the file named `file_name`.
    fn draw(&self, file_name: &Path, embedding: &[EmbeddedNode]) -> Result<()>;
}
