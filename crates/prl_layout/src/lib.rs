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
//! # Scanned token text
//!
//! Symbol names say *what* a leaf matched; what it actually matched is one
//! step more informative (`Number` vs `12`). [`Layouter::with_source`] hands
//! over the scanned input, and terminal/skip leaves are then labeled with
//! their real text — parsers record each leaf's byte span in the tree while
//! scanning. Labels longer than the maximum width (60 characters by default,
//! set via [`Layouter::with_max_label_len`]) are truncated with an ellipsis,
//! so multi-line comments stay readable; trees whose leaves carry no spans
//! simply keep their symbol names.
//!
//! # Scale
//!
//! Layout is linear in the number of nodes, so very large trees work — but
//! their drawings grow with them: rendering canada.json (2 MB, ~950k tree
//! nodes) produces an SVG about 200 MB wide that most viewers cannot open.
//! The crate targets grammar development, where trees are small to moderate;
//! for huge inputs, visualize a subtree or trim the document first.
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
//! // Parsers record each leaf's byte span in the input, so simulate that
//! // here and hand over the scanned text: leaves are then labeled with what
//! // was actually matched rather than their symbol names.
//! tree.set_source_offsets(lhs, 0, 1); // "1"
//! tree.set_source_offsets(op, 1, 2); // "+"
//! tree.set_source_offsets(rhs, 2, 4); // "42"
//! let input = "1+42";
//!
//! let svg_path = std::env::temp_dir().join(format!("prl_layout_example_{}.svg", std::process::id()));
//! let layout = Layouter::new(&tree)
//!     .with_source(input)
//!     .with_file_path(&svg_path)
//!     .embed()
//!     .expect("layout should succeed");
//! assert_eq!(layout.embedding()[0].text, "Expr"); // root keeps its name
//! assert_eq!(layout.embedding()[1].text, "1"); // leaf shows scanned text
//! layout.write().expect("drawing should succeed");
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
