# Calc Example

Calculator supporting arithmetic, bitwise, logical, power operations, and
variable assignments — the prl counterpart of parol's `calc` example
(`D:\Source\parol\examples\calc`).

**Main files:** `calc.par`, `src/parser.rs`, `src/grammar_trait.rs` (generated),
`src/calc_grammar.rs` (semantic actions / evaluation), `src/main.rs`.

**Usage:**  
Run with:  
```sh
cargo run -p prl-example-calc -- <input_file>
```
Outputs the results of unassigned instructions and the variable environment —
the same output as parol's example. The shared test input is `calc_test.txt`:

```sh
cargo run -p prl-example-calc -- calc_test.txt
```

**Features:**  
- Variable references with compound assignments (`+=`, `<<=`, …), applied
  right-associatively
- Full operator precedence: `||`, `&&`, `|`, `&`, `==`/`!=`, `<`/`<=`/`>`/`>=`,
  `<<`/`>>`, `+`/`-`, `*`/`/`/`%`, `**` (right associative)
- Unary negation and parenthesized subexpressions
- Line and block comments

As an addition, `--svg <FILE>` renders the parse tree as an SVG:

```sh
cargo run -p prl-example-calc -- calc_test.txt --svg calc.svg
```

**Regenerating** the parser after grammar changes:

```sh
cargo run -p prl --bin prl -- -f calc.par -p src/parser.rs -a src/grammar_trait.rs
```