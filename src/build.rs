//! `gloss build`: transpiles a Gloss file to Rust and compiles it to
//! a native binary with `rustc -O`.
//!
//! The generated `.rs` file is written into a temporary directory and
//! removed after a successful build (kept, with its path reported,
//! when `rustc` fails). `--emit-rs` also copies it to a chosen path
//! for inspection: the joke is only complete if you can read the
//! Rust that Gloss rewrote your Rust into.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::codegen_rust::generate_rust;

static BUILD_COUNTER: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Default, Clone)]
pub struct BuildOptions {
    /// Where the native binary goes. Defaults to the input file's
    /// stem in the current directory.
    pub output: Option<PathBuf>,
    /// Also write the generated Rust source to this path.
    pub emit_rs: Option<PathBuf>,
}

/// Builds `input` into a native binary and returns its path.
pub fn build_file(input: &Path, options: &BuildOptions) -> Result<PathBuf, String> {
    let source = std::fs::read_to_string(input)
        .map_err(|error| format!("could not read '{}': {error}", input.display()))?;
    let base_dir = input
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let generated = generate_rust(&source, base_dir).map_err(|error| error.to_string())?;

    if let Some(emit_rs) = &options.emit_rs {
        if let Some(parent) = emit_rs.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("could not create '{}': {error}", parent.display()))?;
        }
        std::fs::write(emit_rs, &generated)
            .map_err(|error| format!("could not write '{}': {error}", emit_rs.display()))?;
    }

    let output = match &options.output {
        Some(output) => output.clone(),
        None => default_output_path(input),
    };
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create '{}': {error}", parent.display()))?;
    }

    let build_dir = temporary_build_dir();
    std::fs::create_dir_all(&build_dir)
        .map_err(|error| format!("could not create '{}': {error}", build_dir.display()))?;
    let generated_path = build_dir.join("main.rs");
    std::fs::write(&generated_path, &generated)
        .map_err(|error| format!("could not write '{}': {error}", generated_path.display()))?;

    let rustc = find_rustc().ok_or_else(|| {
        "could not find rustc (install a Rust toolchain, or set GLOSS_RUSTC to its path)"
            .to_string()
    })?;
    let result = Command::new(&rustc)
        .arg("--edition=2021")
        .arg("-O")
        .arg("-C")
        .arg("debuginfo=0")
        .arg("-o")
        .arg(&output)
        .arg(&generated_path)
        .output()
        .map_err(|error| format!("could not run '{}': {error}", rustc.display()))?;

    if result.status.success() {
        let _ = std::fs::remove_dir_all(&build_dir);
        Ok(output)
    } else {
        Err(format!(
            "rustc failed to compile the generated Rust code\ngenerated source kept at '{}'\n{}",
            generated_path.display(),
            String::from_utf8_lossy(&result.stderr)
        ))
    }
}

fn default_output_path(input: &Path) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "gloss-program".to_string());
    if cfg!(windows) {
        PathBuf::from(format!("{stem}.exe"))
    } else {
        PathBuf::from(stem)
    }
}

fn temporary_build_dir() -> PathBuf {
    let counter = BUILD_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "gloss-build-{}-{nanos}-{counter}",
        std::process::id()
    ))
}

/// Finds `rustc`: `$GLOSS_RUSTC`, `$RUSTC`, then `PATH`, then the
/// usual rustup location under `$HOME/.cargo/bin`.
fn find_rustc() -> Option<PathBuf> {
    for variable in ["GLOSS_RUSTC", "RUSTC"] {
        if let Ok(path) = std::env::var(variable) {
            if !path.is_empty() {
                return Some(PathBuf::from(path));
            }
        }
    }
    let executable = if cfg!(windows) { "rustc.exe" } else { "rustc" };
    if let Ok(path) = std::env::var("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = directory.join(executable);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let candidate = PathBuf::from(home)
            .join(".cargo")
            .join("bin")
            .join(executable);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
