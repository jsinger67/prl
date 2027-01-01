//! The LL(k) parser core.
//!
//! [`LLKParser`] is a predictive parser (PDA) driven by the baked-in
//! lookahead DFAs and production tables of a generated parser:
//!
//! - The parser stack holds [`ParseType`] entries: non-terminals to
//!   predict (`N`), terminals to match (`T`), and production markers (`E`).
//! - Predicting a non-terminal runs its lookahead DFA over the token
//!   stream and pushes the chosen production's (reversed) right-hand side.
//! - Completing a production (marker `E` on top of the stack) collects the
//!   matched children from the parse tree stack and calls the user's
//!   semantic action.
//!
//! The parse tree is built in parallel: [`TreeBuilder`]
//! opens a node per production and appends tokens (including skipped ones)
//! as they are matched, which yields a lossless tree.
//!
//! Error recovery is not implemented yet; the parser fails with the first
//! syntax or prediction error.

use crate::errors::{ParserError, Result, SyntaxError};
use crate::stream::TokenStream;
use crate::token::{TerminalIndex, Token, EOI};
use crate::tree::TreeBuilder;

pub use lookahead_dfa::{LookaheadDFA, ProductionIndex};

pub mod lookahead_dfa;

/// Index of a non-terminal within the baked-in tables of a generated
/// parser (lookahead DFAs, non-terminal names, production left-hand sides).
pub type NonTerminalIndex = u16;

/// A symbol on the parser stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseType {
    /// A non-terminal: predict and expand it.
    N(NonTerminalIndex),
    /// A terminal: match it against the input.
    T(TerminalIndex),
    /// The marker of the production being expanded (production index).
    E(ProductionIndex),
}

/// An entry of the parse tree stack, used as semantic action children.
#[derive(Debug, Clone)]
pub enum ParseTreeType<'t> {
    /// A matched terminal token.
    T(Token<'t>),
    /// A completed non-terminal production, by name.
    N(&'static str),
}

/// A production of the baked-in grammar table.
#[derive(Debug, Clone, Copy)]
pub struct Production {
    /// The left-hand side non-terminal.
    pub lhs: NonTerminalIndex,
    /// The right-hand side symbols, *reversed*: pushing them in order puts
    /// the first symbol on top of the parser stack.
    pub production: &'static [ParseType],
    /// Whether this production has push semantics (flattened repetition).
    /// Such productions accumulate list items instead of nesting, and do
    /// not count towards the maximum parsing depth.
    pub is_push_production: bool,
}

/// The semantic actions of a generated parser.
///
/// The generated code implements this trait; the parser calls it when a
/// production completes, with the matched children in right-hand side
/// order.
pub trait UserActionsTrait<'t> {
    /// Called when production `prod_num` completes.
    fn call_semantic_action_for_production_number(
        &mut self,
        prod_num: ProductionIndex,
        children: &[ParseTreeType<'t>],
    ) -> Result<()>;

    /// Called for comment tokens (which are skipped by the parser).
    /// The default implementation does nothing.
    fn on_comment(&mut self, _token: Token<'t>) {}

    /// Called for every syntax error while error recovery is enabled (see the
    /// recovery toggle of the respective engine — `LRParser::with_recovery` /
    /// the LL parser's equivalent). Errors arrive in source order, already
    /// capped and deduplicated by the parser; the first one is also the `Err`
    /// value `parse` returns. The default implementation does nothing, so
    /// consumers that leave recovery off see exactly the old behavior.
    fn on_syntax_error(&mut self, _error: SyntaxError) {}
}

/// The LL(k) parser.
///
/// A parser instance is normally created per parse run by the generated
/// parser code, with the baked-in tables of the grammar. The lifetime `'t`
/// refers to the scanned text of the token stream it parses.
pub struct LLKParser<'t> {
    /// Index of the grammar's start symbol.
    start_symbol: NonTerminalIndex,
    /// Lookahead DFAs, one per non-terminal.
    lookahead_automata: &'static [LookaheadDFA],
    /// Productions; right-hand sides are stored reversed.
    productions: &'static [Production],
    /// Terminal names, indexed by terminal index.
    terminal_names: &'static [&'static str],
    /// Non-terminal names, indexed by non-terminal index.
    non_terminal_names: &'static [&'static str],
    /// The parser stack; the top of the stack is the last element.
    parser_stack: Vec<ParseType>,
    /// The parse tree stack; its last entries are the semantic action
    /// children of the production being completed.
    parse_tree_stack: Vec<ParseTreeType<'t>>,
    /// Scratch buffer holding the children passed to a semantic action.
    /// Reused across production completions (cleared before each call), so
    /// completing a production does not allocate.
    children_buf: Vec<ParseTreeType<'t>>,
    /// Current production nesting depth.
    production_depth: usize,
    /// Optional maximum parsing depth (guards against grammar cycles).
    max_parsing_depth: Option<usize>,
    /// The tree builder.
    tree_builder: TreeBuilder,
}

impl<'t> LLKParser<'t> {
    /// Creates a parser for the baked-in grammar tables.
    ///
    /// `max_parsing_depth` optionally limits the production nesting depth;
    /// exceeding it aborts the parse (a likely sign of a cyclic grammar).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        start_symbol: NonTerminalIndex,
        lookahead_automata: &'static [LookaheadDFA],
        productions: &'static [Production],
        terminal_names: &'static [&'static str],
        non_terminal_names: &'static [&'static str],
        max_parsing_depth: Option<usize>,
    ) -> Self {
        Self {
            start_symbol,
            lookahead_automata,
            productions,
            terminal_names,
            non_terminal_names,
            parser_stack: Vec::new(),
            parse_tree_stack: Vec::new(),
            children_buf: Vec::new(),
            production_depth: 0,
            max_parsing_depth,
            tree_builder: {
                let mut builder =
                    TreeBuilder::new(terminal_names.iter().map(|s| (*s).to_string()).collect());
                builder.set_non_terminal_names(
                    non_terminal_names
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect(),
                );
                builder
            },
        }
    }

    /// Predicts and pushes the production for `prod_num`.
    fn push_production(&mut self, prod_num: ProductionIndex) -> Result<()> {
        let production = &self.productions[prod_num as usize];
        self.parser_stack.push(ParseType::E(prod_num));
        // The right-hand side is stored reversed; pushing it in order puts
        // the first symbol on top of the parser stack.
        self.parser_stack.extend_from_slice(production.production);
        // Open the production node in the tree and reserve the entry on the
        // parse tree stack (its children are appended while matching).
        let lhs = production.lhs;
        self.tree_builder.open_non_terminal(lhs);
        self.parse_tree_stack
            .push(ParseTreeType::N(self.non_terminal_names[lhs as usize]));
        // Push-semantics productions (flattened repetitions) do not nest,
        // so they do not count towards the maximum parsing depth.
        if !production.is_push_production {
            self.production_depth += 1;
        }
        if let Some(max_depth) = self.max_parsing_depth {
            if self.production_depth > max_depth {
                return Err(ParserError::MaxParsingDepthExceeded {
                    depth: self.production_depth,
                });
            }
        }
        Ok(())
    }

    /// Completes production `prod_num`: calls the semantic action with the
    /// matched children and closes the tree node.
    fn process_item_stack(
        &mut self,
        prod_num: ProductionIndex,
        user_actions: &mut dyn UserActionsTrait<'t>,
    ) -> Result<()> {
        let l = self.productions[prod_num as usize].production.len();
        // The last l entries of the parse tree stack are the children of
        // this production, in right-hand side order. They move into the
        // reusable scratch buffer instead of a freshly allocated one:
        // completions happen once per token on average, and the buffer is
        // cleared (not dropped) between productions.
        for _ in 0..l {
            if let Some(child) = self.parse_tree_stack.pop() {
                self.children_buf.push(child);
            }
        }
        // Popping collected the children top-first; the semantic action
        // expects right-hand side order.
        self.children_buf.reverse();
        user_actions.call_semantic_action_for_production_number(prod_num, &self.children_buf)?;
        self.children_buf.clear();
        self.tree_builder.close_non_terminal();
        Ok(())
    }

    /// Predicts the production for the non-terminal by evaluating its
    /// lookahead DFA.
    fn predict_production(
        &self,
        non_terminal: NonTerminalIndex,
        stream: &mut TokenStream<'_>,
    ) -> Result<ProductionIndex> {
        self.lookahead_automata[non_terminal as usize]
            .eval(stream, self.non_terminal_names[non_terminal as usize])
    }

    /// Attaches the leading skip tokens of the stream (whitespace,
    /// comments) to the tree and reports comments to the user actions.
    fn handle_additional_tokens(
        &mut self,
        stream: &mut TokenStream<'t>,
        user_actions: &mut dyn UserActionsTrait<'t>,
    ) -> Result<()> {
        let skips = stream.take_skip_tokens().map_err(ParserError::LexerError)?;
        for token in skips {
            let is_comment = token.kind == crate::token::LINE_COMMENT
                || token.kind == crate::token::BLOCK_COMMENT;
            self.tree_builder.add_token(&token);
            if is_comment {
                user_actions.on_comment(token);
            }
        }
        Ok(())
    }

    /// Whether the parse is complete: the stack is empty or holds only the
    /// end-of-input terminal.
    fn input_accepted(&self) -> bool {
        matches!(self.parser_stack[..], [] | [ParseType::T(EOI)])
    }

    /// Builds the syntax error for a terminal mismatch.
    fn token_mismatch_error(
        &self,
        expected: TerminalIndex,
        token: &Token<'t>,
    ) -> ParserError<'static> {
        let expected_name = self
            .terminal_names
            .get(expected as usize)
            .copied()
            .unwrap_or("<unknown>");
        ParserError::SyntaxError(SyntaxError {
            message: format!(
                "Syntax error: expected {}, found {}",
                expected_name,
                token.kind_name(self.terminal_names)
            ),
            location: token.location.clone(),
            token: Some(token.text.to_string()),
        })
    }

    /// Parses the input and returns the parse tree.
    ///
    /// The token stream's lookahead limit must cover the baked-in DFAs' k;
    /// a mismatch is reported as a data error. The parser fails with the
    /// first syntax or prediction error (no error recovery yet).
    pub fn parse(
        &mut self,
        mut stream: TokenStream<'t>,
        user_actions: &mut dyn UserActionsTrait<'t>,
    ) -> Result<crate::tree::Tree> {
        // Predict and push the start production.
        let prod_num = self.predict_production(self.start_symbol, &mut stream)?;
        self.push_production(prod_num)?;

        while !self.input_accepted() {
            let entry = *self
                .parser_stack
                .last()
                .ok_or_else(|| ParserError::DataError("Parser stack empty".to_string()))?;
            match entry {
                ParseType::T(t) => {
                    // Peek the terminal kind without cloning the token; the
                    // full token is only fetched when the match fails, to
                    // build the error message.
                    let kind = stream
                        .lookahead_token_type(0)
                        .map_err(ParserError::LexerError)?;
                    if kind == t {
                        // Attach the skip tokens before this token to the tree.
                        self.handle_additional_tokens(&mut stream, user_actions)?;
                        let token = stream.consume().map_err(ParserError::LexerError)?;
                        self.parser_stack.pop();
                        self.tree_builder.add_token(&token);
                        self.parse_tree_stack.push(ParseTreeType::T(token));
                    } else {
                        let token = stream.lookahead(0).map_err(ParserError::LexerError)?;
                        return Err(self.token_mismatch_error(t, &token));
                    }
                }
                ParseType::N(n) => {
                    let prod_num = self.predict_production(n, &mut stream)?;
                    self.parser_stack.pop();
                    self.push_production(prod_num)?;
                }
                ParseType::E(p) => {
                    if !self.productions[p as usize].is_push_production {
                        self.production_depth -= 1;
                    }
                    self.parser_stack.pop();
                    self.process_item_stack(p, user_actions)?;
                }
            }
        }

        // Attach trailing skip tokens, then check that the input is consumed.
        self.handle_additional_tokens(&mut stream, user_actions)?;
        if !stream.all_input_consumed() {
            let description = stream
                .lookahead(0)
                .map(|token| format!("{:?}", token))
                .unwrap_or_else(|_| "<unreachable>".to_string());
            return Err(ParserError::UnprocessedInput { token: description });
        }
        // Close the root node and return the tree.
        self.tree_builder.close_non_terminal();
        Ok(self.tree_builder.build())
    }
}

#[cfg(test)]
mod tests {
    use super::lookahead_dfa::Trans;
    use super::*;
    use crate::errors::Result;
    use crate::location::FileName;
    use crate::scanner::{ScannerDfa, ScannerSwitch, DEAD_STATE};

    const MAX: u32 = DEAD_STATE;
    static NO_SWITCHES: &[ScannerSwitch] = &[];
    static NO_SKIPS: &[TerminalIndex] = &[];

    // Baked-in tables for the mini grammar:
    //
    //     S: E;
    //     E: Id "+" Num | Num;
    //
    // Terminals: 2 = WHITESPACE (skip), 3 = LINE_COMMENT (skip),
    // 5 = Id, 6 = Num, 7 = '+', 8 = Error.
    // Non-terminals: 0 = S, 1 = E.
    // Productions, right-hand sides *reversed*:
    //   0: S: E          -> [N(1)]
    //   1: E: Id "+" Num -> [T(6), T(7), T(5)]
    //   2: E: Num        -> [T(6)]

    /// Character classes: 0 = lowercase, 1 = digit, 2 = space, 3 = '+',
    /// 4 = any other char, 5 = '#'.
    fn classify(c: char) -> u32 {
        if c.is_ascii_lowercase() {
            0
        } else if c.is_ascii_digit() {
            1
        } else if c == ' ' {
            2
        } else if c == '+' {
            3
        } else if c == '#' {
            5
        } else {
            4
        }
    }

    /// Scanner states: 0 = start, 1 = Id, 2 = Num, 3 = whitespace,
    /// 4 = '+', 5 = Error, 6 = comment ('#').
    static DFA: ScannerDfa = ScannerDfa {
        num_classes: 6,
        transitions: &[
            1, 2, 3, 4, 5, 6, // 0: start
            1, MAX, MAX, MAX, MAX, MAX, // 1: Id
            MAX, 2, MAX, MAX, MAX, MAX, // 2: Num
            MAX, MAX, 3, MAX, MAX, MAX, // 3: whitespace
            MAX, MAX, MAX, MAX, MAX, MAX, // 4: '+'
            MAX, MAX, MAX, MAX, MAX, MAX, // 5: Error
            MAX, MAX, MAX, MAX, MAX, MAX, // 6: comment
        ],
        accept: &[-1, 5, 6, 2, 7, 8, 3],
    };

    static DFAS: &[ScannerDfa] = &[DFA];
    static SWITCHES: &[&[ScannerSwitch]] = &[NO_SWITCHES];
    static SKIPS: &[&[TerminalIndex]] = &[NO_SKIPS];

    /// Lookahead DFAs: S has a single production (prod0 shortcut), E
    /// decides between the two productions on the first token.
    static LOOKAHEAD_AUTOMATA: &[LookaheadDFA] = &[
        LookaheadDFA {
            prod0: 0,
            transitions: &[],
            k: 0,
        },
        LookaheadDFA {
            prod0: -1,
            transitions: &[Trans(0, 5, 1, 1), Trans(0, 6, 2, 2)],
            k: 1,
        },
    ];

    static PRODUCTIONS: &[Production] = &[
        Production {
            lhs: 0,
            production: &[ParseType::N(1)],
            is_push_production: false,
        },
        Production {
            lhs: 1,
            production: &[ParseType::T(6), ParseType::T(7), ParseType::T(5)],
            is_push_production: false,
        },
        Production {
            lhs: 1,
            production: &[ParseType::T(6)],
            is_push_production: false,
        },
    ];

    static TERMINAL_NAMES: &[&str] = &[
        "EOI",
        "NEW_LINE",
        "WHITESPACE",
        "LINE_COMMENT",
        "BLOCK_COMMENT",
        "Id",
        "Num",
        "PLUS",
        "Error",
    ];
    static NON_TERMINAL_NAMES: &[&str] = &["S", "E"];

    /// Test semantic actions: record production completions and children.
    #[derive(Debug)]
    struct Actions {
        /// Production numbers in completion order.
        completed: Vec<ProductionIndex>,
        /// Children per completed production, as strings ("N:Name" for
        /// non-terminals, the token text for terminals).
        children: Vec<Vec<String>>,
        /// Comment tokens reported via on_comment.
        comments: Vec<String>,
    }

    impl Actions {
        fn new() -> Self {
            Self {
                completed: Vec::new(),
                children: Vec::new(),
                comments: Vec::new(),
            }
        }
    }

    impl<'t> UserActionsTrait<'t> for Actions {
        fn call_semantic_action_for_production_number(
            &mut self,
            prod_num: ProductionIndex,
            children: &[ParseTreeType<'t>],
        ) -> Result<()> {
            self.completed.push(prod_num);
            self.children.push(
                children
                    .iter()
                    .map(|child| match child {
                        ParseTreeType::T(token) => token.text.to_string(),
                        ParseTreeType::N(name) => format!("N:{}", name),
                    })
                    .collect(),
            );
            Ok(())
        }

        fn on_comment(&mut self, token: Token<'t>) {
            self.comments.push(token.text.to_string());
        }
    }

    fn parser(max_parsing_depth: Option<usize>) -> LLKParser<'static> {
        LLKParser::new(
            0, // start symbol S
            LOOKAHEAD_AUTOMATA,
            PRODUCTIONS,
            TERMINAL_NAMES,
            NON_TERMINAL_NAMES,
            max_parsing_depth,
        )
    }

    fn stream_of<'t>(input: &'t str) -> TokenStream<'t> {
        TokenStream::new(
            input,
            FileName::from("test.par"),
            DFAS,
            SWITCHES,
            SKIPS,
            classify,
            2,
        )
    }

    fn run(input: &str) -> Result<(crate::tree::Tree, Actions)> {
        let mut parser = parser(None);
        let mut actions = Actions::new();
        let tree = parser.parse(stream_of(input), &mut actions)?;
        Ok((tree, actions))
    }

    #[test]
    fn test_parse_id_plus_num() {
        let (tree, actions) = run("ab + 22").unwrap();
        // Completion order: E (production 1), then S (production 0).
        assert_eq!(actions.completed, vec![1, 0]);
        // Children of production 1 in right-hand side order.
        assert_eq!(actions.children[0], vec!["ab", "+", "22"]);
        // Children of production 0: the completed E non-terminal.
        assert_eq!(actions.children[1], vec!["N:E"]);
        // Tree shape: root -> S -> E -> [Id, '+', Num].
        let rendered = tree.render();
        assert!(rendered.contains("Id"), "{}", rendered);
        assert!(rendered.contains("PLUS"), "{}", rendered);
        assert!(rendered.contains("Num"), "{}", rendered);
    }

    #[test]
    fn test_parse_num_only() {
        let (_, actions) = run("7").unwrap();
        assert_eq!(actions.completed, vec![2, 0]);
        assert_eq!(actions.children[0], vec!["7"]);
    }

    #[test]
    fn test_skip_tokens_in_tree() {
        let (tree, actions) = run("ab + 22 ").unwrap();
        assert_eq!(actions.comments, Vec::<String>::new());
        // The tree contains Skip leaves for the three whitespace tokens.
        let skip_count = tree
            .nodes
            .iter()
            .filter(|node| node.kind == crate::tree::NodeKind::Skip)
            .count();
        assert_eq!(skip_count, 3, "{}", tree.render());
    }

    #[test]
    fn test_comments_reported() {
        let (_, actions) = run("ab # + 22").unwrap();
        assert_eq!(actions.comments, vec!["#".to_string()]);
    }

    #[test]
    fn test_syntax_error_mismatch() {
        // Production 1 expects '+' after the Id; the input has a Num.
        let err = run("ab 22").unwrap_err();
        assert!(
            matches!(err, crate::errors::ParserError::SyntaxError(_)),
            "{:?}",
            err
        );
    }

    #[test]
    fn test_prediction_error() {
        // '@' scans as the Error terminal, for which E has no transition.
        let err = run("@").unwrap_err();
        assert!(
            matches!(err, crate::errors::ParserError::LookaheadError { .. }),
            "{:?}",
            err
        );
    }

    #[test]
    fn test_unprocessed_input() {
        // "7 + 3" parses as E: Num, but '+' and '3' remain.
        let err = run("7 + 3").unwrap_err();
        assert!(
            matches!(err, crate::errors::ParserError::UnprocessedInput { .. }),
            "{:?}",
            err
        );
    }

    #[test]
    fn test_max_parsing_depth() {
        let mut parser = parser(Some(0));
        let mut actions = Actions::new();
        let err = parser.parse(stream_of("7"), &mut actions).unwrap_err();
        assert!(matches!(
            err,
            crate::errors::ParserError::MaxParsingDepthExceeded { depth: 1 }
        ));
    }
}
