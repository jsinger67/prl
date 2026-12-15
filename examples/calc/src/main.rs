//! Example calculator grammar driven by a prl-generated LL(k) parser.
//!
//! `parser.rs` is generated; regenerate it after editing `calc.par` with:
//!
//! ```sh
//! cargo run -p prl --bin prl -- -f calc.par -p src/parser.rs
//! ```

mod parser;

use std::process;

use prl_runtime::errors::Result;
use prl_runtime::ll_parser::{ParseTreeType, UserActionsTrait};

/// Minimal user actions: record completions and matched terminal tokens.
#[derive(Default)]
struct CalcActions {
    completed: Vec<u32>,
    tokens: Vec<String>,
}

impl<'t> UserActionsTrait<'t> for CalcActions {
    fn call_semantic_action_for_production_number(
        &mut self,
        prod_num: u32,
        children: &[ParseTreeType<'t>],
    ) -> Result<()> {
        self.completed.push(prod_num);
        for child in children {
            if let ParseTreeType::T(token) = child {
                self.tokens.push(token.text.to_string());
            }
        }
        Ok(())
    }
}

fn main() {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "2 + 34".to_string());

    let mut actions = CalcActions::default();
    let tree = match parser::Parser::new().parse(
        &input,
        prl_runtime::location::FileName::from("calc.txt"),
        &mut actions,
    ) {
        Ok(tree) => tree,
        Err(err) => {
            eprintln!("Error: {err}");
            process::exit(1);
        }
    };

    println!("Parse tree:");
    println!("{}", tree.render());
    println!("\nMatched tokens (in completion order): {:?}", actions.tokens);
}