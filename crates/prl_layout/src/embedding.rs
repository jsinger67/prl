//! The data structures describing one embedded parse tree.

use prl_runtime::tree::NodeKind;

/// The embedding of a whole tree: one [`EmbeddedNode`] per node, ordered by
/// the depth-first visit order used during layout (the root comes first).
/// It is the interface between the layout and any drawer that renders it
/// into a concrete output format.
pub type Embedding = Vec<EmbeddedNode>;

/// The embedding information for one single tree node, as produced by the
/// layout of a [`prl_runtime::tree::Tree`](prl_runtime::tree::Tree).
#[derive(Debug, Clone)]
pub struct EmbeddedNode {
    /// The depth level of the node; the root is at level 0. Determines the
    /// row (y coordinate) in a top-down drawing.
    pub y_order: usize,
    /// The logical x coordinate of the node's text center, measured in
    /// character units. Drawers scale these values to pixels.
    pub x_center: usize,
    /// The width of the node's own label in logical units (one per
    /// character, plus one unit of padding).
    pub x_extent: usize,
    /// The maximum width over the node's own label and the summed widths of
    /// all children's embeddings — the horizontal footprint the node's
    /// subtree occupies.
    pub x_extent_children: usize,
    /// The parent's `ord` within the embedding, or `None` for the root.
    pub parent: Option<usize>,
    /// A unique number reflecting the depth-first visit order of the nodes
    /// (pre-order). Parents always have a smaller `ord` than their children,
    /// so drawers can address any node — including its parent — by indexing
    /// this collection with it.
    pub ord: usize,
    /// The label to draw for this node. Terminal and skipped leaves show the
    /// scanned input text when [`Layouter::with_source`](crate::Layouter::with_source)
    /// handed over the input (truncated with an ellipsis if too long); every
    /// other label is the grammar symbol name from the tree.
    pub text: String,
    /// The kind of the underlying parse tree node.
    pub kind: NodeKind,
}
