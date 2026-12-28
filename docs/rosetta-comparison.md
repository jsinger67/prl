# Rosetta-style comparison: prl vs parol

This document mirrors the format of [parse-rosetta-rs](https://github.com/rosetta-rs/parse-rosetta-rs):
a small set of normalized figures (throughput, build cost, binary overhead)
plus a feature matrix, so prl and parol can be compared side by side without
wading through the benchmark methodology in [benchmarks.md](benchmarks.md).

> **Measured 2026-12 on this machine only.** Windows 11 Pro 64-bit, AMD Ryzen AI 9 HX 370
> (12 cores / 24 threads), ~94 GiB RAM, rustc 1.101.0 (4fe83d837 2026-12-22).
> Absolute numbers are not comparable to parse-rosetta-rs's table (different OS,
> machine, toolchain and input dataset); within this document only relative
> values mean anything.

## Results

| Kennzahl | **prl** 0.1.3 | parol 5.x | notes |
|---|---|---|---|
| Parse time (release), canada.json 2.25 MB | **~128 ms** | ~203 ms | criterion, median of 100 samples; see Method |
| Throughput | **~17.6 MB/s** | ~11.1 MB/s | 2,251,060 bytes ÷ parse time |
| Build (debug, cold) | **2.4 s** | 18.8 s | seconds, fresh target dir per side |
| Overhead (release exe − null baseline) | **~117 KiB** | ~287 KiB | see Method for profile note |
| Generated code size (parity grammar) | 1,154 lines / 43.3 KiB | 1,153 lines / 35.3 KiB | file counts below; machine-independent |
| Runtime external dependencies | **0** | ~11 + path deps | `prl_runtime` vs `parol_runtime` |

Null baseline (for the overhead column): a minimal `fn main() {}` compiled with
the same toolchain (`rustc -C opt-level=3`) occupies 122,368 bytes (119.5 KiB)
on this machine. Overhead = consumer exe size minus that baseline: prl
242,688 B (≈117 KiB attributable to generated parser + runtime), parol
415,744 B (≈287 KiB).

### Generated-code file breakdown

| side | file | lines | bytes |
|---|---|---:|---:|
| prl | `parser_prl.rs` (baked grammar/scanner/lookahead tables) | 487 | 21,572 |
| prl | `grammar_trait_prl.rs` (AST types + auto adapter) | 667 | 22,805 |
| parol | `json_parser.rs` (parser loop + scnr2 scanner) | 334 | 9,074 |
| parol | `json_grammar.rs` | 96 | 3,104 |
| parol | `json_grammar_trait.rs` (AST types + auto adapter) | 723 | 23,931 |

Both sides compile the same generated artifacts that were measured for parse
time (the prl parity grammar vs parol's `json_parser` example snapshot), so the
size and speed columns describe the same parser.

## Feature matrix

Extending parse-rosetta-rs's table with the two generators in question:

| crate | parser type | action code | integration | input type | precedence | parameterized rules | streaming input |
|---|---|---|---|---|---|---|---|
| prl | LL(k)/LALR(1) | in source (trait; auto adapter generated) | CLI or build script | `&str` | none built-in | no | no |
| parol 5.x | LL(k)/LALR(1) | in source | build script / proc macro | `&str` | climbing | no | no |

prl additionally ships zero-dependency runtime crates (`prl_runtime`, and the
optional `prl_layout`) — neither number appears in rosetta's matrix, but both
are first-class here (see the README intro).

## Method

### Parse time

- Input: canada.json (2,251,060-byte GeoJSON), embedded at compile time via
  `include_bytes!` — no file I/O inside the measured path.
- Semantic actions are no-op traits on both sides: scanning + lookahead/parsing
  decisions + lossless tree construction are what is timed (work parity).
- Grammars in structural parity: prl's `json_parity.par` vs parol's
  `json_parser` example (same alternatives/regexes, only syntax differs).
- Harness: criterion (`bench/json`), release profile with LTO, 100 samples.
  Two independent run series agreed within ~2 %; one earlier run showed a
  +25 % outlier on the prl side caused by external CPU load and was discarded —
  machine noise is real, re-run before quoting.

### Build time & binary overhead

- A throwaway consumer crate per generator holds exactly the generated artifacts
  above plus a minimal `fn main` that reads a file and parses it (no-op grammar).
- Cold builds in fresh target directories; default profiles on both sides
  (**no LTO** — the prl repository itself enables `lto = true` for release, so
  its real-world binaries are somewhat smaller than measured here; the direction
  of this caveat favors prl). Untimed release cold builds: 2.1 s (prl) vs
  14.0 s (parol).
- Overhead = release exe size − null baseline (above). Both consumer binaries
  were sanity-checked by parsing canada.json end-to-end successfully.

### Caveats

- parol's workspace sets `debug = true` in its release profile (larger symbols);
  the scratch measurements neutralize that by using default profiles.
- Build times include every dependency of the respective runtime compiled from
  source — this is precisely where prl's zero-dependency design pays off, and
  it is the number users feel on `cargo build`/CI.

## Reproducing

```sh
# parse times (needs a sibling parol checkout; see bench/json/README.md)
cd bench/json && cargo bench --bench compare

# build/size: recreate the two scratch consumer crates described in Method,
# then for each:  cargo build   (timed)  and  cargo build --release  (exe size)
```

## Related

- [Benchmarks and methodology](benchmarks.md) — engine-kind comparison, caveat
  history, ablation findings (the typed semantic-action adapter accounts for
  roughly half of remaining parse time on large inputs).