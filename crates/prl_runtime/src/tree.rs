//! An arena-based parse tree.
//!
//! The tree is stored in a flat `Vec<Node>` arena instead of a pointer-based
//! structure. This makes nodes cheap to create (no allocation per node),
//! keeps the whole tree contiguous in memory, and allows iterating children
//! without following pointers.
//!
//! Each node stores the index of its first child and the index of its next
//! sibling (both `u32`, `NONE` if absent), forming a first-child/next-sibling
//! linked list inside the arena.

use std::fmt::{self, Display, Formatter};

/// Sentinel value meaning "no node".
pub const NONE: u32 = u32::MAX;

/// The kind of a tree node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// A terminal (token) leaf.
    Terminal,
    /// A non-terminal with productions.
    NonTerminal,
    /// A token that was skipped.
    Skip,
}

/// Value of the `source_start`/`source_end` fields when no source span is
/// recorded for a node. Leaves built without a parser-run location carry it.
pub const NO_SOURCE_OFFSET: u32 = u32::MAX;

/// A node in the parse tree arena.
#[derive(Debug, Clone)]
pub struct Node {
    /// Index of the first child, or `NONE`.
    pub first_child: u32,
    /// Index of the next sibling, or `NONE`.
    pub next_sibling: u32,
    /// The node kind.
    pub kind: NodeKind,
    /// Terminal index (for leaves) or non-terminal index (for internal nodes).
    pub symbol: u16,
    /// Start token number covered by this node.
    pub start: u32,
    /// End token number (exclusive) covered by this node.
    pub end: u32,
    /// Byte offset of the scanned text in the input (inclusive), or
    /// [`NO_SOURCE_OFFSET`] when no source span is recorded. Set while
    /// parsing from `token.location`; internal nodes keep their names.
    pub source_start: u32,
    /// Byte offset of the scanned text in the input (exclusive).
    pub source_end: u32,
}

/// A parse tree stored in a flat arena.
///
/// The root node is always at index `0`. Nodes are appended in creation
/// order; children are linked via `first_child`/`next_sibling`.
#[derive(Debug, Clone, Default)]
pub struct Tree {
    /// The node arena. Index 0 is the root.
    pub nodes: Vec<Node>,
    /// Terminal names for rendering.
    terminal_names: Vec<String>,
    /// Non-terminal names for rendering (indexed by non-terminal index).
    non_terminal_names: Vec<String>,
}

impl Tree {
    /// Creates an empty tree with a root node.
    pub fn new() -> Self {
        let mut tree = Self::default();
        tree.nodes.push(Node {
            first_child: NONE,
            next_sibling: NONE,
            kind: NodeKind::NonTerminal,
            symbol: 0,
            start: 0,
            end: 0,
            source_start: NO_SOURCE_OFFSET,
            source_end: NO_SOURCE_OFFSET,
        });
        tree
    }

    /// Sets the terminal names used when rendering the tree.
    pub fn set_terminal_names(&mut self, names: Vec<String>) {
        self.terminal_names = names;
    }

    /// Sets the non-terminal names used when rendering the tree.
    pub fn set_non_terminal_names(&mut self, names: Vec<String>) {
        self.non_terminal_names = names;
    }

    /// The display name of the terminal with this index, if it is set.
    pub fn terminal_name(&self, index: u16) -> Option<&str> {
        self.terminal_names
            .get(index as usize)
            .map(|name| name.as_str())
    }

    /// The display name of the non-terminal with this index, if it is set.
    pub fn non_terminal_name(&self, index: u16) -> Option<&str> {
        self.non_terminal_names
            .get(index as usize)
            .map(|name| name.as_str())
    }

    /// Appends a node and returns its index.
    pub fn push_node(&mut self, kind: NodeKind, symbol: u16, start: u32, end: u32) -> u32 {
        let idx = self.nodes.len() as u32;
        self.nodes.push(Node {
            first_child: NONE,
            next_sibling: NONE,
            kind,
            symbol,
            start,
            end,
            source_start: NO_SOURCE_OFFSET,
            source_end: NO_SOURCE_OFFSET,
        });
        idx
    }

    /// Records the span of input bytes a leaf node covers. Set while parsing
    /// (from `token.location`), so consumers such as `prl_layout` can label
    /// leaves with the text that was actually scanned. Nodes built without a
    /// recorded span keep [`NO_SOURCE_OFFSET`] and fall back to their symbol
    /// names when rendered.
    pub fn set_source_offsets(&mut self, idx: u32, start: u32, end: u32) {
        let node = &mut self.nodes[idx as usize];
        node.source_start = start;
        node.source_end = end;
    }

    /// Appends `child` as the last child of `parent`.
    pub fn append_child(&mut self, parent: u32, child: u32) {
        debug_assert_ne!(parent, child);
        if self.nodes[parent as usize].first_child == NONE {
            self.nodes[child as usize].next_sibling = NONE;
            self.nodes[parent as usize].first_child = child;
        } else {
            let mut last = self.nodes[parent as usize].first_child;
            while self.nodes[last as usize].next_sibling != NONE {
                last = self.nodes[last as usize].next_sibling;
            }
            self.nodes[last as usize].next_sibling = child;
        }
    }

    /// Returns an iterator over the children of `node`.
    pub fn children(&self, node: u32) -> Children<'_> {
        Children {
            tree: self,
            next: Some(node),
        }
    }

    /// Renders the tree as an indented string (for debugging).
    pub fn render(&self) -> String {
        let mut out = String::new();
        self.render_node(0, 0, &mut out);
        out
    }

    fn render_node(&self, idx: u32, depth: usize, out: &mut String) {
        for _ in 0..depth {
            out.push_str("  ");
        }
        let node = &self.nodes[idx as usize];
        match node.kind {
            NodeKind::Terminal | NodeKind::Skip => {
                let name = self
                    .terminal_names
                    .get(node.symbol as usize)
                    .map(|s| s.as_str())
                    .unwrap_or("<terminal>");
                out.push_str(name);
                out.push('\n');
            }
            NodeKind::NonTerminal => {
                match self.non_terminal_names.get(node.symbol as usize) {
                    Some(name) => out.push_str(name),
                    None => {
                        out.push_str("<non-terminal ");
                        out.push_str(&node.symbol.to_string());
                        out.push('>');
                    }
                }
                out.push('\n');
            }
        }
        let mut child = node.first_child;
        while child != NONE {
            self.render_node(child, depth + 1, out);
            child = self.nodes[child as usize].next_sibling;
        }
    }
}

/// Iterator over the children of a node.
pub struct Children<'a> {
    tree: &'a Tree,
    next: Option<u32>,
}

impl<'a> Iterator for Children<'a> {
    type Item = &'a Node;

    fn next(&mut self) -> Option<Self::Item> {
        let idx = self.next?;
        let node = &self.tree.nodes[idx as usize];
        self.next = if node.next_sibling == NONE {
            None
        } else {
            Some(node.next_sibling)
        };
        Some(node)
    }
}

impl Display for Tree {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render())
    }
}

/// Builds a [`Tree`] while the parser runs.
///
/// The parser opens a non-terminal node when it expands a production and
/// closes it when the production is complete; tokens (and skipped tokens)
/// are appended as leaves of the innermost open node. The root node is open
/// from the start and is closed by the parser when parsing finishes.
///
/// The `start`/`end` fields of a node roughly delimit the token numbers
/// covered by the node; they are best-effort diagnostics, not exact ranges.
///
/// Children are appended in O(1): for every open node the builder remembers
/// its last child (parallel to the open stack), so appending does not have to
/// walk the sibling chain from the first child — which matters for nodes
/// that accumulate many children (list productions).
pub struct TreeBuilder {
    tree: Tree,
    /// Stack of currently open node indices; the root is open initially.
    open: Vec<u32>,
    /// Last child appended under each node in `open` (parallel stack);
    /// [`NONE`] if that node has no children yet.
    tail: Vec<u32>,
    /// Token number of the last appended token (0 if none).
    last_number: u32,
}

impl TreeBuilder {
    /// Creates a builder for a tree with the given terminal names.
    /// The root node is open and ready to receive children.
    pub fn new(terminal_names: Vec<String>) -> Self {
        let mut tree = Tree::new();
        tree.set_terminal_names(terminal_names);
        Self {
            tree,
            open: vec![0],
            tail: vec![NONE],
            last_number: 0,
        }
    }

    /// Sets the non-terminal names used when rendering the tree.
    pub fn set_non_terminal_names(&mut self, names: Vec<String>) {
        self.tree.set_non_terminal_names(names);
    }

    /// Links `child` as the last child of the innermost open node, updating
    /// both the arena links and the tail stack. O(1) — no sibling-chain walk.
    fn link_child(&mut self, child: u32) {
        let parent = *self.open.last().expect("no open node");
        // The parent's slot in the parallel tail stack.
        let slot = self.open.len() - 1;
        let last = self.tail[slot];
        if last == NONE {
            self.tree.nodes[parent as usize].first_child = child;
        } else {
            self.tree.nodes[last as usize].next_sibling = child;
        }
        self.tail[slot] = child;
    }

    /// Opens a non-terminal node for the production being expanded.
    pub fn open_non_terminal(&mut self, symbol: u16) {
        let idx = self
            .tree
            .push_node(NodeKind::NonTerminal, symbol, self.last_number, 0);
        self.link_child(idx);
        self.open.push(idx);
        self.tail.push(NONE);
    }

    /// Closes the innermost open node (a completed production).
    pub fn close_non_terminal(&mut self) {
        let idx = self.open.pop().expect("no open node to close");
        self.tail.pop().expect("tail stack out of sync");
        let node = &mut self.tree.nodes[idx as usize];
        node.end = self.last_number.max(node.start);
    }

    /// Appends a token as a leaf of the innermost open node.
    /// Skipped tokens become `NodeKind::Skip` leaves. The leaf records the
    /// byte span of the scanned text, so `prl_layout` can label it with what
    /// the scanner actually matched.
    pub fn add_token(&mut self, token: &crate::token::Token<'_>) {
        let kind = if token.skip {
            NodeKind::Skip
        } else {
            NodeKind::Terminal
        };
        let idx = self
            .tree
            .push_node(kind, token.kind, token.number, token.number);
        self.tree
            .set_source_offsets(idx, token.location.start, token.location.end);
        self.link_child(idx);
        self.last_number = token.number;
    }

    /// Returns the built tree. The parser closes the root node beforehand.
    pub fn build(&mut self) -> Tree {
        std::mem::take(&mut self.tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::{FileName, Location};
    use crate::token::Token;

    fn location(start: u32, end: u32) -> Location {
        Location::new(FileName::from("test.txt"), start, end, 1, 1, 1, 1)
    }

    #[test]
    fn nodes_default_to_no_source_offset() {
        let mut tree = Tree::new();
        assert_eq!(tree.nodes[0].source_start, NO_SOURCE_OFFSET);
        assert_eq!(tree.nodes[0].source_end, NO_SOURCE_OFFSET);
        let idx = tree.push_node(NodeKind::Terminal, 1, 2, 3);
        assert_eq!(tree.nodes[idx as usize].source_start, NO_SOURCE_OFFSET);
    }

    #[test]
    fn builder_records_scanned_text_spans() {
        let mut builder = TreeBuilder::new(vec!["Num".into(), "WS".into()]);
        let num = Token::new("42", 0, location(5, 7), 1);
        builder.add_token(&num);
        // Whitespace reuses the token number; it still gets its own leaf.
        let ws = Token::new(" ", 2, location(7, 8), 1);
        builder.add_token(&ws);
        let tree = builder.build();

        assert_eq!(tree.nodes.len(), 3); // root plus two leaves
        assert_eq!(tree.nodes[0].kind, NodeKind::NonTerminal);
        assert_eq!(tree.nodes[1].source_start, 5);
        assert_eq!(tree.nodes[1].source_end, 7);
        assert_eq!(tree.nodes[2].source_start, 7);
        assert_eq!(tree.nodes[2].source_end, 8);
        // The non-terminal root keeps the sentinel; only leaves get spans.
        assert_eq!(tree.nodes[0].source_start, NO_SOURCE_OFFSET);
    }

    #[test]
    fn set_source_offsets_records_a_span() {
        let mut tree = Tree::new();
        let idx = tree.push_node(NodeKind::Skip, 2, 3, 4);
        tree.set_source_offsets(idx, 10, 14);
        assert_eq!(tree.nodes[idx as usize].source_start, 10);
        assert_eq!(tree.nodes[idx as usize].source_end, 14);
    }
}
