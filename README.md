<!-- markdownlint-disable first-line-h1 -->

[![Rust](https://github.com/jsinger67/prl/actions/workflows/rust.yml/badge.svg)](https://github.com/jsinger67/prl/actions/workflows/rust.yml)
[![Docs.rs](https://docs.rs/prl/badge.svg)](https://docs.rs/prl)
[![Crates.io](https://img.shields.io/crates/v/prl.svg)](https://crates.io/crates/prl)

<!-- markdownlint-enable first-line-h1 -->

# prl — a Rust-only parser generator

<!-- markdownlint-disable Inline HTML -->
<br>
<img src="https://github.com/jsinger67/prl/raw/main/crates/prl/logo/Prl.svg" alt="Logo" height=300 with=300>
<br><br><br>
<!-- markdownlint-enable Inline HTML -->

> Using a local AI, I reached a level of development in about 5 days that took me roughly 5 years
> to achieve with _parol_ alone. Functionally, this version is equivalent to _parol_ version 5;
> it has significantly fewer dependencies while being at least on par in terms of speed. A _parol_
> user might well consider using _prl_ as a drop-in replacement.
> I used the following development environment:
>
> - VS Code with the Claude Code extension
> - Unsloth Desktop with the `unsloth/Qwen4-35B-A3B-GGUF` model (using the `UD-IQ1_M` quantization)
> - Generation speeds reached up to 200 tokens/s.

`prl` turns a single grammar description file (`.par`, Yacc/Bison-like syntax
with EBNF extensions) into a complete, self-contained Rust parser: baked-in
scanner DFA and lookahead tables, AST types, semantic-action trait and an auto
adapter. It is a from-scratch rewrite of [parol](https://github.com/jsinger67/parol)
and `parol_runtime` with two goals in mind:

- **Fewer dependencies.** The generated parser depends on nothing but
  [`prl_runtime`](crates/prl_runtime) — and that runtime has _zero_ external
  crates. (For comparison: parol's generator pulls in syn, petgraph, lalry and
  friends; its runtime scnr2, syntree, derive_builder, …)
- **Speed.** Grammar analysis and code generation are optimized for the common
  case; at run time generated parsers went through a profiling-driven optimization
  pass — ~22 % faster parse times than the pre-optimization baseline on large
  inputs, and clearly ahead of parol's equivalent in recent measurements — see
  [docs/benchmarks.md](docs/benchmarks.md).

Three crates, no proc macros, no language server — the third one is optional
and only needed when you want to look at your parse trees:

| crate                               | role                                                                  |
| ----------------------------------- | --------------------------------------------------------------------- |
| [`prl`](crates/prl)                 | grammar parser, FIRST/FOLLOW/LALR analysis, code generation, CLI     |
| [`prl_runtime`](crates/prl_runtime) | token stream, scanner, LL(k)/LALR(1) engines, parse tree             |
| [`prl_layout`](crates/prl_layout)   | optional: lays parse trees out and renders them as SVG files         |

## Quickstart

Generate a parser (plus the semantic-action trait) from a grammar:

```sh
cargo run -p prl --bin prl -- \
    -f examples/json/json.par \
    -p generated/parser.rs \
    -a generated/grammar_trait.rs
```

The CLI defaults to an LL(k) parser; `-g LALR(1)` generates the table-driven
variant instead (`-g LL(k)` forces the predictive one — the flag works in
both directions and also applies to check-only mode). A grammar may also
declare its kind with `%grammar_type 'LALR(1)'` — then the file is
self-contained and `-g` remains an override. Outputs are formatted with
rustfmt as part of generation (`--no-rustfmt` opts out).

Use the parser from your crate:

```rust
mod grammar_trait;   // generated (-a)
mod parser;          // generated (-p)

use grammar_trait::JsonGrammarAuto;

#[derive(Default)]
struct Collector;
impl<'t> grammar_trait::JsonGrammarTrait<'t> for Collector {}

fn main() -> prl_runtime::errors::Result<()> {
    let mut collector = Collector::default();
    let mut adapter = JsonGrammarAuto::new(&mut collector);
    let tree = parser::Parser::new().parse(
        "{ \"a\": 1 }",
        prl_runtime::location::FileName::from("input.json"),
        &mut adapter,
    )?;
    println!("{}", tree.render());
    Ok(())
}
```

### Scaffolding a new crate

`prl new` creates a complete project — grammar, `build.rs` wiring and a
working demo — so you can go from zero to a running parser with two commands:

```sh
prl new --path ./my_parser --bin        # or --lib
cd my_parser && cargo run -- input.txt  # parses the file passed as argument
```

The generated binary takes the name of a file whose contents it parses as its
first argument (`cargo run -- <FILE>`). The crate depends on `prl_runtime`
(and uses `prl` as a build-dependency); `build.rs` regenerates the parser
from the grammar file whenever it — or `prl` itself — changed, per cargo's
official `rerun-if-changed` mechanism. Until prl is published on crates.io,
point at a local checkout with `--prl-path <dir>`.

### Regenerating from `build.rs`

The same pipeline is exposed as a library API ([`prl::builder`](crates/prl/src/builder.rs)),
so consumer crates can regenerate their parsers automatically when the grammar
changes:

```rust
// build.rs
fn main() {
    prl::builder::build(
        &prl::builder::BuildRequest {
            grammar: "src/grammar/json.par".into(),
            parser_out: "generated/parser.rs".into(),
            actions_out: Some("generated/grammar_trait.rs".into()),
            ..Default::default()
        },
    )
    .expect("prl generation failed");
}
```

Change detection follows cargo's official mechanism (as parol does): inside a
build script, `prl` emits the `rerun-if-changed=<grammar>` instruction, so
cargo re-runs the build script exactly when the grammar — or a build
dependency such as `prl` itself — changes. Generated files deliberately carry
no generator-version/grammar-hash stamp: traceability to a revision is what
git is for, and the stamp would produce spurious diffs whenever only the
generator was upgraded while the grammar stayed the same.

## Documentation

- [Migration guide from parol 5.x](docs/migration-from-parol.md)
- [Benchmarks and methodology](docs/benchmarks.md)
- [Rosetta-style comparison](docs/rosetta-comparison.md) — parse-rosetta-rs
  format: throughput, cold-build cost, binary overhead vs parol on one machine
- API documentation: `cargo doc -p prl -p prl_runtime --open` (rustdoc is kept
  warning-free; generated code documents itself via the grammar-trait headers)

The [`examples/`](examples/) directory shows the generator in action: a
calculator (`calc`, LL(k)), a JSON parser with cyclic-reference boxing,
optional elements and string regexes (`json`), and a [Conventional
Commits](https://www.conventionalcommits.org) parser with scanner states for
multi-line messages (`conventional_commits`).

## Parser runtime performance

A profiling-driven optimization pass sped up generated parsers on both sides of
the generation boundary:

**`prl_runtime` hot paths** avoid allocation and rescanning where possible: an
incrementally maintained non-skip token count (no buffer rescans per lookahead,
kind peeks without token clones), O(1) child appends in the tree builder, a
reused scratch buffer for semantic action children, and allocation-free
reduction drains.

**Emitted code** replaces two classic generated-parser slow spots: `classify()`
is an O(1) ASCII lookup table plus a binary interval search instead of a linear
`if`/`else if` chain over class ranges, and AST fields whose type is already a
heap collection are not boxed again (`Box<Vec<T>>` → `Vec<T>`; ~56k fewer
allocations when parsing canada.json).

Roughly half of the remaining parse time on large inputs goes into the typed
semantic-action layer — the auto adapter with its item stack, which is the price
of compile-time-checked AST construction. Methodology and numbers:
[docs/benchmarks.md](docs/benchmarks.md).

## Feature status

Supported today: EBNF grammars (`()`, `[]`, `{}`), scanner states, lookahead
conditions (`?=`/`?!`), `%grammar_type`, `%nt_type` terminal conversions, the
cut operator `^` (affects generated AST members only — the parse tree stays
lossless), LL(k) and LALR(1) parsers.

Known gaps: no C# target, no language server.
See [docs/migration-from-parol.md](docs/migration-from-parol.md) for the full comparison.
Parol's own language server `parol-ls` is fully compatible and usable.

## License

MIT OR Apache-2.0 (dual license, like parol).
