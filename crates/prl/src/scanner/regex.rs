//! A small regular-expression engine for the scanner compiler.
//!
//! The grammar file's terminal patterns are compiled here into a character
//! set automaton. Only the subset needed by `.par` grammars is supported:
//! literals with escapes, `.` (any char except newline), `[...]` character
//! classes (with ranges and negation), alternation `|`, grouping `( )`, and
//! the repetition operators `*`, `+`, `?` and `{m,n}`.
//!
//! Negated character classes and the dot are resolved into positive ranges
//! at parse time, so the AST only ever carries unions of non-empty char
//! ranges. This keeps the downstream NFA construction simple.

use anyhow::{bail, Result};

/// A node of the parsed regular expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegexAst {
    /// A character set: a union of non-empty, disjoint-free char ranges.
    CharSet(Vec<(char, char)>),
    /// The dot: any character except `\n` and `\r`.
    Dot,
    /// Concatenation (a sequence; single-element sequences are collapsed).
    Concat(Vec<RegexAst>),
    /// Alternation (`e1|e2|...`; single-element sequences are collapsed).
    Alt(Vec<RegexAst>),
    /// Zero or more repetitions (`x*`).
    Star(Box<RegexAst>),
    /// One or more repetitions (`x+`).
    Plus(Box<RegexAst>),
    /// Zero or one (`x?`).
    Opt(Box<RegexAst>),
    /// Bounded repetition (`x{m}` or `x{m,n}`; unbounded upper limit is
    /// stored as `None` for `x{m,}`).
    Repeat {
        /// Minimum number of repetitions.
        min: usize,
        /// Maximum number of repetitions, or `None` for unbounded.
        max: Option<usize>,
        /// The repeated expression.
        body: Box<RegexAst>,
    },
}

/// Parses a regular expression pattern into a [`RegexAst`].
///
/// An empty pattern is accepted (it matches only the empty string).
pub fn parse_pattern(pattern: &str) -> Result<RegexAst> {
    let mut parser = Parser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let ast = parser.parse_alt()?;
    if parser.pos < parser.chars.len() {
        bail!(
            "regex syntax error at position {}: unexpected '{}'",
            parser.pos,
            parser.chars[parser.pos]
        );
    }
    Ok(ast)
}

/// Recursive-descent parser for the supported regex subset.
struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    /// Alt := Concat ('|' Concat)*
    fn parse_alt(&mut self) -> Result<RegexAst> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.advance();
            branches.push(self.parse_concat()?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            RegexAst::Alt(branches)
        })
    }

    /// Concat := Rep+ (implicit concatenation)
    fn parse_concat(&mut self) -> Result<RegexAst> {
        let mut parts = Vec::new();
        loop {
            if self.at_end_of_expression() {
                break;
            }
            let rep = self.parse_rep()?;
            // Single-char concatenations are collapsed by the NFA builder;
            // keep them explicit here for clarity.
            parts.push(rep);
        }
        Ok(if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            RegexAst::Concat(parts)
        })
    }

    /// Whether the parser is at a position where an expression ends: end of
    /// input or a regex meta character that closes the current scope.
    fn at_end_of_expression(&self) -> bool {
        matches!(self.peek(), None | Some('|') | Some(')'))
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn advance(&mut self) {
        self.pos += 1;
    }

    /// Rep := Atom Postfix*  (at most one repetition operator is applied,
    /// matching the subset needed by grammar token patterns).
    fn parse_rep(&mut self) -> Result<RegexAst> {
        let atom = self.parse_atom()?;
        match self.peek() {
            None => Ok(atom),
            Some('*') => {
                self.advance();
                Ok(RegexAst::Star(Box::new(atom)))
            }
            Some('+') => {
                self.advance();
                Ok(RegexAst::Plus(Box::new(atom)))
            }
            Some('?') => {
                self.advance();
                Ok(RegexAst::Opt(Box::new(atom)))
            }
            Some('{') => {
                let (min, max) = self.parse_repetition_limits()?;
                Ok(RegexAst::Repeat {
                    min,
                    max,
                    body: Box::new(atom),
                })
            }
            _ => Ok(atom),
        }
    }

    /// Parses the `{m}` / `{m,n}` / `{m,}` limits of a repetition (the
    /// opening brace is consumed here).
    fn parse_repetition_limits(&mut self) -> Result<(usize, Option<usize>)> {
        debug_assert_eq!(self.peek(), Some('{'));
        self.advance();
        let min = self.parse_number()?;
        let max = if self.peek() == Some(',') {
            self.advance();
            match self.peek() {
                Some(c) if c.is_ascii_digit() => Some(self.parse_number()?),
                _ => None, // `{m,}` — unbounded upper limit
            }
        } else {
            Some(min)
        };
        if self.peek() != Some('}') {
            bail!("regex syntax error: unclosed repetition");
        }
        self.advance();
        Ok((min, max))
    }

    fn parse_number(&mut self) -> Result<usize> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.advance();
        }
        if self.pos == start {
            bail!("regex syntax error: expected number in repetition");
        }
        Ok(self.chars[start..self.pos]
            .iter()
            .collect::<String>()
            .parse()?)
    }

    /// Atom := '(' Regex ')' | '[' Class ']' | '.' | '\' Escape | char
    fn parse_atom(&mut self) -> Result<RegexAst> {
        match self.peek() {
            Some('(') => {
                self.advance();
                let inner = self.parse_alt()?;
                if self.peek() != Some(')') {
                    bail!("regex syntax error: unclosed '(' group");
                }
                self.advance();
                Ok(inner)
            }
            Some('[') => self.parse_char_class(),
            Some('.') => {
                self.advance();
                Ok(RegexAst::Dot)
            }
            Some('\\') => {
                self.advance();
                Ok(RegexAst::CharSet(self.parse_escape_ranges()))
            }
            Some('*') | Some('+') | Some('?') => {
                bail!("regex syntax error: repetition operator at the start of an expression")
            }
            None => bail!("regex syntax error: unexpected end of pattern"),
            Some(_) => {
                let c = self.chars[self.pos];
                self.advance();
                Ok(RegexAst::CharSet(vec![(c, c)]))
            }
        }
    }

    /// Parses `[...]` or `[^...]`, resolving negation and class differences
    /// (`[\s--\n\r]`: whitespace minus newline and carriage return) into
    /// positive ranges.
    fn parse_char_class(&mut self) -> Result<RegexAst> {
        debug_assert_eq!(self.peek(), Some('['));
        self.advance();
        let negated = if self.peek() == Some('^') {
            self.advance();
            true
        } else {
            false
        };

        // Accumulate the class content: members are unioned, unless a
        // `--` difference operator precedes them.
        let mut acc: Vec<(char, char)> = vec![];
        let mut pending_subtraction = false;
        loop {
            let member = match self.peek() {
                None => bail!("regex syntax error: unclosed '[' character class"),
                Some(']') if !acc.is_empty() || negated => {
                    // A leading ']' is a literal; only close when at least
                    // one member was parsed (or the class is negated).
                    self.advance();
                    break;
                }
                Some('\\') => {
                    self.advance();
                    let mut m = self.parse_escape_ranges();
                    super::classes::normalize_ranges(&mut m);
                    m
                }
                _ => {
                    let start = self.chars[self.pos];
                    self.advance();
                    if self.peek() == Some('-')
                        && self.pos + 1 < self.chars.len()
                        && self.chars[self.pos + 1] != ']'
                        && self.chars[self.pos + 1] != '-'
                    {
                        // Range: `a-z`
                        self.advance();
                        let end = self.chars[self.pos];
                        self.advance();
                        if start > end {
                            bail!("regex syntax error: invalid range {start}-{end}");
                        }
                        vec![(start, end)]
                    } else {
                        vec![(start, start)]
                    }
                }
            };

            if pending_subtraction {
                // All members after a `--` are subtracted (scnr2 semantics:
                // `[\s--\n\r]` means whitespace minus newline and CR).
                acc = super::classes::subtract_char_ranges(&acc, &member);
            } else {
                acc.extend(member);
            }

            // Difference operator between class members.
            if self.peek() == Some('-')
                && self.pos + 1 < self.chars.len()
                && self.chars[self.pos + 1] == '-'
            {
                self.advance();
                self.advance();
                super::classes::normalize_ranges(&mut acc);
                pending_subtraction = true;
            }
        }

        let ast = if negated {
            super::classes::normalize_ranges(&mut acc);
            RegexAst::CharSet(complement_ranges(&acc))
        } else {
            super::classes::normalize_ranges(&mut acc);
            RegexAst::CharSet(acc)
        };
        Ok(ast)
    }

    /// Parses an escape sequence (the leading `\` is already consumed) and
    /// returns the matching character ranges.
    fn parse_escape_ranges(&mut self) -> Vec<(char, char)> {
        let c = match self.peek() {
            Some(c) => {
                self.advance();
                c
            }
            None => return vec![('\\', '\\')],
        };
        let ranges: Vec<(char, char)> = match c {
            'd' => vec![('0', '9')],
            'D' => complement_ranges(&[('0', '9')]),
            'w' => vec![('A', 'Z'), ('a', 'z'), ('0', '9'), ('_', '_')],
            'W' => complement_ranges(&[('A', 'Z'), ('a', 'z'), ('0', '9'), ('_', '_')]),
            // ASCII whitespace; the auto WHITESPACE terminal (Unicode
            // whitespace) is special-cased by the scanner compiler.
            's' => vec![('\u{0009}', '\u{000D}'), (' ', ' ')],
            'S' => complement_ranges(&[('\u{0009}', '\u{000D}'), (' ', ' ')]),
            'n' => vec![('\n', '\n')],
            'r' => vec![('\r', '\r')],
            't' => vec![('\t', '\t')],
            'f' => vec![(('\u{000C}'), '\u{000C}')],
            'v' => vec![('\u{000B}', '\u{000B}')],
            // Any other escaped character is the literal character.
            _ => vec![(c, c)],
        };
        ranges
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_single_char() {
        assert_eq!(
            parse_pattern("a").unwrap(),
            RegexAst::CharSet(vec![('a', 'a')])
        );
    }

    #[test]
    fn test_parse_concat() {
        let ast = parse_pattern("abc").unwrap();
        assert_eq!(
            ast,
            RegexAst::Concat(vec![
                RegexAst::CharSet(vec![('a', 'a')]),
                RegexAst::CharSet(vec![('b', 'b')]),
                RegexAst::CharSet(vec![('c', 'c')]),
            ])
        );
    }

    #[test]
    fn test_parse_alt() {
        assert_eq!(
            parse_pattern("a|b").unwrap(),
            RegexAst::Alt(vec![
                RegexAst::CharSet(vec![('a', 'a')]),
                RegexAst::CharSet(vec![('b', 'b')]),
            ])
        );
        // Precedence: `ab|cd` = (ab)|(cd), not a|(bc)|d.
        let ast = parse_pattern("ab|cd").unwrap();
        assert_eq!(
            ast,
            RegexAst::Alt(vec![
                RegexAst::Concat(vec![
                    RegexAst::CharSet(vec![('a', 'a')]),
                    RegexAst::CharSet(vec![('b', 'b')]),
                ]),
                RegexAst::Concat(vec![
                    RegexAst::CharSet(vec![('c', 'c')]),
                    RegexAst::CharSet(vec![('d', 'd')]),
                ]),
            ])
        );
    }

    #[test]
    fn test_parse_escapes_and_repetition() {
        // \d+ -> one or more digits.
        assert_eq!(
            parse_pattern("\\d+").unwrap(),
            RegexAst::Plus(Box::new(RegexAst::CharSet(vec![('0', '9')])))
        );
        // .* -> zero or more dots.
        assert_eq!(
            parse_pattern(".*").unwrap(),
            RegexAst::Star(Box::new(RegexAst::Dot))
        );
        // (a|b)+ -> grouped alternation with one-or-more.
        assert_eq!(
            parse_pattern("(a|b)+").unwrap(),
            RegexAst::Plus(Box::new(RegexAst::Alt(vec![
                RegexAst::CharSet(vec![('a', 'a')]),
                RegexAst::CharSet(vec![('b', 'b')]),
            ])))
        );
        // (ab){2,4} -> bounded repetition.
        assert_eq!(
            parse_pattern("(ab){2,4}").unwrap(),
            RegexAst::Repeat {
                min: 2,
                max: Some(4),
                body: Box::new(RegexAst::Concat(vec![
                    RegexAst::CharSet(vec![('a', 'a')]),
                    RegexAst::CharSet(vec![('b', 'b')]),
                ])),
            }
        );
    }

    #[test]
    fn test_parse_char_class() {
        // [a-z]
        assert_eq!(
            parse_pattern("[a-z]").unwrap(),
            RegexAst::CharSet(vec![('a', 'z')])
        );
        // [0-9A-Za-z_]
        assert_eq!(
            parse_pattern("[0-9A-Za-z_]").unwrap(),
            RegexAst::CharSet(vec![('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')])
        );
        // [^...] resolves to the complement over valid chars.
        let ast = parse_pattern("[^a]").unwrap();
        match ast {
            RegexAst::CharSet(ranges) => {
                assert_eq!(ranges.len(), 3);
                assert_eq!(ranges[0], (char::from_u32(0).unwrap(), codepoint(96)));
                assert_eq!(ranges[1], (codepoint(98), codepoint(0xD7FF)));
                assert_eq!(ranges[2], (codepoint(0xE000), char::MAX));
            }
            other => panic!("expected CharSet, got {other:?}"),
        }
        // Literal '-' at the edges of a class.
        assert_eq!(
            parse_pattern("[-]").unwrap(),
            RegexAst::CharSet(vec![('-', '-')])
        );
    }

    #[test]
    fn test_parse_class_difference() {
        // [\s--\n\r]: whitespace characters minus newline and carriage
        // return (\s = tab, LF, VT, FF, CR plus space).
        let ast = parse_pattern(r"[\s--\n\r]").unwrap();
        match ast {
            RegexAst::CharSet(ranges) => {
                assert_eq!(
                    ranges,
                    vec![('\t', '\t'), ('\u{000B}', '\u{000C}'), (' ', ' ')]
                );
            }
            other => panic!("expected CharSet, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_errors() {
        assert!(parse_pattern("(").is_err());
        assert!(parse_pattern("[a").is_err());
        assert!(parse_pattern("*abc").is_err());
        assert!(parse_pattern("").is_ok()); // empty pattern is legal
                                            // Invalid range: start > end.
        let err = parse_pattern("[z-a]").unwrap_err();
        assert!(err.to_string().contains("invalid range"), "{err}");
    }
}
