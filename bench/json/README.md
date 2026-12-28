# prl vs parol — JSON benchmark

End-to-end comparison of both parser generators' runtime engines on the same
document (**canada.json**, ~2.2 MB GeoJSON from the
[mloskot/json_benchmark](https://github.com/mloskot/json_benchmark)
collection):

| Side | Generated code | Scanner | Tree |
|---|---|---|---|
| prl | `src/parser_prl.rs`, `src/grammar_trait_prl.rs` | baked-in DFA scanner in generated parser | `prl_runtime::tree::Tree` |
| parol | `parol_generated/*.rs` (snapshot of the json_parser example) | scnr2 macro-generated scanner | `syntree` via `Builder` |

Semantic actions are no-ops on both sides, so what is measured is scanning +
parsing + lossless tree construction — parity of work.

## Fairness notes

- The prl side does **not** use the example grammar but `json_parity.par`: a
  grammar restructured to match the parol example's production shape exactly
  (same alternatives, same regexes; only syntax differs, e.g. no `^` node
  markers). Without this, prl ran ~7 % slower on the extra indirections of
  its example grammar (`Literal`, list auxiliaries) — engine-relevant vs
  grammar-shape effects mixed together.
- Both engines resolve to a small effective lookahead (k ≈ 1) here.
- `bench/json/testdata/canada.json` is a copy so this crate stays independent
  of the examples' directory layout.

## Running

This crate is an intentionally excluded standalone workspace (its path
dependency to a local parol checkout must not break cargo resolution for
clones without that sibling directory), so run the benchmark from *this*
directory — no `-p` needed, it is the only package here:

```sh
cd bench/json && cargo bench
```

Criterion reports ns/iter; throughput ≈ 2.25 MB per iteration. **Beware
machine noise** (IDE indexing, rust-analyzer): run several times and use the
best/stable runs.

### Regeneration

prl side (from the repository root):

```sh
cargo run -p prl --bin prl -- -f bench/json/json_parity.par \
    -p bench/json/src/parser_prl.rs -a bench/json/src/grammar_trait_prl.rs
```

parol side: regenerate in the parol checkout
(`examples/json_parser`, `parol -f json.par -p json_parser.rs -a json_grammar_trait.rs`)
and copy `json_grammar.rs`, `json_grammar_trait.rs`, `json_parser.rs` into
`parol_generated/`.

## Dependencies

The bench crate depends on **both** runtimes by path — it only works while
both repos sit side by side (`prl` and `parol` as siblings). It is a
development tool, not published.