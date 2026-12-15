//! JSON example: parse a document with the generated LL(k) parser and
//! collect every JSON value through the typed AST hooks.
//!
//! Regenerate with:
//! ```sh
//! cargo run -p prl --bin prl -- -f examples/json/json.par \
//!     -p examples/json/src/parser.rs -a examples/json/src/grammar_trait.rs
//! ```

mod grammar_trait;
mod parser;

use grammar_trait::{JsonGrammarAuto, JsonGrammarTrait, Literal, Value};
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
    let input = std::env::args().nth(1).unwrap_or_else(|| {
        r#"{"name": "prl", "version": [1, 2.5, -3e-2], "flags": [true, null]}"#.to_string()
    });

    let mut collector = JsonCollector::default();
    let mut adapter = JsonGrammarAuto::new(&mut collector);

    let tree = parser::Parser::new().parse(
        &input,
        FileName::from("json.txt"),
        &mut adapter,
    )?;

    println!("Parse tree:");
    println!("{}", tree.render());
    println!("\nCollected values: {:?}", collector.values);
    Ok(())
}