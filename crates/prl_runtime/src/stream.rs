//! Lookahead buffer over the token scanner.
//!
//! [`TokenStream`] keeps a buffer of at least `k` non-skip tokens in front
//! of the parser, so the LL(k) parser can look ahead over the input. The
//! buffer holds skip tokens (whitespace, comments) as well; they are not
//! counted towards the lookahead limit and can be drained with
//! [`TokenStream::take_skip_tokens`] for a lossless parse tree.
//!
//! When the input is exhausted, the stream pads the buffer with end-of-input
//! tokens, so lookahead queries always see a full window of `k` tokens.

use std::collections::VecDeque;

use crate::errors::LexerError;
use crate::scanner::Scanner;
use crate::token::{TerminalIndex, Token, EOI};

/// A lookahead buffer over the token scanner.
///
/// The lifetime parameter `'t` refers to the scanned text.
pub struct TokenStream<'t> {
    /// The scanner producing tokens.
    scanner: Scanner<'t>,
    /// Buffered tokens, including skip tokens and EOI padding.
    buffer: VecDeque<Token<'t>>,
    /// Number of non-skip tokens currently in the buffer. Maintained
    /// incrementally as tokens enter and leave the buffer, so [`fill`] does
    /// not have to rescan the whole buffer on every iteration.
    non_skip: usize,
    /// Lookahead limit.
    k: usize,
}

impl<'t> TokenStream<'t> {
    /// Creates a token stream for the given input.
    ///
    /// `k` is the lookahead limit; it is clamped to at least 1. See
    /// [`Scanner::new`] for the scanner arguments.
    pub fn new(
        input: &'t str,
        file_name: crate::location::FileName,
        dfas: &'static [crate::scanner::ScannerDfa],
        switches: &'static [&'static [crate::scanner::ScannerSwitch]],
        skip_tokens_by_state: &'static [&'static [TerminalIndex]],
        classify: fn(char) -> u32,
        k: usize,
    ) -> Self {
        Self {
            scanner: Scanner::new(
                input,
                file_name,
                dfas,
                switches,
                skip_tokens_by_state,
                classify,
            ),
            buffer: VecDeque::new(),
            non_skip: 0,
            k: k.max(1),
        }
    }

    /// The lookahead limit.
    pub fn k(&self) -> usize {
        self.k
    }

    /// The index of the currently active scanner state.
    pub fn current_scanner_index(&self) -> usize {
        self.scanner.current_state()
    }

    /// Fills the buffer until it holds at least `k` non-skip tokens.
    ///
    /// Skip tokens do not count towards the limit; end-of-input tokens do.
    fn fill(&mut self) -> Result<(), LexerError> {
        while self.non_skip < self.k {
            match self.scanner.next_token() {
                None => {
                    // End-of-input padding counts as a non-skip token.
                    self.buffer.push_back(self.scanner.eoi());
                    self.non_skip += 1;
                }
                Some(Err(error)) => return Err(error),
                Some(Ok(token)) => {
                    if !token.skip {
                        self.non_skip += 1;
                    }
                    self.buffer.push_back(token);
                }
            }
        }
        Ok(())
    }

    /// Returns the `n`-th non-skip token in the buffer (`n = 0` is the
    /// current token), filling the buffer first.
    pub fn lookahead(&mut self, n: usize) -> Result<Token<'t>, LexerError> {
        if n >= self.k {
            return Err(LexerError::LookaheadExceedsMaximum);
        }
        self.fill()?;
        let mut count = 0;
        for token in &self.buffer {
            if token.skip {
                continue;
            }
            if count == n {
                return Ok(token.clone());
            }
            count += 1;
        }
        Err(LexerError::LookaheadExceedsBufferLength)
    }

    /// Returns the terminal index of the `n`-th non-skip token in the
    /// buffer, filling the buffer first.
    ///
    /// Unlike [`TokenStream::lookahead`] this does not clone the token, so
    /// hot paths that only need the kind (terminal matching, lookahead DFA
    /// evaluation) do not pay for copying the token's location.
    pub fn lookahead_token_type(&mut self, n: usize) -> Result<TerminalIndex, LexerError> {
        if n >= self.k {
            return Err(LexerError::LookaheadExceedsMaximum);
        }
        self.fill()?;
        let mut count = 0;
        for token in &self.buffer {
            if token.skip {
                continue;
            }
            if count == n {
                return Ok(token.kind);
            }
            count += 1;
        }
        Err(LexerError::LookaheadExceedsBufferLength)
    }

    /// Removes and returns all leading skip tokens from the buffer.
    ///
    /// The buffer is filled first. The parser uses this to attach
    /// whitespace and comments to a lossless parse tree; skip tokens
    /// between user tokens stay in the buffer until they lead.
    pub fn take_skip_tokens(&mut self) -> Result<Vec<Token<'t>>, LexerError> {
        self.fill()?;
        let mut skips = Vec::new();
        while self.buffer.front().is_some_and(|token| token.skip) {
            skips.push(self.buffer.pop_front().expect("checked"));
        }
        Ok(skips)
    }

    /// Consumes the current token (the first non-skip token in the buffer).
    ///
    /// Leading skip tokens are dropped; capture them with
    /// [`TokenStream::take_skip_tokens`] before consuming, if needed.
    pub fn consume(&mut self) -> Result<Token<'t>, LexerError> {
        self.fill()?;
        while self.buffer.front().is_some_and(|token| token.skip) {
            self.buffer.pop_front();
        }
        let token = self
            .buffer
            .pop_front()
            .ok_or(LexerError::TokenBufferEmpty)?;
        if !token.skip {
            self.non_skip -= 1;
        }
        Ok(token)
    }

    /// Whether the first non-skip token in the buffer is the end-of-input
    /// token. Does not fill the buffer; call [`TokenStream::lookahead`]
    /// first if the buffer may be empty.
    pub fn all_input_consumed(&self) -> bool {
        match self.buffer.iter().find(|token| !token.skip) {
            None => true,
            Some(token) => token.kind == EOI,
        }
    }

    /// The terminal indices of the non-skip tokens in the buffer.
    /// Used for error diagnostics.
    pub fn token_types(&self) -> Vec<TerminalIndex> {
        self.buffer
            .iter()
            .filter(|token| !token.skip)
            .map(|token| token.kind)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::location::FileName;
    use crate::scanner::{ScannerDfa, ScannerSwitch, DEAD_STATE};

    const MAX: u32 = DEAD_STATE;
    static NO_SWITCHES: &[ScannerSwitch] = &[];
    static NO_SKIPS: &[TerminalIndex] = &[];

    /// Character classes: 0 = lowercase, 1 = space, 2 = any other char.
    fn classify(c: char) -> u32 {
        if c.is_ascii_lowercase() {
            0
        } else if c == ' ' {
            1
        } else {
            2
        }
    }

    /// Terminals: 2 = whitespace, 5 = Id, 10 = Error.
    static DFA: ScannerDfa = ScannerDfa {
        num_classes: 3,
        transitions: &[
            1, 3, 2, // 0: start
            1, MAX, MAX, // 1: Id
            MAX, MAX, MAX, // 2: Error
            MAX, 3, MAX, // 3: whitespace
        ],
        accept: &[-1, 5, 10, 2],
    };

    static DFAS: &[ScannerDfa] = &[DFA];
    static SWITCHES: &[&[ScannerSwitch]] = &[NO_SWITCHES];
    static SKIPS: &[&[TerminalIndex]] = &[NO_SKIPS];

    fn make_stream(input: &str, k: usize) -> TokenStream<'_> {
        TokenStream::new(
            input,
            FileName::from("test.par"),
            DFAS,
            SWITCHES,
            SKIPS,
            classify,
            k,
        )
    }

    #[test]
    fn test_lookahead_and_consume() {
        let mut stream = make_stream("ab cd", 2);
        // Buffer: Id "ab", Id "cd"; EOI pads only when needed.
        assert_eq!(stream.lookahead(0).unwrap().text, "ab");
        assert_eq!(stream.lookahead(1).unwrap().text, "cd");
        // Indices beyond k are rejected:
        assert_eq!(
            stream.lookahead(2),
            Err(LexerError::LookaheadExceedsMaximum)
        );
        assert_eq!(stream.consume().unwrap().text, "ab");
        assert_eq!(stream.lookahead(0).unwrap().text, "cd");
        assert_eq!(stream.consume().unwrap().text, "cd");
        // Only EOI padding is left:
        assert!(stream.all_input_consumed());
        assert_eq!(stream.consume().unwrap().kind, EOI);
    }

    #[test]
    fn test_take_skip_tokens() {
        let mut stream = make_stream(" ab", 2);
        // After filling: WS " ", Id "ab", EOI.
        let skips = stream.take_skip_tokens().unwrap();
        assert_eq!(skips.len(), 1);
        assert_eq!(skips[0].kind, 2);
        assert!(skips[0].skip);
        assert_eq!(stream.lookahead(0).unwrap().text, "ab");
        assert_eq!(stream.lookahead(1).unwrap().kind, EOI);
    }

    #[test]
    fn test_eoi_padding_fills_k() {
        let mut stream = make_stream("a", 3);
        // The single token is padded with EOI tokens up to k = 3.
        assert_eq!(stream.lookahead(0).unwrap().text, "a");
        assert_eq!(stream.lookahead(1).unwrap().kind, EOI);
        assert_eq!(stream.lookahead(2).unwrap().kind, EOI);
    }
}
