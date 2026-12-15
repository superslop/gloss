//! The `gloss` command-line program.
//!
//! Usage:
//! - `gloss run <file.gloss>` — execute a Gloss source file.
//! - `gloss build <file.gloss>` — transpile to Rust and compile a
//!   native binary with `rustc -O`.
//! - `gloss` or `gloss repl` — start an interactive REPL.
//! - `gloss --help` / `gloss --version`.

use std::io::{BufRead, Write};
use std::process::ExitCode;

use gloss::{build_file, BuildOptions, Interpreter};

const HELP: &str = "\
Gloss — Rust rewritten in Rust, without the borrow checker.

USAGE:
    gloss run <file.gloss> [args...]    Execute a Gloss source file;
                                        extra args are visible to the
                                        program through args()
    gloss build <file.gloss> [-o <binary>] [--emit-rs <file.rs>]
                                        Transpile to Rust and compile
                                        a native binary with rustc -O
    gloss repl                Start the interactive REPL
    gloss                     Start the interactive REPL
    gloss --help              Show this help text
    gloss --version           Show the version

In the REPL, variables and functions persist between lines, and an
error on one line does not end the session.
";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();

    match arguments.first().map(|arg| arg.as_str()) {
        None => run_repl(),
        Some("repl") => run_repl(),
        Some("run") => match arguments.get(1) {
            Some(path) => {
                // Everything after the script path belongs to the
                // Gloss program and is exposed via `args()`.
                let script_args: Vec<String> = arguments.iter().skip(2).cloned().collect();
                run_file(path, &script_args)
            }
            None => {
                eprintln!("error: 'gloss run' needs a file path");
                eprintln!("usage: gloss run <file.gloss>");
                ExitCode::from(2)
            }
        },
        Some("build") => build_command(&arguments[1..]),
        Some("--help") | Some("-h") => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Some("--version") | Some("-V") => {
            println!("gloss {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("error: unknown command '{other}'");
            eprintln!("usage: gloss run <file.gloss> | gloss build <file.gloss> | gloss repl | gloss --help");
            ExitCode::from(2)
        }
    }
}

/// Executes one Gloss file. Anything the program printed goes to
/// stdout; any error goes to stderr and the exit code is non-zero.
fn run_file(path: &str, script_args: &[String]) -> ExitCode {
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("error: could not read '{path}': {error}");
            return ExitCode::from(1);
        }
    };

    let mut interpreter = Interpreter::new();
    interpreter.set_args(script_args.to_vec());
    // Relative `import` paths in the script resolve against the
    // script's own directory, not the caller's working directory.
    let script_path = std::path::Path::new(path);
    if let Some(parent) = script_path.parent() {
        if !parent.as_os_str().is_empty() {
            interpreter.set_base_dir(parent.to_path_buf());
        }
    }
    let result = interpreter.interpret(&source);

    // Show whatever the program printed, even if it then failed.
    print!("{}", interpreter.output());
    let _ = std::io::stdout().flush();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

/// The read-eval-print loop. One `Interpreter` is kept for the whole
/// session, so state persists between lines. Errors are reported and
/// the loop continues.
fn run_repl() -> ExitCode {
    println!(
        "Gloss {} — type Gloss code, Ctrl-D to exit.",
        env!("CARGO_PKG_VERSION")
    );

    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut interpreter = Interpreter::new();

    loop {
        print!("gloss> ");
        let _ = std::io::stdout().flush();

        match lines.next() {
            Some(Ok(line)) => {
                if line.trim().is_empty() {
                    continue;
                }
                match interpreter.interpret(&line) {
                    Ok(()) => {
                        print!("{}", interpreter.take_output());
                        let _ = std::io::stdout().flush();
                    }
                    Err(error) => {
                        // Flush anything printed before the error.
                        print!("{}", interpreter.take_output());
                        let _ = std::io::stdout().flush();
                        eprintln!("{error}");
                    }
                }
            }
            Some(Err(error)) => {
                eprintln!("error: could not read input: {error}");
                return ExitCode::from(1);
            }
            None => {
                // End of input (Ctrl-D).
                println!();
                return ExitCode::SUCCESS;
            }
        }
    }
}

/// `gloss build <file.gloss> [-o <binary>] [--emit-rs <file.rs>]`
fn build_command(arguments: &[String]) -> ExitCode {
    let mut input: Option<String> = None;
    let mut options = BuildOptions::default();
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "-o" | "--output" => {
                index += 1;
                match arguments.get(index) {
                    Some(path) => options.output = Some(std::path::PathBuf::from(path)),
                    None => {
                        eprintln!("error: '-o' needs an output path");
                        return ExitCode::from(2);
                    }
                }
            }
            "--emit-rs" => {
                index += 1;
                match arguments.get(index) {
                    Some(path) => options.emit_rs = Some(std::path::PathBuf::from(path)),
                    None => {
                        eprintln!("error: '--emit-rs' needs a file path");
                        return ExitCode::from(2);
                    }
                }
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown build option '{other}'");
                eprintln!("usage: gloss build <file.gloss> [-o <binary>] [--emit-rs <file.rs>]");
                return ExitCode::from(2);
            }
            path => {
                if input.is_some() {
                    eprintln!("error: 'gloss build' takes exactly one file");
                    return ExitCode::from(2);
                }
                input = Some(path.to_string());
            }
        }
        index += 1;
    }

    let input = match input {
        Some(input) => input,
        None => {
            eprintln!("error: 'gloss build' needs a file path");
            eprintln!("usage: gloss build <file.gloss> [-o <binary>] [--emit-rs <file.rs>]");
            return ExitCode::from(2);
        }
    };

    match build_file(std::path::Path::new(&input), &options) {
        Ok(output) => {
            println!("built {}", output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}
