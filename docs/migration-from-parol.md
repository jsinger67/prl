# Migrating from parol 5.x to prl

`prl` is a rewrite of [parol](https://github.com/jsinger67/parol) plus its
runtime. The grammar syntax and the overall generated-code architecture are
intentionally familiar; this page lists what actually differs.

## Crate layout

| parol                     | prl           | notes                                                                             |
| ------------------------- | ------------- | --------------------------------------------------------------------------------- |
| `parol` (generator + CLI) | `prl`         | same job, much smaller dependency surface                                         |
| `parol_runtime`           | `prl_runtime` | **zero external dependencies**                                                    |
| `parol-macros`            | —             | dropped: the generated code needs no proc macros                                  |
| `parol-ls`                | —             | dropped: Rust support only, by design, `parol-ls` is fully compatible and usable. |

Dependencies today: `prl_runtime` has none. The generator crate uses
`anyhow`, `rustc-hash`, `regex-syntax` (plus `clap` behind the default `cli`
feature). parol's runtime alone pulls in scnr2, syntree, syntree_layout,
petgraph, derive_builder, function_name, once_cell, log and thiserror.

## CLI

| parol                            | prl                            | difference                                                                                                                                                                                                                                   |
| -------------------------------- | ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `parol -f g.par -p p.rs -a t.rs` | `prl -f g.par -p p.rs -a t.rs` | identical shape                                                                                                                                                                                                                              |
| `-k <n>` lookahead limit         | `-k <n>`                       | same meaning                                                                                                                                                                                                                                 |
| `-t Name`, `-m module`           | `-t Name`                      | prl has no module split; generated files are self-contained modules you `mod` in yourself                                                                                                                                                    |
| `-e` expanded grammar            | `-e <FILE>`                    | writes the transformed grammar (EBNF-flattened, one production per alternative) in PAR format with `/* i */` index comments — refer to production indices that only exist in this form; stdout mode (`-e--`) not implemented yet             |
| `-L c-sharp`                     | —                              | Rust-only target                                                                                                                                                                                                                             |
| `--max-parsing-depth <n>`        | `--max-parsing-depth <n>`      | same: caps the production nesting depth the generated parser enforces at runtime, so deeply nested inputs yield a clean `MaxParsingDepthExceeded` error instead of a stack overflow (push-semantics productions don't count; off by default) |
| —                                | `-g/--grammar-type <TYPE>`, `--no-rustfmt` | `-g LL(k)`/`-g LALR(1)` overrides the grammar's declared type in both directions (also in check-only mode); outputs are rustfmt-formatted by default                                                                                                       |

### Analysis subcommands

The parol analysis tools have prl equivalents (Stages 1–2):

| parol                                    | prl                                    | difference                                                                                                                         |
| ---------------------------------------- | -------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| `parol first -f g.par -k N`              | `prl first -f g.par -k N`              | same; per production + per non-terminal                                                                                            |
| `parol follow -f g.par -k N`             | `prl follow -f g.par -k N`             | same; one line per non-terminal                                                                                                    |
| `parol decidable -f g.par -k N`          | `prl decidable -f g.par -k N`          | prints k per non-terminal plus the grammar's LL(k); on failure points to `conflicts`                                               |
| (error output of `decidable`)            | `prl conflicts -f g.par [-k N]`        | prl-specific: full detail of overlapping production pairs, tuple sets and their intersection                                       |
| `parol calculate-k-tuples -f g.par -k N` | `prl calculate-k-tuples -f g.par -k N` | same layout; the production line is rendered in full PAR form (attribute comments, member names), parol's uses the plain `Display` |
| `parol format -f g.par`                  | `prl format -f g.par`                  | same: transformed grammar with index comments (`/* i */`) and provenance annotations; stdout                                       |
| `parol left-recursions -f g.par`         | `prl left-recursions -f g.par`         | same messages ("No left recursions found!" / count + names)                                                                        |
| `parol left-factor -f g.par [-o FILE]`   | `prl left-factor -f g.par [-o FILE]`   | output verified byte-identical to parol on a shared-prefix fixture; stdout when no `-o`                                            |
| `parol productivity -f g.par`            | `prl productivity -f g.par`            | same messages; reports non-productive non-terminals (derivation cycles without a terminal escape)                                  |

Both reject non-LL grammars for `decidable`/`conflicts`/`calculate-k-tuples`/
`left-factor`, like parol. Sets are printed with terminal display names
identical to the ones embedded in generated parsers (`'+', Number,
CommentsTerm, ...`).

Both generators honor a `%grammar_type 'LL(k)' / 'LALR(1)'` directive in the
`.par` file; an explicit `-g <TYPE>` flag still overrides whatever the file
says — in generation and check-only mode alike.
After generation, prl runs rustfmt over its outputs automatically (opt-out via
`--no-rustfmt`, or `BuildRequest::format_outputs = false`).

## Runtime API

| topic           | parol_runtime 5.x                                                                              | prl_runtime                                                                                           |
| --------------- | ---------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------- |
| entry point     | generated free function `parse(&str, impl AsRef<Path>, &mut YourGrammar) -> Result<ParseTree>` | generated `Parser::new().parse(&str, FileName, &mut dyn UserActionsTrait) -> Result<Tree>`            |
| user grammar    | concrete struct passed in; the generated module wraps it in a `{Base}GrammarAuto` internally   | you wrap yourself: `let adapter = {Base}GrammarAuto::new(&mut your_impl);` and pass `&mut adapter`    |
| trait           | `{Base}GrammarTrait<'t>` with default hooks (same architecture)                                | same name and shape; the auto adapter implements prl's `UserActionsTrait`                             |
| parse tree      | `syntree::Tree`, trimmed via `trim_parse_tree()`                                               | arena-based [`prl_runtime::tree::Tree`], always lossless, `render()` with terminal/non-terminal names |
| input file name | `impl AsRef<Path>`                                                                             | `prl_runtime::location::FileName` (string or path)                                                    |
| errors          | `ParolError`                                                                                   | `prl_runtime::errors::ParserError` etc.                                                               |

The auto-adapter design is deliberately mirrored: generated per-production
methods pop children off the item stack and call your semantic-action hooks,
so existing user-grammar implementations port with mostly mechanical edits
(hook signatures keep their `&{Node}<'t>` parameter).

## List ordering — read this when porting semantic actions

`{ X }` repetitions expand into a list auxiliary (`{Base}List`) whose items are
appended by the parser's push-production accumulator — **in completion order,
which is right-to-left with respect to the source**. Every `*_list` vector in
the generated typed AST therefore arrives *reversed* relative to source order.

parol compensates internally (its `pop_and_reverse_item` macro), so parol's
AST lists are already in source order and example code iterates them plain.
When porting a user grammar from parol, **restore the order yourself**:

```rust
// For `a - b - c`, parol's summ_list is [(-, b), (-, c)] (source order).
for item in summ.summ_list.iter() { /* ... */ }

// prl's list vector for the same production is [(-, c), (-, b)] — reversed.
// Iterate it backwards to process the operands left-to-right:
for item in summ.summ_list.iter().rev() { /* (-, b), then (-, c) */ }
```

Two pitfalls worth remembering:

- **Left-associative operator chains** (`Summ: Mult { AddOp Mult };` etc.) must
  fold left-to-right, so iterate `.iter().rev()` — otherwise `a - b - c` is
  evaluated as `a - (b - c)` instead of `(a - b) - c`.
- **Right-associative constructs** (`Power: Factor { PowOp Factor };`) need the
  *opposite* compensation: parol iterates its source-ordered list with `.rev()`,
  and prl's already-reversed vector matches that by iterating it **forward**.
  The `calc` example (`examples/calc/src/calc_grammar.rs`, which mirrors
  parol's calc example) shows both patterns side by side.

The generator itself documents the contract in
`crates/prl/src/par_parser/bootstrap.rs` ("NOTE ON LIST ORDERING"): its own
bootstrap frontend, driven through the generated AST types, restores source
order with `.iter().rev()` in every list mapping — a good reference for
porting user grammars.

## Visualization

Trees rendered with parol's separate [`syntree_layout`](https://crates.io/crates/syntree_layout)
crate have a direct counterpart: [`prl_layout`](../crates/prl_layout), which lays
out `prl_runtime::tree::Tree` and writes SVG files.

```rust
use prl_layout::Layouter;

let tree = parser::Parser::new().parse(&input, file_name, &mut actions)?;
Layouter::new(&tree)
    .with_source(&input) // leaves are labeled with their scanned text
    .with_file_path("tree.svg")
    .embed()?
    .write()?;
```

The layout algorithm is a port of syntree_layout's, adapted to prl's arena
tree — same visual language (Courier font on white canvas), with skipped
tokens drawn in muted gray. The counterpart of syntree_layout's
`embed_with_source` is `Layouter::with_source`: terminal and skip leaves are
then labeled with the text actually scanned (`Number` → `12`) instead of
their symbol names, truncated with an ellipsis when longer than the label
limit. One difference to note: prl's tree is always lossless and includes
the grammar's internal auxiliary productions, so diagrams are a bit denser
than parol's trimmed trees; that is exactly what a grammar developer wants to
see when checking how their rules expand. Both examples come with a
`--svg <FILE>` option demonstrating it end-to-end.

## Grammar syntax

Shared: Yacc-style `%start`, productions with `:`, grouping/option/repetition
(`()`, `[]`, `{}`), terminal literals and regexes, scanner states `<state>`,
lookahead conditions (`?=` / `?!`), `%nt_type` conversions, `@name : TypePath`
AST controls, and the `%grammar_type` directive.

prl-specific notes:

- **Cut operator `^`**: accepted on terminals and non-terminals. It removes
  the symbol from the generated AST members only; the parse tree stays lossless
  (the same semantics parol assigns to clipped members).
- **List/option auxiliaries** are generated as dedicated non-terminals
  (`{Base}List` / `{Base}Opt` style), so repetitions and optionals have real
  typed payloads. Beware the item order of those lists — see
  [List ordering](#list-ordering--read-this-when-porting-semantic-actions).
- Cyclic AST references are boxed automatically only on the edges that close a
  cycle (parol boxes more aggressively by default).

## Known gaps versus parol

- No C# target and no language server.
  Parol's own language server `parol-ls` is fully compatible and usable.

## Regenerating from build.rs

Instead of hand-running the generator, call the builder API:

```rust
// build.rs
fn main() {
    prl::builder::build(
        &prl::builder::BuildRequest {
            grammar: "src/grammar/app.par".into(),
            parser_out: "src/generated/parser.rs".into(),
            actions_out: Some("src/generated/grammar_trait.rs".into()),
            ..Default::default()
        },
    )
    .expect("prl generation failed");
}
```

Change detection is cargo's own (like parol): inside a build script prl emits
the `rerun-if-changed=<grammar>` instruction, and cargo re-runs the build
script when the grammar or a build dependency changes. A marker line with the
grammar content hash and generator version is written into every generated
file as provenance information only.
