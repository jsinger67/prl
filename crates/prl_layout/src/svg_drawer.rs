//! The default drawer: renders an [`Embedding`] as an SVG file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use prl_runtime::tree::NodeKind;

use crate::{Drawer, EmbeddedNode, LayoutError, Result};

/// Font size in pixels; one logical x unit is one character of this font.
const FONT_SIZE: f64 = 10.0;
/// Row pitch factor, as in `syntree_layout`: rows are `FONT_SIZE * Y_FACTOR` apart.
const Y_FACTOR: f64 = 3.5;
/// Pixels per logical x unit (one character advance).
const X_UNIT: f64 = FONT_SIZE;
/// Margins around the drawing, as in `syntree_layout`.
const MARGIN_X: f64 = 10.0;
const MARGIN_Y: f64 = 25.0;

/// Normal node text color.
const TEXT_COLOR: &str = "#1a1a1a";
/// Muted color for skipped tokens, so they stay visible but recessive.
const SKIP_COLOR: &str = "#8f8f8f";
/// Edge colors: dark for regular edges, light gray into skipped nodes.
const EDGE_COLOR: &str = "#3d3d3d";
const SKIP_EDGE_COLOR: &str = "#c4c4c4";

/// Where an edge leaves its parent's label: this far below the parent's text
/// baseline, so the line starts clear of the glyphs instead of through them.
const EDGE_START_BELOW_PARENT: f64 = FONT_SIZE * 1.5;
/// Where an edge arrives: this far above the child's text baseline, just
/// clear of its cap height.
const EDGE_END_ABOVE_CHILD: f64 = FONT_SIZE + 3.0;

/// The built-in [`Drawer`] writing SVG files with a Courier font on a white
/// background (so drawings stay readable on dark editor themes too).
#[derive(Debug, Default)]
pub struct SvgDrawer;

impl SvgDrawer {
    /// Creates a fresh instance.
    pub const fn new() -> Self {
        Self
    }
}

impl Drawer for SvgDrawer {
    /// Renders `embedding` as SVG into the file named `file_name`.
    ///
    /// Logical x units become pixels at [`X_UNIT`] per unit, rows are spaced
    /// by `FONT_SIZE * Y_FACTOR`, and the drawing is shifted so its leftmost
    /// glyph touches the margin. Skipped tokens are drawn in a muted gray
    /// (labels and their incoming edges) so grammar-relevant tokens stand out.
    fn draw(&self, file_name: &Path, embedding: &[EmbeddedNode]) -> Result<()> {
        if embedding.is_empty() {
            return Err(LayoutError::Description(
                "cannot draw an empty embedding".into(),
            ));
        }

        // Bounds of all glyphs; a parent's label can be wider than the band
        // its children occupy, so text may stick slightly out of bands.
        let mut min_left = f64::MAX;
        let mut max_right = f64::MIN;
        let mut max_depth = 0usize;
        for node in embedding {
            let left = node.x_center as f64 - node.x_extent as f64 / 2.0;
            let right = node.x_center as f64 + node.x_extent as f64 / 2.0;
            min_left = min_left.min(left);
            max_right = max_right.max(right);
            max_depth = max_depth.max(node.y_order);
        }

        // Pixel mapping: logical x (with all glyphs >= 0 by construction)
        // shifted so the leftmost one touches the margin.
        let pixel_x = |logical_x: f64| MARGIN_X + (logical_x - min_left) * X_UNIT;
        let row_y = |depth: usize| MARGIN_Y + depth as f64 * FONT_SIZE * Y_FACTOR;

        let width = (max_right - min_left) * X_UNIT + 2.0 * MARGIN_X;
        let height = row_y(max_depth) + FONT_SIZE + MARGIN_Y;

        let file = File::create(file_name).map_err(LayoutError::Io)?;
        let mut out = BufWriter::new(file);

        write!(
            &mut out,
            r#"<svg xmlns="http://www.w3.org/2000/svg" version="1.1" lang="en" viewBox="0 0 {width:.1} {height:.1}" width="{width:.1}" height="{height:.1}">"#,
        )?;
        // White background, like syntree_layout's drawer.
        write!(
            &mut out,
            r#"<rect x="0" y="0" width="{width:.1}" height="{height:.1}" fill="white"/>"#,
        )?;

        for node in embedding {
            let is_skip = node.kind == NodeKind::Skip;
            let color = if is_skip { SKIP_COLOR } else { TEXT_COLOR };
            let x = pixel_x(node.x_center as f64);
            let y = row_y(node.y_order);

            // Parent-to-child edge first, so labels draw on top of it. It
            // starts a font size and a half below the parent's baseline and
            // ends just above the child's glyphs — never through either.
            if let Some(parent_ord) = node.parent {
                let parent = &embedding[parent_ord];
                let x1 = pixel_x(parent.x_center as f64);
                let y1 = row_y(parent.y_order) + EDGE_START_BELOW_PARENT;
                write!(
                    &mut out,
                    r#"<line x1="{x1:.1}" y1="{y1:.1}" x2="{x2:.1}" y2="{y2:.1}" stroke="{stroke}" stroke-width="1"/>"#,
                    x2 = x,
                    y2 = y - EDGE_END_ABOVE_CHILD,
                    stroke = if is_skip { SKIP_EDGE_COLOR } else { EDGE_COLOR },
                )?;
            }

            write!(
                &mut out,
                r#"<text x="{x:.1}" y="{y:.1}" fill="{color}" text-anchor="middle" font-family="Courier" font-size="{size:.0}">{text}</text>"#,
                color = color,
                size = FONT_SIZE,
                text = escape_text(&node.text),
            )?;
        }

        write!(&mut out, r#"</svg>"#)?;
        out.flush().map_err(LayoutError::Io)?;
        Ok(())
    }
}

/// Escapes the characters that must not appear raw in SVG text content.
fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}
