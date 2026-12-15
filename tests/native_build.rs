//! Integration tests for the Gloss-to-Rust transpiler.
//!
//! Each test runs an example under the interpreter (`gloss run`) and
//! as a native binary (`gloss build`, which transpiles to Rust and
//! invokes `rustc -O`), then asserts identical stdout.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn gloss_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gloss"))
}

fn repo_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn temp_dir(test_name: &str) -> PathBuf {
    let counter = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "gloss-native-test-{}-{test_name}-{counter}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_ok(program: &Path, arguments: &[&Path]) -> String {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .unwrap_or_else(|error| panic!("could not run {}: {error}", program.display()));
    assert!(
        output.status.success(),
        "{} {:?} failed with {}\nstdout:\n{}\nstderr:\n{}",
        program.display(),
        arguments,
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // Normalize line endings: Windows checkouts may give the
    // expected-output file CRLF while program output uses LF.
    String::from_utf8(output.stdout)
        .expect("stdout is UTF-8")
        .replace("\r\n", "\n")
}

/// Runs `source_file` interpreted and compiled; asserts the outputs
/// match and returns the shared stdout.
fn assert_same_output(source_file: &Path, test_name: &str) -> String {
    let gloss = gloss_bin();
    let interpreted = run_ok(&gloss, &[Path::new("run"), source_file]);

    let dir = temp_dir(test_name);
    let binary = dir.join(if cfg!(windows) {
        "program.exe"
    } else {
        "program"
    });
    run_ok(
        &gloss,
        &[Path::new("build"), source_file, Path::new("-o"), &binary],
    );
    let native = run_ok(&binary, &[]);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        interpreted,
        native,
        "interpreted and native output differ for {}",
        source_file.display()
    );
    interpreted
}

#[test]
fn tour_matches_native() {
    let output = assert_same_output(&repo_path("examples/tour.gloss"), "tour");
    assert_eq!(
        output,
        "Hello, world!\n[ANA, CY]\n2 adults\ntotal = 10\ncaught: division by zero\n"
    );
}

#[test]
fn showcase_matches_native() {
    let output = assert_same_output(&repo_path("examples/showcase.gloss"), "showcase");
    let expected = std::fs::read_to_string(repo_path("examples/showcase.expected.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(output, expected);
}

#[test]
fn rust_style_matches_native() {
    let output = assert_same_output(&repo_path("examples/rust_style.gloss"), "rust-style");
    assert_eq!(
        output,
        "total = 10\nadd = 42\nrepeated = [7, 7, 7]\ni = 0\ni = 1\ni = 2\n"
    );
}

#[test]
fn top_level_import_is_expanded_at_build_time() {
    let dir = temp_dir("import");
    std::fs::write(
        dir.join("lib.gloss"),
        "fn double(n: i64) -> i64 { n * 2 }\nlet library_name = \"lib\";\n",
    )
    .unwrap();
    let main = dir.join("main.gloss");
    std::fs::write(
        &main,
        "import \"lib.gloss\";\nfn main() { println!(\"{} {}\", library_name, double(21)); }\n",
    )
    .unwrap();
    let output = assert_same_output(&main, "import-main");
    assert_eq!(output, "lib 42\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn generated_rust_is_standalone_and_lexical() {
    let generated = gloss::generate_rust(
        "fn add(a: i64, b: i64) -> i64 { a + b }\nfn main() { println!(\"{}\", add(1, 2)); }",
        None,
    )
    .expect("code generation should succeed");
    // The runtime is embedded, functions are native Rust functions
    // returning Result, and locals are lexical cells — no
    // interpreter Environment hash maps in generated code.
    assert!(generated.contains("pub struct Runtime"), "{generated}");
    assert!(generated.contains("fn gloss_function_"), "{generated}");
    assert!(
        generated.contains("Result<Value, GlossError>"),
        "{generated}"
    );
    assert!(generated.contains("read_cells"), "{generated}");
    assert!(!generated.contains("Environment"), "{generated}");
}
