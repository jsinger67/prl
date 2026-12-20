//! Parse tree visualization for `prl`: lays a generated parser's parse tree
//! out in the plane and renders it as an SVG file.
//!
//! Large parse trees are hard to grasp from [`prl_runtime`]'s indented
//! [`Tree::render`](prl_runtime::tree::Tree::render) output — indentation
//! stops being readable once a tree grows past a handful of levels. This
//! crate draws the same information as a tree diagram instead, so grammar
//! developers can see at a glance how the parser actually expands their
//! rules (including which tokens were skipped).
//!
//! The crate is a port of the layout algorithm used by
//! [`syntree_layout`](https://docs.rs/syntree_layout), adapted to
//! [`prl_runtime::tree::Tree`]'s arena representation — same visual language
//! (Courier font, white canvas, rows of nodes connected by edges), but with
//! no external dependencies beyond the runtime itself.
//!
//! # How it works
//!
//! 1. [`Layouter`] embeds every node: a depth-first pass computes depths and
//!    parent links, then each node gets a horizontal position such that
//!    sibling subtrees never overlap and each subtree is centered below its
//!    parent.
//! 2. A [`Drawer`] turns the resulting [`Embedding`] into a concrete output;
//!    [`SvgDrawer`] writes an SVG file, and custom drawers can consume the
//!    embedding for other formats.
//!
//! Node labels come from the tree's display names — terminal and non-terminal
//! names set by the generated parser. Skipped tokens (comments, whitespace)
//! are drawn in a muted gray so they stay visible but recessive.
//!
//! # Scale
//!
//! Layout is linear in the number of nodes, so very large trees work — but
//! their drawings grow with them: rendering canada.json (2 MB, ~950k tree
//! nodes) produces an SVG about 200 MB wide that most viewers cannot open.
//! The crate targets grammar development, where trees are small to moderate;
//! for huge inputs, visualize a subtree or trim the document first.
//!
//! # Future work
//!
//! Labeling leaves with the actually scanned input text (instead of their
//! symbol names) is planned — see `docs/backlog.md` in the repository for
//! the prerequisite check and design sketch.
//!
//! # Example
//!
//! ```
//! use prl_layout::Layouter;
//! use prl_runtime::tree::{NodeKind, Tree};
//!
//! // A minimal tree: the root "Expr" with terminals "Num", "PLUS" and "Num".
//! let mut tree = Tree::new();
//! tree.set_non_terminal_names(vec!["Expr".into()]);
//! tree.set_terminal_names(vec!["Num".into(), "PLUS".into()]);
//! let lhs = tree.push_node(NodeKind::Terminal, 0, 1, 2);
//! let op = tree.push_node(NodeKind::Terminal, 1, 3, 4);
//! let rhs = tree.push_node(NodeKind::Terminal, 0, 5, 6);
//! for child in [lhs, op, rhs] {
//!     tree.append_child(0, child);
//! }
//!
//! // In real code the tree comes from a generated parser instead:
//! //   let tree = parser::Parser::new().parse(&input, file_name, &mut actions)?;
//! let svg_path = std::env::temp_dir().join(format!("prl_layout_example_{}.svg", std::process::id()));
//! Layouter::new(&tree)
//!     .with_file_path(&svg_path)
//!     .embed()
//!     .expect("layout should succeed")
//!     .write()
//!     .expect("drawing should succeed");
//! assert!(svg_path.exists());
//! ```

mod drawer;
mod embedding;
mod errors;
pub(crate) mod internal;
mod layouter;
mod svg_drawer;

pub use drawer::Drawer;
pub use embedding::{EmbeddedNode, Embedding};
pub use errors::{LayoutError, Result};
pub use layouter::Layouter;
pub use svg_drawer::SvgDrawer;
