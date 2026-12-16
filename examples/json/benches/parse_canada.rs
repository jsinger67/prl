//! End-to-end parsing benchmark for the generated JSON parsers: canada.json
//! (~2.2 MB GeoJSON, from the mloskot/json_benchmark collection) is parsed
//! with both parser kinds, LL(k) and LALR(1).
//!
//! Semantic actions are no-ops (all trait hooks use their defaults), so the
//! measurement covers scanning + parsing + tree building — the number to
//! compare against other generators. Throughput ≈ file size / time per
//! iteration; criterion reports ns/iter.
//!
//! Run with: `cargo bench -p prl-example-json`

use criterion::{criterion_group, criterion_main, Criterion};
use prl_runtime::errors::Result;
use prl_runtime::location::FileName;
use prl_runtime::tree::Tree;
use std::hint::black_box;

// The example's generated modules (the binary crate cannot be imported into
// a bench target, so they are pulled in by path).
#[path = "../src/grammar_trait.rs"]
mod grammar_trait;
#[path = "../src/parser_lalr.rs"]
mod parser_lalr;
#[path = "../src/parser.rs"]
mod parser_ll;

use grammar_trait::JsonGrammarAuto;

/// The benchmark input, baked into the binary at compile time.
const CANADA: &[u8] = include_bytes!("../testdata/canada.json");

/// No-op user grammar: keeps semantic actions out of the measurement.
#[derive(Default)]
struct NoopCollector;
impl<'t> grammar_trait::JsonGrammarTrait<'t> for NoopCollector {}

fn parse_with(kind: ParseKind, input: &str) -> Result<Tree> {
    let mut collector = NoopCollector::default();
    let mut adapter = JsonGrammarAuto::new(&mut collector);
    match kind {
        ParseKind::LL => {
            parser_ll::Parser::new().parse(input, FileName::from("canada.json"), &mut adapter)
        }
        ParseKind::LALR => {
            parser_lalr::Parser::new().parse(input, FileName::from("canada.json"), &mut adapter)
        }
    }
}

#[derive(Clone, Copy)]
enum ParseKind {
    LL,
    LALR,
}

fn bench_ll(c: &mut Criterion) {
    let input = std::str::from_utf8(CANADA).expect("valid utf-8");
    c.bench_function("ll_parse_canada", |b| {
        b.iter(|| black_box(parse_with(ParseKind::LL, input).expect("parse succeeds")))
    });
}

fn bench_lalr(c: &mut Criterion) {
    let input = std::str::from_utf8(CANADA).expect("valid utf-8");
    c.bench_function("lalr_parse_canada", |b| {
        b.iter(|| black_box(parse_with(ParseKind::LALR, input).expect("parse succeeds")))
    });
}

criterion_group!(benches, bench_ll, bench_lalr);
criterion_main!(benches);
