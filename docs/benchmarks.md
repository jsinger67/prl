# Benchmarks

All numbers below come from this repository's own benchmarks; methodology is
described first so results can be reproduced and compared honestly.

## Setup

- **Input:** [canada.json](https://github.com/mloskot/json_benchmark/blob/master/data/canada.json) —
  a 2,251,060-byte GeoJSON dataset (Canadian census boundaries). Baked into the
  benchmark binary at compile time (`include_bytes!`), so no file I/O noise.
- **Work measured:** full end-to-end parse — scanning, lookahead decisions,
  production reductions **and** lossless tree construction. Semantic actions
  are no-ops (all trait hooks use their defaults) on every side, so the engines
  themselves are what is timed.
- **Builds:** release profile (`lto = true`), criterion default sampling
  (100 samples/iteration).
- **Grammars:** for the head-to-head comparison both generators run a grammar
  in *structural parity* (`bench/json/json_parity.par` vs parol's json_parser
  example): same alternatives, same regexes, differing only in syntax. On top
  of that, `examples/json` carries prl's own example grammar (LL and LALR
  variants) so engine kinds can be compared on identical input.

### Caveats

- Single machine, single run series — treat as indicative, not canonical.
- IDE indexing (rust-analyzer) was observed to double times occasionally;
  always re-run a few times and trust the stable runs.

## Head-to-head: prl vs parol (`bench/json`)

| engine | parse time (median) | throughput |
|---|---|---|
| **prl**, LL(k) | ~107 ms | **~21 MB/s** |
| parol 5.x, LL(k) (scnr2 scanner + syntree) | ~108 ms | ~21 MB/s |

Within measurement noise: the two engines are at parity for a full lossless
parse of a large document — while `prl_runtime` ships with zero dependencies
against parol's runtime dependency list. Grammar shape matters more than the
engine on this input: prl ran ~7 % slower against its *example* grammar
(extra indirection layers such as the `Literal` wrapper), which is why the
comparison uses the parity grammar.

## prl engine kinds (`examples/json/benches/parse_canada.rs`)

| kind | parse time (median) | throughput |
|---|---|---|
| LL(k), example grammar | ~114 ms | ~19.7 MB/s |
| LALR(1), same grammar | ~142 ms | ~15.8 MB/s |

LL wins here because its lookahead DFA resolves decisions directly, while the
LALR engine performs binary searches through its parse tables per token. Both
are generated from the same grammar file; regenerate the LALR variant with:

```sh
prl -g LALR(1) -f examples/json/json.par -p examples/json/src/parser_lalr.rs
```

## Running the benchmarks

```sh
cargo bench -p prl-example-json   # prl LL vs prl LALR on canada.json
cargo bench -p prl-bench-json     # prl LL vs parol LL on canada.json
```

`prl-bench-json` depends on a local checkout of parol next to this repository
(`../../../parol/crates/parol_runtime`); adjust the path in its `Cargo.toml`
if parol lives elsewhere.