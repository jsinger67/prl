//! Example calculator grammar driven by a prl-generated LL(2) parser with
//! generated semantic-action types.
//!
//! This is the prl counterpart of parol's `calc` example
//! (`D:\Source\parol\examples\calc`): the same grammar (lists, operator
//! precedence, operator associativity, variable assignments), the same
//! evaluation and the same output — run it on the shared test input to check
//! that both implementations behave identically:
//!
//! ```sh
//! cargo run -p prl-example-calc -- calc_test.txt
//! parol run --example calc -- calc_test.txt   # in the parol checkout
//! ```
//!
//! Outputs the results of unassigned instructions and the variable
//! environment. As an addition, `--svg <FILE>` renders the parse tree as an
//! SVG file instead of printing the evaluation:
//!
//! ```sh
//! cargo run -p prl-example-calc -- calc_test.txt --svg calc.svg
//! ```
//!
//! Regenerate `parser.rs` / `grammar_trait.rs` after editing `calc.par`:
//!
//! ```sh
//! cargo run -p prl --bin prl -- -f calc.par -p src/parser.rs -a src/grammar_trait.rs
//! ```

mod calc_grammar;
mod grammar_trait;
mod parser;

use calc_grammar::CalcGrammar;
use grammar_trait::CalcGrammarAuto;
use prl_layout::Layouter;
use prl_runtime::errors::{ParserError, Result};

fn main() -> Result<()> {
    // Scan the arguments: `--svg <FILE>` writes the parse tree as an SVG;
    // anything else is treated as the input file name.
    let mut args = std::env::args().skip(1);
    let mut svg_path: Option<String> = None;
    let mut file_name: Option<String> = None;
    while let Some(arg) = args.next() {
        if arg == "--svg" {
            svg_path =
                Some(args.next().ok_or_else(|| {
                    ParserError::DataError("--svg requires a file path".to_string())
                })?);
        } else {
            file_name = Some(arg);
        }
    }
    let Some(file_name) = file_name else {
        return Err(ParserError::DataError(
            "Please provide a file name as single parameter!".to_string(),
        ));
    };

    let input = std::fs::read_to_string(&file_name)
        .map_err(|error| ParserError::DataError(format!("Can't read file {file_name}: {error}")))?;

    let mut calc_grammar = CalcGrammar::default();
    let mut adapter = CalcGrammarAuto::new(&mut calc_grammar);

    match parser::Parser::new().parse(
        &input,
        prl_runtime::location::FileName::from(file_name.as_str()),
        &mut adapter,
    ) {
        Ok(tree) => {
            if let Some(path) = svg_path {
                let layout = Layouter::new(&tree)
                    .with_source(&input) // leaves are labeled with scanned text
                    .with_file_path(&path)
                    .embed()
                    .map_err(|error| ParserError::DataError(error.to_string()))?;
                layout
                    .write()
                    .map_err(|error| ParserError::DataError(error.to_string()))?;
                println!("Parse tree written to '{path}' (SVG).");
            } else {
                // Same output as parol's calc example: unassigned instruction
                // results followed by the variable environment.
                println!("{calc_grammar}");
            }
            Ok(())
        }
        Err(error) => {
            eprintln!("Parsing failed with: {error}");
            Err(ParserError::DataError("Parsing failed!".to_string()))
        }
    }
}
