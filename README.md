# Gloss

[![CI](https://github.com/superslop/gloss/actions/workflows/ci.yml/badge.svg)](https://github.com/superslop/gloss/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/superslop/gloss)](https://github.com/superslop/gloss/releases)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**Gloss is Rust rewritten in Rust, without the borrow checker.**

Everything is being rewritten in Rust. So we rewrote Rust. In Rust.

Write Rust — `let mut`, type annotations, `println!`, `vec!`,
`fn main()` — with no borrow checker, no lifetimes, and no ownership
fights. Run it instantly while developing, then build a native binary
for release. Gloss itself is written in Rust, and `gloss build`
compiles your program through Rust. Rust all the way down.

```sh
gloss run examples/rust_style.gloss     # interpreted, instant
gloss build examples/rust_style.gloss   # native binary, rustc -O
./rust_style                            # native binary
```

The implementation is safe, std-only Rust (zero external crates), and the
generated program embeds the same runtime the interpreter uses.

## Supported / unsupported

**Supported**

- `fn main()` entry point, plus top-level scripts and a REPL
- `let`, `let mut`, `const`, `static`, `pub fn`, assignment, compound
  assignment (`+=`, `-=`, `*=`, `/=`, `%=`)
- Type annotations on variables, parameters, and returns — including
  paths, generics, references, lifetimes, tuples, and arrays
- Generic parameter lists and `where` clauses
- `println!`, `format!`, `vec![...]`, `vec![value; count]`
- `if` / `else`, `while`, `for ... in`, ranges (`0..5`, `0..=5`)
- `match` with literal, wildcard, and binding patterns
- Functions, closures, recursion, first-class functions, default
  parameters, tail-expression returns
- Arrays, maps, indexing, dot access, string interpolation
- Pipes (`|>`), `try` / `catch`, `import`
- Built-in standard library: strings, math, collections, file I/O,
  higher-order functions
- `gloss run` for instant execution, `gloss build` for a native binary
  compiled through Rust with `rustc -O`

**Unsupported**

- The borrow checker — removed on purpose
- Lifetimes, ownership, and move semantics as language rules
- Enforced static typing, trait bounds, and generic specialization
- `struct`, `enum`, `impl`, and `trait` definitions
- Methods and `self`
- `mod`, `use`, crates, and Cargo dependencies in Gloss programs
- `async` / `await`, threads, and concurrency
- `unsafe`, raw pointers, and references as values
- Pattern destructuring and match guards
- Iterator adapters such as `.iter().map().collect()`
- Rust macros other than `println!`, `format!`, and `vec!`
- The Rust standard library beyond the Gloss builtins above
- Distinct integer types and character literals
- Nested `import` in `gloss build` (top-level `import` is supported)
- A package manager, formatter, and language server

## Feature tour (v0.2)

This program (`examples/tour.gloss`) exercises interpolation, default
parameters, dot access, pipes, `map`/`filter`/`reduce`, `match`, and
`try`/`catch` in a few lines:

```gloss
let people = [
    {"name": "ana", "age": 31},
    {"name": "bo", "age": 17},
    {"name": "cy", "age": 25}
];

fn greet(name = "world") {
    return "Hello, {name}!";
}

let adults = people
    |> filter(fn(p) { return p.age >= 18; })
    |> map(fn(p) { return upper(p.name); });

print(greet());
print(adults);
print(match len(adults) {
    0 => "none",
    n => "{n} adults"
});

let total = range(1, 5) |> reduce(0, fn(acc, n) { return acc + n; });
print("total = {total}");

try {
    print(total / 0);
} catch err {
    print("caught: {err}");
}
```

Output:

```
Hello, world!
[ANA, CY]
2 adults
total = 10
caught: division by zero
```

## Rust, rewritten in Rust

This is a Gloss program (`examples/rust_style.gloss`):

```rust
fn add(a: i64, b: i64) -> i64 {
    a + b
}

fn main() {
    let mut total: i64 = 0;
    let numbers: Vec<i64> = vec![1, 2, 3, 4];
    for n in numbers {
        total += n;
    }
    println!("total = {}", total);
    println!("add = {:?}", add(total, 32));
}
```

Top-level scripts without a `main` also work. If both top-level
statements and a `main` exist, the statements run first, then `main`
is called.

## Compiling to a native binary

```sh
gloss build program.gloss              # writes ./program
gloss build program.gloss -o app       # choose the output path
gloss build program.gloss --emit-rs program.rs
```

`gloss build` lowers the AST to standalone Rust source — one native
Rust function per Gloss function, locals resolved to lexical bindings,
`try`/`catch` lowered to `Result` — embeds the shared
`gloss_runtime`, writes it to a temporary directory, and invokes
`rustc -O`. The resulting binary needs no Gloss installation; building
needs a Rust toolchain (`rustc` on `PATH`, in `~/.cargo/bin`, or via
`GLOSS_RUSTC`). Top-level `import` is expanded at compile time; nested
imports are rejected with a compile error.

Benchmark the two modes with recursive `fib(30)`:

```sh
cargo build --release
python3 benchmarks/benchmark.py
```

## The same task in Rust and in Gloss

Rust (correct, safe — and ceremony-heavy for a small task):

```rust
fn main() {
    let mut names = vec!["ana", "bo", "cy"];
    names.push("di");
    let loud: Vec<String> = names.iter().map(|n| n.to_uppercase()).collect();
    println!("{:?}", loud);
}
```

Gloss — the same Rust, rewritten in Rust, without the borrow checker:

```rust
fn main() {
    let mut names = vec!["ana", "bo", "cy"];
    push(names, "di");
    let loud = map(names, fn(n) { return upper(n); });
    println!("{:?}", loud);
}
```

Both print the same list: `[ANA, BO, CY, DI]`.

## Features

**Language**

- Variables (`let`, assignment), block scope, `if`/`else`, `while`, `for-in`
- First-class functions, closures, recursion, anonymous `fn` expressions
- **Default parameter values**, evaluated at call time
- **String interpolation**: `"sum = {1 + 2}"`, with `{{` / `}}` for literal braces
- **`match` expressions**: literal patterns, `_` wildcard, binding patterns
- **Pipe operator `|>`**: `x |> f` is `f(x)`; `x |> f(a)` is `f(x, a)`
- **`try`/`catch`**: runtime errors become a catchable message string
- Arrays and maps, index access (`a[i]`, `m["k"]`) and **dot access** (`user.name`)
- **`import "file.gloss"`**: split programs across files
- **Rust syntax**: `let mut`, type annotations, `println!`, `format!`,
  `vec!`, ranges, compound assignment, `fn main()` entry point
- Numbers, strings, booleans, `nil`; arithmetic, comparison, and logic operators

**Standard library (builtins)**

- Output and conversion: `print`, `str`, `num`, `type`, `args`
- Strings: `upper`, `lower`, `trim`, `split`, `join`, `contains`
- Collections: `len`, `push`, `contains`, `map`, `filter`, `reduce`, `range`
- Math: `abs`, `floor`, `ceil`, `round`, `sqrt`, `min`, `max`
- Files: `read_file`, `write_file`

## Syntax summary

```gloss
// Comments start with two slashes.
let name = "Gloss";              // declaration
name = name + "!";               // assignment (declare first with let)

let n = 1 + 2 * 3;               // arithmetic: + - * / %
print(n == 7, n < 10);           // comparison: == != < <= > >=
print(true && !false || false);  // logic: && || !
print("n is {n}");               // interpolation; {{ and }} are literal braces

if n > 5 {
    print("big");
} else if n == 5 {
    print("five");
} else {
    print("small");
}

let i = 0;
while i < 3 { i = i + 1; }

fn fib(k) {                      // functions are first-class values
    if k < 2 { return k; }
    return fib(k - 1) + fib(k - 2);
}
fn greet(who = "world") {        // default parameter values
    return "Hello, {who}!";
}

let label = match n {            // match is an expression
    7 => "lucky",
    0 => "zero",
    _ => "other"
};

let list = [1, 2, 3];            // arrays
list[0] = 10;                    // index assignment
push(list, 4);                   // append in place
for item in list { print(item); }
let doubled = list |> map(fn(v) { return v * 2; });   // pipe + higher-order

let user = {"name": "Ana"};      // maps with string keys
user.age = 30;                   // dot assignment (same as user["age"] = 30)
print(user.name, len(user));     // dot access (same as user["name"])

try {
    print(1 / 0);
} catch err {
    print("caught: {err}");      // err is the error message string
}

import "lib/helpers.gloss";      // run another file in the global scope

let nothing = nil;               // nil value
```

### `import` semantics

`import "path";` reads, parses, and executes the file in the **global**
environment: every function and variable it defines at the top level becomes
available after the import. Relative paths resolve against the directory of
the file doing the importing (for the main script, its own directory; for the
REPL and tests, the interpreter's configured base directory or the current
working directory). Importing a file that is currently being imported —
directly or through a chain — is a runtime error ("import cycle detected")
instead of infinite recursion.

## Installing

Download a prebuilt binary from the
[Releases](https://github.com/superslop/gloss/releases) page — Linux
(x86_64), Windows (x86_64), and macOS (Apple Silicon) builds are attached to
each release. No Rust installation is needed:

```sh
chmod +x gloss-linux-x86_64        # Linux/macOS builds only
./gloss-linux-x86_64 run your-program.gloss
./gloss-linux-x86_64               # start the REPL
```

Or build from source with a Rust toolchain:

```sh
cargo build --release
./target/release/gloss run examples/showcase.gloss
```

## Running

```sh
cargo build
cargo run -- run examples/hello.gloss       # run a file
cargo run -- build examples/rust_style.gloss  # compile a native binary
cargo run -- run examples/tour.gloss        # the v0.2 feature tour
cargo run -- run examples/showcase.gloss    # every feature, deterministic output
cargo run -- run script.gloss a b c         # args() in the program returns ["a", "b", "c"]
cargo run                                   # start the REPL (prompt: gloss> )
cargo run -- --help
```

In the REPL, variables and functions persist between lines, and an error on
one line is reported without ending the session.

## Testing

```sh
cargo test
```

Integration tests in `tests/run_tests.rs` run Gloss source strings through
the library API (`gloss::run_source`) and assert the captured output;
`tests/fixtures/` holds the sample library and import-cycle files used by
the import tests. CI (GitHub Actions, `.github/workflows/ci.yml`) builds,
runs the tests, and diffs the showcase program's output against
`examples/showcase.expected.txt`.

Errors — lex, parse, and runtime — carry a line number, are printed to
stderr, and make `gloss run` exit with a non-zero status.

## Decisions

| Question | Decision |
|---|---|
| Implementation language | Rust |
| Execution route (development) | Tree-walk interpreter |
| Execution route (release) | Transpiler to Rust, then `rustc -O` (`gloss build`) |
| Type annotations | Rust syntax accepted |
| File extension | `.gloss` |
| Values / typing | Dynamic (numbers, strings, booleans, nil, arrays, maps, functions) |
| Memory model exposed to users | None — no lifetimes, no borrow checker, no manual memory |
| Dependencies | None (Rust standard library only) |
| String interpolation (v0.2) | `{expr}` inside strings; full expressions; `{{`/`}}` escape literal braces |
| Pipe precedence (v0.2) | Lowest, left-associative; desugars to a call at parse time |
| Error handling (v0.2) | Runtime errors carry line numbers; `try`/`catch` binds the message string |
| Modules (v0.2) | Path-based `import`, executed in the global environment, cycles are errors |
| Standard library (v0.2) | Batteries included: strings, math, collections, files, higher-order functions |

## Project layout

```
Cargo.toml                  package: gloss 0.3.0, std-only
src/
  main.rs                   CLI: run, build, or the REPL
  lib.rs                    library API (run_source, generate_rust, build_file)
  lexer.rs                  source text -> tokens (incl. interpolation scanning)
  parser.rs                 tokens -> AST (recursive descent, Rust-style syntax)
  ast.rs                    AST node definitions
  interpreter.rs            tree-walk evaluator; imports, output buffer
  environment.rs            chained scopes (closures capture these)
  gloss_runtime.rs          shared runtime: Value, GlossError, builtins;
                            embedded verbatim into generated programs
  codegen_rust.rs           AST -> standalone Rust source
  build.rs                  gloss build: temp dir + rustc -O
  value.rs                  interpreter function payload; runtime re-exports
  error.rs                  GlossError re-export from the runtime
examples/
  hello.gloss               smallest program
  tour.gloss                the v0.2 feature tour from this README
  showcase.gloss            every feature, deterministic output
  showcase.expected.txt     exact expected stdout of the showcase
  rust_style.gloss          Rust-style syntax with fn main()
benchmarks/
  fib.gloss                 recursive fib(30)
  benchmark.py              interpreted vs native timing
tests/
  run_tests.rs              interpreter integration tests
  native_build.rs           interpreted vs native stdout must match
  fixtures/                 mathlib.gloss and the import-cycle pair
.github/workflows/ci.yml    build + test + showcase diff
```

## Roadmap

1. **v0.1 (done):** tree-walk interpreter, CLI, REPL, tests, first release.
2. **v0.2 (done):** core language features and a real standard library.
3. **v0.3 (done):** Rust-style syntax and the transpiler to Rust —
   `gloss build` produces a native binary; see the changelog below.
4. **Later:** more of Rust, rewritten in Rust — `struct`, `enum`,
   `impl`, modules, and enforced static typing.
5. **Later:** a concurrency story (today Gloss is single-threaded).

## Changelog

### v0.3.0

- Rust syntax (non-breaking): `let mut`; type annotations on `let`,
  parameters, and returns (paths, generics, references, lifetimes,
  tuples, and arrays); generic parameter lists and `where` clauses;
  `println!` / `format!` with `{}` and `{:?}`
  placeholders; `vec![...]` and `vec![value; count]`; ranges `0..5` and
  `0..=5`; compound assignment; tail-expression returns; `pub fn`;
  `const` / `static` aliases
- `fn main()` is an automatic entry point when present; top-level
  scripts keep working
- `gloss build <file.gloss> [-o <binary>] [--emit-rs <file.rs>]`:
  transpiles Gloss to standalone Rust (lexical bindings, native
  functions returning `Result<Value, GlossError>`) and compiles it with
  `rustc -O` into a native binary; top-level `import` is expanded at
  compile time
- `Value`, `GlossError`, and the builtin standard library extracted into
  the shared `gloss_runtime`, used by both the interpreter and generated
  programs so semantics cannot drift
- Integration tests asserting identical stdout under `gloss run` and
  `gloss build` for the tour, showcase, and Rust-style examples, plus a
  `fib(30)` benchmark (`benchmarks/benchmark.py`)

### v0.2.0

- String interpolation (`{expr}`, `{{`/`}}` literal braces)
- `match` expressions (literal, wildcard, and binding patterns)
- Pipe operator `|>`
- `try`/`catch` error handling
- Dot access for maps (`user.name`, read and write, chained)
- Default parameter values
- `import` statements with cycle detection
- Standard library expansion: `type`, `str`, `num`, `upper`, `lower`,
  `trim`, `contains`, `split`, `join`, `abs`, `floor`, `ceil`, `round`,
  `sqrt`, `min`, `max`, `range`, `map`, `filter`, `reduce`, `read_file`,
  `write_file`, `args`
- CLI: extra arguments after the script path are exposed via `args()`;
  relative imports resolve against the script's directory

### v0.1.0

- Tree-walk interpreter in Rust: variables, scope, `if`/`while`/`for-in`,
  first-class functions and closures, arrays, maps, `print`/`len`/`push`
- CLI with `run` and REPL, integration tests, CI, prebuilt release binaries

## License

MIT — see [LICENSE](LICENSE).
