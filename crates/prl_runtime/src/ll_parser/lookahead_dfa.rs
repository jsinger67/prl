//! The runtime lookahead DFA: baked-in transition tables and prediction.
//!
//! The generator (the `prl` crate) computes one lookahead DFA per
//! non-terminal and bakes it into the generated parser sources as a sorted
//! list of [`Trans`] tuples. At parse time, [`LookaheadDFA::eval`] walks the
//! DFA over the lookahead tokens and returns the production number to
//! choose for the non-terminal.
//!
//! The evaluation tolerates incomplete tuples: if the DFA dead-ends before
//! an accepting state is reached, the production of the last accepting
//! state is returned instead (this happens when the maximum tuple length is
//! shorter than the DFA's k).

use crate::errors::ParserError;
use crate::stream::TokenStream;
use crate::token::TerminalIndex;

/// Index of a DFA state within the transitions of a [`LookaheadDFA`].
pub type StateIndex = u32;

/// Index of a production within the baked-in production table.
pub type ProductionIndex = u32;

/// A production number that may be invalid (used for non-accepting states).
pub type CompiledProductionIndex = i32;

/// Invalid production number; denotes a non-accepting state.
pub const INVALID_PROD: CompiledProductionIndex = -1;

/// A transition: "from-state -> terminal-index -> to-state -> production".
///
/// The production number is valid (not [`INVALID_PROD`]) if the to-state is
/// an accepting state.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub struct Trans {
    /// The from-state.
    pub from: StateIndex,
    /// The terminal that triggers the transition.
    pub terminal: TerminalIndex,
    /// The to-state.
    pub to: StateIndex,
    /// The production number, or [`INVALID_PROD`] if the to-state does not accept.
    pub prod_num: CompiledProductionIndex,
}

/// The lookahead DFA of one non-terminal.
///
/// The start state is by definition state 0. Generated parsers contain
/// exactly one LookaheadDFA per non-terminal, indexed by non-terminal index.
#[derive(Debug, Default, Clone, Eq, PartialEq)]
pub struct LookaheadDFA {
    /// The production number in the initial state 0. If the automaton has
    /// no transitions, this number is returned directly.
    pub prod0: CompiledProductionIndex,
    /// Transitions sorted first by from-state, then by terminal index.
    pub transitions: &'static [Trans],
    /// Maximum number of tokens needed to reach an accepting state.
    pub k: usize,
}

impl LookaheadDFA {
    /// Computes the production to choose for the non-terminal, by walking
    /// the DFA over the lookahead tokens of the stream (which are not
    /// consumed).
    ///
    /// `non_terminal_name` is only used for the error message.
    pub fn eval(
        &self,
        stream: &mut TokenStream<'_>,
        non_terminal_name: &str,
    ) -> crate::errors::Result<ProductionIndex> {
        if self.k > stream.k() {
            return Err(ParserError::DataError(
                "Lookahead size mismatch between token stream and Lookahead DFA".to_string(),
            ));
        }
        let mut state: StateIndex = 0;
        let mut prod_num: CompiledProductionIndex = self.prod0;
        // The production of the last accepting state, used when the DFA
        // dead-ends after accepting (incomplete tuples).
        let mut last_prod_num = if prod_num > INVALID_PROD {
            Some(prod_num)
        } else {
            None
        };
        for i in 0..self.k {
            let token_type = stream
                .lookahead_token_type(i)
                .map_err(ParserError::LexerError)?;
            // Follow transitions from the current state. The transitions are
            // sorted, so the search stops once past the from-state.
            let mut any_matching_found = false;
            for t in self.transitions.iter() {
                if t.from != state {
                    if any_matching_found {
                        // Past the transitions of the from-state; stop.
                        break;
                    } else {
                        continue;
                    }
                }
                any_matching_found = true;
                if t.terminal == token_type {
                    state = t.to;
                    prod_num = t.prod_num;
                    if prod_num > INVALID_PROD {
                        last_prod_num = Some(prod_num);
                    }
                    break;
                }
                if t.terminal > token_type {
                    break;
                }
                // t.terminal < token_type: try the next transition.
            }
        }
        if prod_num > INVALID_PROD {
            Ok(prod_num as ProductionIndex)
        } else if let Some(prod_num) = last_prod_num {
            Ok(prod_num as ProductionIndex)
        } else {
            Err(ParserError::LookaheadError {
                non_terminal: non_terminal_name.to_string(),
                lookahead: stream.token_types(),
            })
        }
    }
}
