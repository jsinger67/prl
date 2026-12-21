//! JSON example: parse a document with the generated LL(k) parser and
//! collect every JSON value through the typed AST hooks.
//!
//! Pass `--svg <FILE>` to render the parse tree as an SVG file instead of
//! its (for big documents unreadable) indented text form — handy when you
//! are developing a grammar:
//!
//! ```sh
//! cargo run -p prl-example-json -- testdata/canada.json --svg canada.svg
//! ```
//!
//! Regenerate with:
//! ```sh
//! cargo run -p prl --bin prl -- -f examples/json/json.par \
//!     -p examples/json/src/parser.rs -a examples/json/src/grammar_trait.rs
//! ```

mod grammar_trait;
mod parser;

use std::time::Instant;

use grammar_trait::{JsonGrammarAuto, JsonGrammarTrait, Literal, Value};
use prl_layout::Layouter;
use prl_runtime::errors::Result;
use prl_runtime::location::FileName;

/// Collects every JSON value in post-order (children before parents).
#[derive(Default)]
struct JsonCollector {
    values: Vec<String>,
}

impl<'t> JsonGrammarTrait<'t> for JsonCollector {
    /// Called once per `Value` node — exactly once per JSON value. Keys are
    /// reached through their own `key` hook, not as `Value`s, so they do not
    /// show up here.
    fn value(&mut self, arg: &Value<'t>) -> Result<()> {
        let text = match arg {
            Value::Str(s) => format!("string {}", s.str.str.text),
            Value::Number(n) => format!("number {}", n.number.number.text),
            Value::Literal(v) => match v.literal {
                Literal::True(_) => "true".to_string(),
                Literal::False(_) => "false".to_string(),
                Literal::Null(_) => "null".to_string(),
            },
            // Containers: members arrive as separate value nodes.
            Value::Object(_) | Value::Array(_) => "<container>".to_string(),
        };
        self.values.push(text);
        Ok(())
    }
}

fn main() -> Result<()> {
    let now = Instant::now();

    // Scan the arguments: <FILE> is the document, `--quiet` suppresses the
    // tree dump, `--svg <FILE>` writes the parse tree as an SVG file.
    let mut args = std::env::args().skip(1);
    let mut path: Option<String> = None;
    let mut svg_path: Option<String> = None;
    let mut quiet = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--svg" => {
                svg_path = Some(args.next().ok_or_else(|| {
                    prl_runtime::errors::ParserError::DataError(
                        "--svg requires a file path".to_string(),
                    )
                })?);
            }
            "--quiet" => quiet = true,
            other => path = Some(other.to_string()),
        }
    }
    let Some(path) = path else {
        eprintln!("usage: pascal [--quiet] [--svg FILE] <FILE>");
        return Err(prl_runtime::errors::ParserError::DataError(
            "no input file given".to_string(),
        ));
    };

    let contents = std::fs::read_to_string(&path).map_err(|e| {
        prl_runtime::errors::ParserError::DataError(format!("cannot read '{path}': {e}"))
    })?;

    let mut collector = JsonCollector::default();
    let mut adapter = JsonGrammarAuto::new(&mut collector);

    let tree =
        parser::Parser::new().parse(&contents, FileName::from(path.as_str()), &mut adapter)?;

    if let Some(svg) = svg_path {
        let layout = Layouter::new(&tree)
            .with_source(&contents) // leaves are labeled with scanned text
            .with_file_path(&svg)
            .embed()
            .map_err(|e| prl_runtime::errors::ParserError::DataError(e.to_string()))?;
        let nodes = layout.embedding().len();
        layout
            .write()
            .map_err(|e| prl_runtime::errors::ParserError::DataError(e.to_string()))?;
        println!("Parse tree written to '{svg}' (SVG, {nodes} nodes).");
        if nodes > 20_000 {
            let hint = "open a smaller input or inspect one subtree instead.";
            eprintln!("warning: {nodes} nodes produce an SVG too large for most viewers; {hint}");
        }
    } else if !quiet {
        println!("Parse tree:");
        println!("{}", tree.render());
    }

    if !quiet {
        println!("\nCollected values: {:?}", collector.values);
    }
    println!("Elapsed time: {} ms", now.elapsed().as_millis());
    Ok(())
}
