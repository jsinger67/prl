//! Tests for the layout and the SVG drawer.

use std::fs;
use std::path::PathBuf;

use prl_layout::Layouter;
use prl_runtime::tree::{NodeKind, Tree};

/// A representative small tree:
///
/// ```text
/// Expr ──┬── Term ── Num
///        ├── PLUS
///        ├── Num
///        └── WS (skipped)
/// ```
fn make_tree() -> Tree {
    let mut tree = Tree::new();
    tree.set_terminal_names(vec!["Num".into(), "PLUS".into(), "WS".into()]);
    tree.set_non_terminal_names(vec!["Expr".into(), "Term".into()]);

    let term = tree.push_node(NodeKind::NonTerminal, 1, 0, 3); // Term
    let num_a = tree.push_node(NodeKind::Terminal, 0, 1, 2); // Num under Term
    tree.append_child(term, num_a);

    let plus = tree.push_node(NodeKind::Terminal, 1, 3, 3);
    let num_b = tree.push_node(NodeKind::Terminal, 0, 4, 4);
    let ws = tree.push_node(NodeKind::Skip, 2, 5, 5); // a skipped token
    for child in [term, plus, num_b, ws] {
        tree.append_child(0, child);
    }
    tree
}

fn temp_svg(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("prl_layout_test_{}_{name}", std::process::id()));
    path
}

#[test]
fn embed_preserves_structure() {
    let tree = make_tree();
    let layout = Layouter::new(&tree).embed().unwrap();
    let embedding = layout.embedding();

    assert_eq!(embedding.len(), tree.nodes.len());

    // `ord` values are the positions in the pre-order embedding.
    for (ord, node) in embedding.iter().enumerate() {
        assert_eq!(node.ord, ord);
    }

    // Parent links point to strictly earlier nodes and add exactly one level.
    for node in embedding {
        if let Some(parent_ord) = node.parent {
            assert!(parent_ord < node.ord);
            assert_eq!(embedding[parent_ord].y_order + 1, node.y_order);
        }
    }

    // Within a row no glyph overlaps: sibling subtrees occupy disjoint x
    // ranges, so all nodes at the same depth have pairwise disjoint bands.
    // (Nodes on *different* rows may of course share horizontal space —
    // a child is drawn centered below its parent.)
    let mut row_map: std::collections::BTreeMap<usize, Vec<(f64, f64, &str)>> =
        std::collections::BTreeMap::new();
    for node in embedding {
        row_map.entry(node.y_order).or_default().push((
            node.x_center as f64 - node.x_extent as f64 / 2.0,
            node.x_center as f64 + node.x_extent as f64 / 2.0,
            node.text.as_str(),
        ));
    }
    // Placement works with integer logical units, so centers round down and
    // adjacent glyphs may overlap by at most half a unit; anything larger
    // would mean genuinely overlapping subtrees.
    for bands in row_map.values() {
        let mut sorted = bands.clone();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        for pair in sorted.windows(2) {
            let (_, prev_right, prev_name) = pair[0];
            let (next_left, _, next_name) = pair[1];
            assert!(
                next_left + 1.0 >= prev_right,
                "'{prev_name}' and '{next_name}' overlap in their row"
            );
        }
    }

    // Coordinates stay within one unit of zero for the same rounding reason.
    // The drawer shifts everything by its own bounds, so nothing gets clipped.
    for node in embedding {
        assert!(node.x_center as i64 - node.x_extent as i64 / 2 >= -1);
    }
}

#[test]
fn parents_are_centered_above_their_children() {
    let tree = make_tree();
    let layout = Layouter::new(&tree).embed().unwrap();
    let embedding = layout.embedding();

    // For every node with children, its x center sits above the middle of
    // the band spanned by its direct children's footprints.
    for parent_ord in 0..embedding.len() {
        let children: Vec<&prl_layout::EmbeddedNode> = embedding
            .iter()
            .filter(|node| node.parent == Some(parent_ord))
            .collect();
        if children.is_empty() {
            continue;
        }

        let mut min_left = f64::MAX;
        let mut max_right = f64::MIN;
        for child in &children {
            min_left = min_left.min(child.x_center as f64 - child.x_extent_children as f64 / 2.0);
            max_right = max_right.max(child.x_center as f64 + child.x_extent_children as f64 / 2.0);
        }

        let parent = &embedding[parent_ord];
        let middle = (min_left + max_right) / 2.0;
        assert!(
            (parent.x_center as f64 - middle).abs() <= 1.0,
            "parent '{}' is not centered above its children band",
            parent.text
        );
    }
}

#[test]
fn writes_svg_with_edges_labels_and_skip_styling() {
    let tree = make_tree();
    let path = temp_svg("render.svg");
    Layouter::new(&tree)
        .with_file_path(&path)
        .embed()
        .unwrap()
        .write()
        .unwrap();

    let svg = fs::read_to_string(&path).unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(svg.ends_with("</svg>"));
    for label in ["Expr", "Term", "Num", "PLUS", "WS"] {
        assert!(svg.contains(label), "missing label '{label}'");
    }
    // One edge per non-root node.
    assert_eq!(svg.matches("<line ").count(), tree.nodes.len() - 1);
    // Skipped tokens are drawn in the muted color.
    assert!(svg.contains("#8f8f8f"), "skip color missing");

    fs::remove_file(&path).ok();
}

#[test]
fn escapes_special_characters_in_labels() {
    let mut tree = Tree::new();
    tree.set_terminal_names(vec!["A&B<>".into()]);
    tree.set_non_terminal_names(vec!["Root".into()]);
    let leaf = tree.push_node(NodeKind::Terminal, 0, 0, 1);
    tree.append_child(0, leaf);

    let path = temp_svg("escape.svg");
    Layouter::new(&tree)
        .with_file_path(&path)
        .embed()
        .unwrap()
        .write()
        .unwrap();

    let svg = fs::read_to_string(&path).unwrap();
    assert!(svg.contains("A&amp;B&lt;&gt;"), "label was not escaped");

    fs::remove_file(&path).ok();
}

#[test]
fn rejects_empty_unreachable_and_cyclic_trees() {
    // Empty tree (Tree::default has no nodes at all).
    let error = Layouter::new(&Tree::default()).embed().unwrap_err();
    assert!(error.to_string().contains("empty"));

    // A detached node is unreachable from the root.
    let mut tree = Tree::new();
    tree.push_node(NodeKind::Terminal, 0, 0, 1);
    let error = Layouter::new(&tree).embed().unwrap_err();
    assert!(error.to_string().contains("unreachable"));

    // A cycle: root → A → B → A.
    let mut tree = Tree::new();
    let a = tree.push_node(NodeKind::NonTerminal, 0, 0, 1);
    let b = tree.push_node(NodeKind::NonTerminal, 0, 1, 2);
    tree.append_child(0, a);
    tree.append_child(a, b);
    tree.append_child(b, a);
    let error = Layouter::new(&tree).embed().unwrap_err();
    assert!(error.to_string().contains("cycle"));
}

#[test]
fn handles_deep_trees_without_stack_overflow() {
    // A 4000-level chain; a recursive walk would overflow the stack.
    let mut tree = Tree::new();
    tree.set_terminal_names(vec!["Tok".into()]);
    tree.set_non_terminal_names(vec!["Chain".into()]);
    let mut parent = 0u32;
    for i in 0..4000 {
        let kind = if i % 2 == 0 {
            NodeKind::NonTerminal
        } else {
            NodeKind::Terminal
        };
        let child = tree.push_node(kind, 0, i, i + 1);
        tree.append_child(parent, child);
        parent = child;
    }

    let layout = Layouter::new(&tree).embed().unwrap();
    assert_eq!(layout.embedding().len(), 4001);
}

#[test]
fn write_requires_a_file_path() {
    let tree = make_tree();
    let error = Layouter::new(&tree).embed().unwrap().write().unwrap_err();
    assert!(error.to_string().contains("with_file_path"));
}
