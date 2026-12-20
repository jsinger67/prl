//! The entry point of the crate: a small builder around the layout.

use std::path::{Path, PathBuf};

use prl_runtime::tree::Tree;

use crate::{Drawer, Embedding, LayoutError, Result, SvgDrawer};

/// Lays a parse tree out in the plane and writes it to a file.
///
/// [`embed`](Self::embed) fills the [`embedding`](Self::embedding);
/// [`write`](Self::write) then renders it with the crate's default
/// [`SvgDrawer`] to the path set via [`with_file_path`](Self::with_file_path).
/// Custom renderers can consume the embedding directly, e.g. to draw into a
/// bitmap instead of an SVG file:
///
/// ```
/// use prl_layout::{Layouter, SvgDrawer};
/// use prl_runtime::tree::{NodeKind, Tree};
///
/// let mut tree = Tree::new(); // the root node lives at index 0
/// tree.set_non_terminal_names(vec!["Expr".into()]);
/// tree.set_terminal_names(vec!["Num".into(), "PLUS".into()]);
/// let lhs = tree.push_node(NodeKind::Terminal, 0, 0, 1);
/// let op = tree.push_node(NodeKind::Terminal, 1, 2, 2);
/// let rhs = tree.push_node(NodeKind::Terminal, 0, 3, 3);
/// for child in [lhs, op, rhs] {
///     tree.append_child(0, child);
/// }
///
/// let layout = Layouter::new(&tree).embed().unwrap();
/// assert_eq!(layout.embedding().len(), 4); // root + three terminals
/// ```
#[derive(Debug)]
pub struct Layouter<'a> {
    tree: &'a Tree,
    file_path: Option<PathBuf>,
    embedding: Embedding,
}

impl<'a> Layouter<'a> {
    /// Creates a new Layouter with the required tree.
    pub fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            file_path: None,
            embedding: Vec::default(),
        }
    }

    /// Sets the path of the output file on the layouter.
    pub fn with_file_path<P>(self, path: P) -> Self
    where
        P: AsRef<Path>,
    {
        Self {
            tree: self.tree,
            file_path: Some(path.as_ref().to_path_buf()),
            embedding: self.embedding,
        }
    }

    /// Creates the embedding of the nodes of the given tree into the plane.
    pub fn embed(self) -> Result<Self> {
        let embedding = crate::internal::embedder::embed(self.tree)?;
        Ok(Self {
            tree: self.tree,
            file_path: self.file_path,
            embedding,
        })
    }

    /// Writes the embedding to the file set with [`with_file_path`](Self::with_file_path),
    /// using the crate's default [`SvgDrawer`].
    pub fn write(&self) -> Result<()> {
        let Some(file_path) = &self.file_path else {
            return Err(LayoutError::Description(
                "No output file name given - use Layouter::with_file_path.".into(),
            ));
        };
        SvgDrawer::new().draw(file_path.as_path(), &self.embedding)
    }

    /// Provides access to the embedding data for other uses than drawing,
    /// e.g. custom drawers or tests.
    pub fn embedding(&self) -> &Embedding {
        &self.embedding
    }
}
