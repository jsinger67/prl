//! Terminal pattern compilation for the scanner.
//!
//! Pattern syntax is provided by `regex-syntax` (the same frontend
//! `scnr2` uses), so grammar files accept exactly the regular-expression
//! subset of the Rust `regex` crate — including escapes (`\d`, `\x41`, …)
//! and Unicode character classes. This module converts a parsed pattern
//! into the internal [`RegexAst`] used by the NFA construction:
//!
//! - Literals, character classes (negation is already resolved inside the
//!   HIR — including the dot), concatenation and alternation map directly.
//! - Greedy repetitions become [`RegexAst::Repeat`]; non-greedy ones are
//!   rejected like scnr2 does ("consider different scanner modes").
//! - Anchors (`^`, `$`, `\b`, `\B`) have no character-automaton equivalent
//!   and are rejected with an explicit error.
//!
//! Capture groups (including named and non-capturing) are transparent: the
//! scanner has no capture semantics, mirroring scnr2's conversion.

use anyhow::{bail, Result};
use regex_syntax::hir::{Class, Hir, HirKind};
use regex_syntax::Parser;

/// A node of the internal regular-expression representation produced from
/// a `regex-syntax` HIR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegexAst {
    /// A character set: a union of disjoint char ranges (negation already
    /// resolved by `regex-syntax`).
    CharSet(Vec<(char, char)>),
    /// Matches only the empty string.
    Epsilon,
    /// Concatenation (a sequence).
    Concat(Vec<RegexAst>),
    /// Alternation (`e1|e2|...`).
    Alt(Vec<RegexAst>),
    /// Bounded repetition (`{m}`, `{m,n}` or unbounded `{m,}`; a minimum
    /// of zero with no maximum becomes [`RegexAst::Star`] semantics in the
    /// NFA builder).
    Repeat {
        /// Minimum number of repetitions.
        min: usize,
        /// Maximum number of repetitions, or `None` for unbounded.
        max: Option<usize>,
        /// The repeated expression.
        body: Box<RegexAst>,
    },
}

/// Compiles a terminal pattern into a [`RegexAst`].
pub fn compile_pattern(pattern: &str) -> Result<RegexAst> {
    let mut parser = Parser::new();
    let hir = parser.parse(pattern)?;
    hir_to_ast(&hir)
}

/// Converts a `regex-syntax` HIR into the internal AST. The unsupported
/// constructs mirror scnr2's rejection behavior: anchors and non-greedy
/// repetitions produce explicit compile errors instead of silent
/// misinterpretation.
fn hir_to_ast(hir: &Hir) -> Result<RegexAst> {
    match hir.kind() {
        HirKind::Empty => Ok(RegexAst::Epsilon),

        // Anchors have no character-automaton equivalent (scnr2 rejects
        // them as well).
        HirKind::Look(_) => bail!(
            "Anchors (^, $, \\b, \\B) are not supported in scanner patterns"
        ),

        // A literal: one char becomes a set, several chars become a
        // concatenation of sets.
        HirKind::Literal(literal) => {
            let text = std::str::from_utf8(&literal.0)?;
            let chars: Vec<char> = text.chars().collect();
            Ok(match chars.len() {
                0 => RegexAst::Epsilon,
                1 => RegexAst::CharSet(vec![(chars[0], chars[0])]),
                _ => RegexAst::Concat(
                    chars
                        .into_iter()
                        .map(|c| RegexAst::CharSet(vec![(c, c)]))
                        .collect(),
                ),
            })
        }

        // Character classes: negation and differences are already resolved
        // into positive ranges by `regex-syntax`.
        HirKind::Class(class) => Ok(RegexAst::CharSet(class_to_ranges(class)?)),

        // Greedy repetitions only; non-greedy ones are rejected like scnr2.
        HirKind::Repetition(repetition) => {
            if !repetition.greedy {
                bail!(
                    "Non-greedy repetitions are not supported in scanner \
                     patterns; consider different scanner modes instead"
                );
            }
            let body = Box::new(hir_to_ast(&repetition.sub)?);
            Ok(RegexAst::Repeat {
                min: repetition.min as usize,
                max: repetition.max.map(|m| m as usize),
                body,
            })
        }

        // Capture groups (capturing, named, non-capturing) are transparent.
        HirKind::Capture(capture) => hir_to_ast(&capture.sub),

        // Concatenation and alternation: single-element lists collapse.
        HirKind::Concat(hirs) => Ok(if hirs.len() == 1 {
            hir_to_ast(&hirs[0])?
        } else {
            let parts = hirs
                .iter()
                .map(hir_to_ast)
                .collect::<Result<Vec<_>>>()?;
            RegexAst::Concat(parts)
        }),

        HirKind::Alternation(hirs) => Ok(if hirs.len() == 1 {
            hir_to_ast(&hirs[0])?
        } else {
            let parts = hirs.iter().map(hir_to_ast).collect::<Result<Vec<_>>>()?;
            RegexAst::Alt(parts)
        }),
    }
}

/// Converts a HIR character class into positive char ranges. Byte classes
/// cannot be represented in a character-based scanner and are rejected.
fn class_to_ranges(class: &Class) -> Result<Vec<(char, char)>> {
    match class {
        Class::Unicode(unicode) => Ok(unicode.ranges().iter().map(range_to_pair).collect()),
        Class::Bytes(_bytes) => bail!("Byte classes are not supported by the scanner"),
    }
}

/// The inclusive endpoints of a Unicode class range.
fn range_to_pair(r: &regex_syntax::hir::ClassUnicodeRange) -> (char, char) {
    (r.start(), r.end())
}

/// The complement of `ranges` over the valid character space
/// (`0..=0x10FFFF`, excluding the surrogate hole `0xD800..=0xDFFF`).
/// Result ranges are sorted, disjoint and hold only valid chars.
pub(crate) fn complement_ranges(ranges: &[(char, char)]) -> Vec<(char, char)> {
    let max = char::MAX as u32;
    if ranges.is_empty() {
        return vec![(char::MIN, char::MAX)];
    }
    // Sort and merge overlapping/adjacent ranges.
    let mut sorted: Vec<(char, char)> = ranges.to_vec();
    sorted.sort_by_key(|(start, _)| *start as u32);
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(sorted.len());
    for &(start, end) in &sorted {
        let (s, e) = (start as u32, end as u32);
        match merged.last_mut() {
            Some(last) if s <= last.1.saturating_add(1) => {
                last.1 = last.1.max(e);
            }
            _ => merged.push((s, e)),
        }
    }

    // The gaps between the merged ranges; each gap is split around the
    // surrogate hole so that every resulting range contains only valid
    // chars (Rust strings never contain surrogates anyway).
    let mut result: Vec<(char, char)> = Vec::with_capacity(merged.len() + 1);
    let mut next = 0u32;
    for &(start, end) in &merged {
        if start > next {
            push_gap(&mut result, next, start - 1);
        }
        next = end.saturating_add(1);
    }
    if next <= max {
        push_gap(&mut result, next, max);
    }
    result
}

/// Pushes the inclusive gap `[start, end]` into `result`, splitting it
/// around the surrogate hole.
fn push_gap(result: &mut Vec<(char, char)>, start: u32, end: u32) {
    let hole_start = 0xD800u32;
    let hole_end = 0xDFFFu32;
    if end < hole_start || start > hole_end {
        result.push((codepoint(start), codepoint(end)));
    } else {
        if start < hole_start {
            result.push((codepoint(start), codepoint(hole_start - 1)));
        }
        if end > hole_end {
            result.push((codepoint(hole_end + 1), codepoint(end)));
        }
    }
}

/// Converts a code point into a `char` (the input is always valid, but
/// fall back gracefully to satisfy the type).
fn codepoint(v: u32) -> char {
    char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER)
}