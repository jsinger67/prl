//! Character class collection and disjointification.
//!
//! The scanner runtime maps each scanned character through a `classify`
//! function to one of a small number of character classes, and the baked
//! DFA tables are keyed by those classes. This module computes the classes
//! from the grammar's regex patterns:
//!
//! 1. Every character-set atom of every pattern becomes a *base set* (a
//!    union of disjoint char ranges; negated sets and the dot are already
//!    resolved into positive ranges by the regex parser).
//! 2. The range endpoints partition the character space into intervals on
//!    which every base set's membership is constant. Each non-empty interval
//!    becomes one class.
//!
//! The resulting classes are mutually exclusive (a char belongs to exactly
//! one) and exhaustive (every char maps to a class), and each base set is
//! exactly a union of classes. The number of classes grows linearly with
//! the number of distinct range endpoints — not exponentially with the
//! number of patterns.

use super::regex::{complement_ranges, RegexAst};

/// A character class: one or more disjoint inclusive intervals covering a
/// connected region of the character space.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharClass {
    /// Inclusive `(start, end)` intervals, sorted and disjoint.
    pub intervals: Vec<(char, char)>,
}

impl CharClass {
    /// Whether `c` belongs to this class.
    pub fn contains(&self, c: char) -> bool {
        self.intervals
            .iter()
            .any(|&(start, end)| c >= start && c <= end)
    }
}

/// The sorted, disjoint collection of character classes used by the
/// compiled scanner.
#[derive(Debug, Clone)]
pub struct ClassSet {
    /// One class per partition interval.
    pub classes: Vec<CharClass>,
}

impl ClassSet {
    /// Builds the class partition from all base sets collected from the
    /// patterns of all terminals.
    pub fn from_base_sets(base_sets: &[Vec<(char, char)>]) -> Self {
        // Collect boundary points: every range start and every range end+1,
        // so that membership in any base set is constant within each gap.
        let mut boundaries: Vec<u32> = vec![0];
        for set in base_sets {
            for &(start, end) in set {
                boundaries.push(start as u32);
                if end < char::MAX {
                    // Nothing to partition beyond the last character.
                    boundaries.push(end as u32 + 1);
                }
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();

        let max = char::MAX as u32;
        let mut classes: Vec<CharClass> = Vec::new();
        for w in boundaries.windows(2) {
            let (start, end) = (w[0], w[1] - 1);
            if start <= end {
                classes.push(CharClass {
                    intervals: vec![(codepoint(start), codepoint(end))],
                });
            }
        }
        // The space after the last boundary extends to the max char.
        if let Some(&last) = boundaries.last() {
            if last <= max {
                classes.push(CharClass {
                    intervals: vec![(codepoint(last), char::MAX)],
                });
            }
        }
        Self { classes }
    }

    /// The class indices whose intervals are entirely inside `ranges`.
    /// Because the boundary points above make membership constant per
    /// class, a class is either fully inside or fully outside any base set.
    pub fn member_classes(&self, ranges: &[(char, char)]) -> Vec<u32> {
        let mut result = Vec::new();
        for (idx, class) in self.classes.iter().enumerate() {
            let (start, end) = class.intervals[0];
            let inside = ranges.iter().any(|&(rs, re)| start >= rs && end <= re);
            if inside {
                result.push(idx as u32);
            }
        }
        result
    }

    /// The total number of classes.
    pub fn num_classes(&self) -> u32 {
        self.classes.len() as u32
    }
}

/// Collects the base character sets from a parsed regex AST: one entry per
/// distinct character-set atom (negated classes and dots already resolved
/// into positive ranges).
pub fn collect_base_sets(ast: &RegexAst) -> Vec<Vec<(char, char)>> {
    let mut sets = Vec::new();
    collect_into(ast, &mut sets);
    // Normalize: merge overlapping/adjacent ranges within each set.
    sets.iter_mut().for_each(normalize_ranges);
    sets.sort();
    sets.dedup();
    sets
}

/// Recursively collects character-set atoms from an AST node.
fn collect_into(ast: &RegexAst, sets: &mut Vec<Vec<(char, char)>>) {
    match ast {
        RegexAst::CharSet(ranges) => sets.push(ranges.clone()),
        // The dot matches any character except newline and carriage return.
        RegexAst::Dot => {
            sets.push(complement_ranges(&[('\n', '\n'), ('\r', '\r')]));
        }
        RegexAst::Concat(parts) => parts.iter().for_each(|p| collect_into(p, sets)),
        RegexAst::Alt(parts) => parts.iter().for_each(|p| collect_into(p, sets)),
        RegexAst::Star(body) | RegexAst::Plus(body) | RegexAst::Opt(body) => {
            collect_into(body, sets)
        }
        RegexAst::Repeat { body, .. } => collect_into(body, sets),
    }
}

/// Sorts ranges by start and merges overlapping or adjacent ones.
pub fn normalize_ranges(ranges: &mut Vec<(char, char)>) {
    if ranges.is_empty() {
        return;
    }
    let mut sorted: Vec<(char, char)> = std::mem::take(ranges);
    sorted.sort_by_key(|(start, _)| *start as u32);
    let mut merged: Vec<(char, char)> = Vec::with_capacity(sorted.len());
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if (start as u32) <= (last.1 as u32).saturating_add(1) => {
                last.1 = last.1.max(end);
            }
            _ => merged.push((start, end)),
        }
    }
    *ranges = merged;
}

/// The set difference `a \ b`: removes every char of the (normalized)
/// ranges `b` from the (sorted, disjoint) ranges `a`.
pub fn subtract_char_ranges(a: &[(char, char)], b: &[(char, char)]) -> Vec<(char, char)> {
    let mut result: Vec<(u32, u32)> = a.iter().map(|&(s, e)| (s as u32, e as u32)).collect();
    for &(bs, be) in b {
        let (bs, be) = (bs as u32, be as u32);
        let mut new_result: Vec<(u32, u32)> = vec![];
        for &(s, e) in &result {
            if be < s || bs > e {
                // No overlap: keep the interval untouched.
                new_result.push((s, e));
                continue;
            }
            if bs > s {
                new_result.push((s, bs - 1));
            }
            if be < e {
                new_result.push((be + 1, e));
            }
        }
        result = new_result;
    }

    result
        .into_iter()
        .map(|(s, e)| (codepoint(s), codepoint(e)))
        .collect()
}

/// Converts a code point into a `char` (always valid input here).
pub(crate) fn codepoint(v: u32) -> char {
    char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_ranges_merges() {
        // Overlapping or adjacent ranges merge into one.
        let mut merged = vec![('a', 'c'), ('d', 'f'), ('x', 'z')];
        normalize_ranges(&mut merged);
        assert_eq!(merged, vec![('a', 'f'), ('x', 'z')]);
    }

    #[test]
    fn test_class_partition_is_complete_and_disjoint() {
        let cs = ClassSet::from_base_sets(&[vec![('a', 'z')]]);
        // Boundaries 0, 'a', 'z'+1 => three classes.
        assert_eq!(cs.classes.len(), 3);
        assert!(!cs.classes[0].contains('b'), "'b' is inside [a-z]");
        assert!(cs.classes[1].contains('m'));
        // '_' (0x5F) sorts before 'a', so it belongs to the first class;
        // '~' (0x7E) comes after 'z'.
        assert!(cs.classes[2].contains('~'));
        // Every char maps to exactly one class.
        for c in ['!', 'z', '~', '0'] {
            let hits = cs.classes.iter().filter(|cl| cl.contains(c)).count();
            assert_eq!(hits, 1, "char {c:?} belongs to {hits} classes");
        }
    }

    #[test]
    fn test_member_classes() {
        let cs = ClassSet::from_base_sets(&[vec![('a', 'm')], vec![('n', 'z')]]);
        // Partition: [0, a-1], [a, m], [n, z], [z+1, MAX].
        assert_eq!(cs.classes.len(), 4);
        assert_eq!(cs.member_classes(&[('a', 'm')]), vec![1]);
        assert_eq!(cs.member_classes(&[('n', 'z')]), vec![2]);
    }
}
