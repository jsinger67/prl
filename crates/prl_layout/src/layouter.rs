//! The entry point of the crate: a small builder around the layout.

use std::path::{Path, PathBuf};

use prl_runtime::tree::Tree;

use crate::{Drawer, Embedding, LayoutError, Result, SvgDrawer};

/// Default maximum label length (in characters) for leaves labeled with
/// scanned source text. Longer text is truncated with an ellipsis (`...`);
/// override it with [`Layouter::with_max_label_len`].
const DEFAULT_MAX_LABEL_LEN: usize = 60;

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
    source: Option<&'a str>,
    max_label_len: usize,
    file_path: Option<PathBuf>,
    embedding: Embedding,
}

impl<'a> Layouter<'a> {
    /// Creates a new Layouter with the required tree. Leaves are labeled with
    /// their grammar symbol names until [`with_source`](Self::with_source)
    /// hands over the scanned input text.
    pub fn new(tree: &'a Tree) -> Self {
        Self {
            tree,
            source: None,
            max_label_len: DEFAULT_MAX_LABEL_LEN,
            file_path: None,
            embedding: Vec::default(),
        }
    }

    /// Sets the path of the output file on the layouter.
    pub fn with_file_path<P>(mut self, path: P) -> Self
    where
        P: AsRef<Path>,
    {
        self.file_path = Some(path.as_ref().to_path_buf());
        self
    }

    /// Hands over the text the tokens were scanned from. Terminal and skipped
    /// leaves are then labeled with their actual input text (`12`,
    /// `// my comment`) instead of their grammar symbol names; non-terminals
    /// keep their names as they do without a source. Trees whose nodes carry
    /// no recorded spans (built by hand, say) fall back to the symbol names,
    /// so this is always safe to pass together with a generated parse tree.
    pub fn with_source(mut self, source: &'a str) -> Self {
        self.source = Some(source);
        self
    }

    /// Caps the labels of leaves labeled with scanned text at `max`
    /// characters; longer text is truncated with an ellipsis (`...`), so a
    /// multi-line comment does not explode into a tall label. The ellipsis
    /// counts towards the limit; limits below its width render as just the
    /// ellipsis. Defaults to [`DEFAULT_MAX_LABEL_LEN`] (60). Symbol-name
    /// labels are never cut.
    pub fn with_max_label_len(mut self, max: usize) -> Self {
        self.max_label_len = max;
        self
    }

    /// Creates the embedding of the nodes of the given tree into the plane.
    pub fn embed(mut self) -> Result<Self> {
        self.embedding =
            crate::internal::embedder::embed(self.tree, self.source, self.max_label_len)?;
        Ok(self)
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
