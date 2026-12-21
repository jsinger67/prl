//! The layout computation: arranges the nodes of a parse tree into the plane.
//!
//! The algorithm is a port of the one used by `syntree_layout`, adapted to
//! [`prl_runtime`]'s arena-based [`Tree`](prl_runtime::tree::Tree): node
//! indices double as stable ids, so no pointer/HashMap indirection is needed.
//! It runs in three passes:
//!
//! 1. an iterative depth-first walk collecting pre-order orderings, depths
//!    and parent links (iterative on purpose — parse trees of deeply nested
//!    inputs can get arbitrarily deep and must not overflow the stack),
//! 2. a reverse pass over the pre-order computing each node's horizontal
//!    footprint: its own label width against the summed footprints of its
//!    children, taking the maximum (a children band is centered under its
//!    parent, so the wider of the two determines the footprint),
//! 3. a forward pass placing every node at the center of its position within
//!    its parent's children band; siblings are laid out left-to-right and the
//!    whole band is centered below its parent.
//!
//! Because each subtree fits into its parent's footprint band by induction,
//! sibling subtrees never overlap and all coordinates stay non-negative.

use prl_runtime::tree::{NodeKind, Tree, NONE};

use crate::{EmbeddedNode, Embedding, LayoutError, Result};

/// Ellipsis appended to source-text labels that exceed the maximum length.
const ELLIPSIS: &str = "...";

/// Lays out `tree` and returns its [`Embedding`], ordered pre-order (root first).
/// `source` is the text the tokens were scanned from, as handed over via
/// [`Layouter::with_source`](crate::Layouter::with_source); terminal and skip
/// leaves are labeled with their input text when it can be recovered.
pub(crate) fn embed(tree: &Tree, source: Option<&str>, max_label_len: usize) -> Result<Embedding> {
    let n = tree.nodes.len();
    if n == 0 {
        return Err(LayoutError::Description("the parse tree is empty".into()));
    }

    // --- Pass 1: iterative DFS from the root --------------------------------
    // `order` lists node arena indices in pre-order; `depths` is parallel to
    // it. Parent links are recorded as the *ordinals* (positions in `order`)
    // of the pushing parent, which is known while its children are pushed.
    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut depths: Vec<usize> = vec![];
    let mut parent_ord: Vec<Option<usize>> = vec![None; n]; // arena-indexed
    let mut texts: Vec<String> = vec![String::new(); n]; // arena-indexed, filled while walking
    let mut widths: Vec<usize> = vec![0; n]; // arena-indexed

    // Stack entries are (node, depth). Children are collected in sibling order
    // and pushed reversed, so the first child is popped next and its whole
    // subtree completes before the second child is reached (pre-order).
    let mut stack: Vec<(u32, usize)> = vec![(0, 0)];
    let mut seen = vec![false; n];

    while let Some((idx, depth)) = stack.pop() {
        if seen[idx as usize] {
            return Err(LayoutError::Description(format!(
                "parse tree contains a cycle at node {idx}"
            )));
        }
        seen[idx as usize] = true;

        depths.push(depth);
        let ord = order.len();
        order.push(idx);

        let node = &tree.nodes[idx as usize];
        texts[idx as usize] = label(tree, node, source, max_label_len);
        widths[idx as usize] = texts[idx as usize].chars().count() + 1;

        // Collect the children in sibling order and push them reversed.
        let mut children: Vec<u32> = vec![];
        let mut child = node.first_child;
        while child != NONE {
            children.push(child);
            child = tree.nodes[child as usize].next_sibling;
        }
        for child in children.into_iter().rev() {
            parent_ord[child as usize] = Some(ord);
            stack.push((child, depth + 1));
        }
    }

    if order.len() != n {
        return Err(LayoutError::Description(
            "parse tree contains unreachable nodes".into(),
        ));
    }

    // --- Pass 2: footprints, children before parents -------------------------
    // In pre-order every descendant of a node appears after it, so iterating
    // the order in reverse guarantees that all children are finished before
    // their parent is visited.
    let mut children_width: Vec<usize> = vec![0; n]; // ord-indexed, summed children footprints
    let mut footprints: Vec<usize> = vec![0; n]; // ord-indexed, subtree footprint

    for ord in (0..n).rev() {
        let idx = order[ord] as usize;
        let own_width = widths[idx];
        let footprint = own_width.max(children_width[ord]);
        footprints[ord] = footprint;
        if let Some(parent) = parent_ord[idx] {
            children_width[parent] += footprint;
        }
    }

    // --- Pass 3: horizontal placement ----------------------------------------
    // One forward pass suffices: all children of a node are processed
    // consecutively (any nodes in between belong to an earlier sibling's
    // subtree), so a per-parent cursor walks each children band left-to-right.
    let mut x_centers: Vec<usize> = vec![0; n]; // ord-indexed
    let mut cursors: Vec<Option<usize>> = vec![None; n]; // parent-ord-indexed

    for ord in 0..n {
        let idx = order[ord] as usize;
        match parent_ord[idx] {
            None => {
                // The root is centered over its own subtree footprint.
                x_centers[ord] = footprints[ord] / 2;
            }
            Some(parent) => {
                let start = cursors[parent].unwrap_or_else(|| {
                    x_centers[parent].saturating_sub(children_width[parent] / 2)
                });
                x_centers[ord] = start + footprints[ord] / 2;
                cursors[parent] = Some(start + footprints[ord]);
            }
        }
    }

    // --- Assemble the embedding ------------------------------------------------
    let mut embedding: Embedding = Vec::with_capacity(n);
    for (ord, idx) in order.iter().enumerate() {
        let idx = *idx as usize;
        let node = &tree.nodes[idx];
        embedding.push(EmbeddedNode {
            y_order: depths[ord],
            x_center: x_centers[ord],
            x_extent: widths[idx],
            x_extent_children: footprints[ord],
            parent: parent_ord[idx],
            ord,
            text: texts[idx].clone(),
            kind: node.kind,
        });
    }

    Ok(embedding)
}

/// The display label of a node. Terminal and skipped leaves are labeled with
/// the input text they cover when [`source_text`] can recover it; otherwise
/// — and always for non-terminals — the grammar symbol name is used,
/// mirroring [`Tree::render`]'s fallbacks.
fn label(
    tree: &Tree,
    node: &prl_runtime::tree::Node,
    source: Option<&str>,
    max_label_len: usize,
) -> String {
    match node.kind {
        NodeKind::Terminal | NodeKind::Skip => source_text(source, node, max_label_len)
            .unwrap_or_else(|| {
                tree.terminal_name(node.symbol)
                    .unwrap_or("<terminal>")
                    .to_string()
            }),
        NodeKind::NonTerminal => tree
            .non_terminal_name(node.symbol)
            .map(str::to_string)
            .unwrap_or_else(|| format!("<non-terminal {}>", node.symbol)),
    }
}

/// Slices the scanned text of a leaf out of `source`, truncated with an
/// ellipsis when it is longer than `max_label_len`. Returns `None` when no
/// source was handed over or the recorded byte span does not describe a valid
/// substring (unrecorded nodes, offsets past the end, or splits inside a
/// multi-byte character — belt-and-braces, since scanner offsets are char
/// boundary safe by construction).
fn source_text(
    source: Option<&str>,
    node: &prl_runtime::tree::Node,
    max_label_len: usize,
) -> Option<String> {
    let source = source?;
    if node.source_start == prl_runtime::tree::NO_SOURCE_OFFSET
        || node.source_end == prl_runtime::tree::NO_SOURCE_OFFSET
    {
        return None;
    }
    let (start, end) = (node.source_start as usize, node.source_end as usize);
    if start > end || end > source.len() {
        return None;
    }
    // String slicing panics on non-char-boundary offsets; fall back to the
    // symbol name instead.
    if !source.is_char_boundary(start) || !source.is_char_boundary(end) {
        return None;
    }

    let text = &source[start..end];
    let len = text.chars().count();
    if len <= max_label_len {
        return Some(text.to_string());
    }
    // Keep the label at `max_label_len` characters including the ellipsis:
    // a limit below its width degrades to just the ellipsis.
    let keep = max_label_len.saturating_sub(ELLIPSIS.chars().count());
    let mut truncated: String = text.chars().take(keep).collect();
    truncated.push_str(ELLIPSIS);
    Some(truncated)
}
