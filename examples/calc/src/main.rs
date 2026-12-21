//! Example calculator grammar driven by a prl-generated LL(k) parser with
//! generated semantic-action types.
//!
//! The expression is evaluated from the typed AST structs produced by the
//! auto adapter (`CalcGrammarAuto`): multiplication binds tighter than
//! addition (`12 + 34 * 2` = `80`).
//!
//! Pass `--svg <FILE>` to render the parse tree as an SVG file instead of
//! printing its indented text form:
//!
//! ```sh
//! cargo run -p prl-example-calc -- "12 + 34 * 2" --svg calc.svg
//! ```
//!
//! Regenerate `parser.rs` / `grammar_trait.rs` after editing `calc.par`:
//!
//! ```sh
//! cargo run -p prl --bin prl -- -f calc.par -p src/parser.rs -a src/grammar_trait.rs
//! ```

mod grammar_trait;
mod parser;

use grammar_trait::{Calc, CalcGrammarAuto, CalcGrammarTrait, Factor, Term};
use prl_layout::Layouter;
use prl_runtime::errors::{ParserError, Result};

/// The user grammar: collects one result per `Calc` production.
#[derive(Default)]
struct Eval {
    results: Vec<i64>,
}

impl Eval {
    fn eval_factor<'t>(&self, factor: &Factor<'t>) -> Result<i64> {
        Ok(factor.number.value)
    }

    fn eval_term<'t>(&self, term: &Term<'t>) -> Result<i64> {
        let mut value = self.eval_factor(&term.factor)?;
        for item in &term.term_list {
            if item.mult_op.text != "*" {
                return Err(ParserError::DataError(format!(
                    "unexpected operator '{}' in product",
                    item.mult_op.text
                )));
            }
            value *= self.eval_factor(&item.factor)?;
        }
        Ok(value)
    }

    fn eval_calc<'t>(&self, calc: &Calc<'t>) -> Result<i64> {
        let mut value = self.eval_term(&calc.term)?;
        for item in &calc.calc_list {
            if item.plus_op.text != "+" {
                return Err(ParserError::DataError(format!(
                    "unexpected operator '{}' in sum",
                    item.plus_op.text
                )));
            }
            value += self.eval_term(&item.term)?;
        }
        Ok(value)
    }
}

impl<'t> CalcGrammarTrait<'t> for Eval {
    /// Called when a complete expression has been parsed.
    fn calc(&mut self, arg: &Calc<'t>) -> Result<()> {
        self.results.push(self.eval_calc(arg)?);
        Ok(())
    }
}

fn main() -> Result<()> {
    // Scan the arguments: `--svg <FILE>` writes the parse tree as an SVG,
    // anything else is treated as the expression to evaluate.
    let mut args = std::env::args().skip(1);
    let mut svg_path: Option<String> = None;
    let mut input: Option<String> = None;
    while let Some(arg) = args.next() {
        if arg == "--svg" {
            svg_path =
                Some(args.next().ok_or_else(|| {
                    ParserError::DataError("--svg requires a file path".to_string())
                })?);
        } else {
            input = Some(arg);
        }
    }
    let input = input.unwrap_or_else(|| "12 + 34 * 2".to_string());

    let mut eval = Eval::default();
    let mut adapter = CalcGrammarAuto::new(&mut eval);

    let tree = parser::Parser::new().parse(
        &input,
        prl_runtime::location::FileName::from("calc.txt"),
        &mut adapter,
    )?;

    match svg_path {
        Some(path) => {
            let layout = Layouter::new(&tree)
                .with_source(&input) // leaves are labeled with scanned text
                .with_file_path(&path)
                .embed()
                .map_err(|error| ParserError::DataError(error.to_string()))?;
            layout
                .write()
                .map_err(|error| ParserError::DataError(error.to_string()))?;
            println!("Parse tree written to '{path}' (SVG).");
        }
        None => {
            println!("Parse tree:");
            println!("{}", tree.render());
        }
    }

    println!("\nResults: {:?}", eval.results);
    Ok(())
}
