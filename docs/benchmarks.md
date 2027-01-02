# Benchmarks

All numbers below come from this repository's own benchmarks; methodology is
described first so results can be reproduced and compared honestly. For a
rosetta-rs-style summary (throughput, cold-build cost, binary overhead, feature
matrix against parse-rosetta-rs's format), see [rosetta-comparison.md](rosetta-comparison.md).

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

## Update 2026-12: runtime & codegen optimization pass

`prl_runtime` and the emitted code went through a profiling-driven optimization
pass. Measured end-to-end in one criterion run series on this machine (same
input and grammar as the head-to-head table above):

| stage | prl LL(k), canada.json | relative to parol in the same series |
|---|---|---|
| baseline before the pass | ~164 ms | parol ~211 ms → prl already ~22 % ahead |
| after runtime + codegen pass | ~128 ms (−22 %) | parol ~207 ms → prl ~35–40 % ahead |

Absolute numbers are machine- and environment-dependent: they are not directly
comparable to the table above (measured earlier, where both engines ran at
parity); within one run series only relative changes mean anything.

What changed:

- `prl_runtime`: an incrementally maintained non-skip token count in
  `TokenStream` (no buffer rescans per lookahead; kind peeks no longer clone
  tokens), O(1) child appends in `TreeBuilder` via a parallel tail stack, a
  reused children scratch buffer in the LL(k) engine (no per-production
  allocation), clone-free token kinds in the LR engine's main loop, and
  allocation-free reduction drains.
- code generation: `classify()` is now an O(1) ASCII lookup table plus a binary
  search over `(start, end, class)` intervals instead of a linear if/else chain;
  cyclic AST fields typed as `Vec<…>` no longer get a redundant `Box` around
  them (~56k fewer allocations on canada.json).

An ablation (replacing the generated adapter with a no-op user action) shows
that the typed semantic-action layer — marshalling untyped parse-tree children
into the generated AST types via its item stack — accounts for roughly half of
the remaining parse time on large inputs. Further gains there would require API
changes rather than tuning.

## Update 2027-01: re-measurement for 0.2.0

Re-run 2027-01-02 against the released `prl` 0.2.0 (same parity grammar, same
input, criterion medians of 100 samples): **prl ~96 ms (~23.4 MB/s)** vs
**parol ~140 ms (~16.0 MB/s)** — prl parses the document in about a third less
time (parol's is ~46 % longer). The higher figures quoted in
the December pass update (~128 / ~207 ms) came from noisier runs of that day:
criterion's saved baselines from 2026-12-28 already sit within ~1 % of the
January medians, and today's run agrees with them (change ≈ 0). The full
side-by-side table lives in [rosetta-comparison.md](rosetta-comparison.md).

## Running the benchmarks

The examples are workspace members, so from the repository root:

```sh
cargo bench -p prl-example-json   # prl LL vs prl LALR on canada.json
```

The prl-vs-parol comparison is deliberately an excluded standalone workspace —
its path dependency to a local parol checkout must not break cargo resolution
for clones without that sibling directory — so run it from its own directory:

```sh
cd bench/json && cargo bench      # prl LL vs parol LL on canada.json
```

`prl-bench-json` depends on a local checkout of parol next to this repository
(`../../../parol/crates/parol_runtime`); adjust the path in its `Cargo.toml`
if parol lives elsewhere.