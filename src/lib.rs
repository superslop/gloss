//! Gloss — Rust rewritten in Rust, without the borrow checker.
//!
//! Gloss is a small programming language implemented in Rust that
//! removes Rust's user-facing pain points from the code you write:
//! no lifetimes, no borrow checker, no trait bounds. It accepts
//! Rust-style syntax (`let mut`, type annotations, `println!`,
//! `vec!`, `fn main()`) and runs two ways:
//!
//! - interpreted, for instant iteration (`gloss run`), and
//! - transpiled to Rust and compiled to a native binary
//!   (`gloss build`), for release.
//!
//! Everything is being rewritten in Rust. So we rewrote Rust. In
//! Rust. Quick start:
//!
//! ```no_run
//! let output = gloss::run_source("print(1 + 2);").unwrap();
//! assert_eq!(output, "3\n");
//! ```

pub mod ast;
pub mod build;
pub mod codegen_rust;
pub mod environment;
pub mod error;
pub mod gloss_runtime;
pub mod interpreter;
pub mod lexer;
pub mod parser;
pub mod value;

pub use build::{build_file, BuildOptions};
pub use codegen_rust::generate_rust;
pub use error::GlossError;
pub use interpreter::Interpreter;
pub use value::Value;

/// Runs a chunk of Gloss source in a fresh interpreter and returns
/// everything the program printed.
pub fn run_source(source: &str) -> Result<String, GlossError> {
    let mut interpreter = Interpreter::new();
    interpreter.interpret(source)?;
    Ok(interpreter.take_output())
}

/// Runs Gloss source with a base directory for relative `import`
/// paths (the directory of the main script, when there is one).
pub fn run_source_in_dir(source: &str, base_dir: &std::path::Path) -> Result<String, GlossError> {
    let mut interpreter = Interpreter::new();
    interpreter.set_base_dir(base_dir.to_path_buf());
    interpreter.interpret(source)?;
    Ok(interpreter.take_output())
}
