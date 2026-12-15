#!/usr/bin/env python3
"""Benchmark Gloss interpreted vs Gloss built as a native binary.

Builds benchmarks/fib.gloss with `gloss build` (transpile to Rust,
then `rustc -O`), then times `gloss run` against the native binary
and verifies both print the same output.

Usage:
    cargo build --release
    python3 benchmarks/benchmark.py [--runs N] [--gloss PATH]
"""

import argparse
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent


def timed(command, runs):
    best = None
    output = None
    for _ in range(runs):
        start = time.perf_counter()
        result = subprocess.run(command, capture_output=True, text=True)
        elapsed = time.perf_counter() - start
        if result.returncode != 0:
            sys.exit(f"command failed: {' '.join(map(str, command))}\n{result.stderr}")
        output = result.stdout
        best = elapsed if best is None else min(best, elapsed)
    return best, output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=1, help="runs per side (best time wins)")
    parser.add_argument(
        "--gloss",
        default=os.environ.get("GLOSS_BIN", str(REPO / "target" / "release" / "gloss")),
        help="path to the gloss binary (default: target/release/gloss)",
    )
    parser.add_argument(
        "--program",
        default=str(REPO / "benchmarks" / "fib.gloss"),
        help="Gloss program to benchmark",
    )
    args = parser.parse_args()

    gloss = Path(args.gloss)
    if not gloss.is_file():
        sys.exit(f"gloss binary not found at {gloss}; run `cargo build --release` first")

    with tempfile.TemporaryDirectory(prefix="gloss-benchmark-") as tmp:
        native = Path(tmp) / ("fib-native.exe" if os.name == "nt" else "fib-native")
        build = subprocess.run(
            [str(gloss), "build", args.program, "-o", str(native)],
            capture_output=True,
            text=True,
        )
        if build.returncode != 0:
            sys.exit(f"gloss build failed:\n{build.stderr}")

        interpreted_time, interpreted_output = timed(
            [str(gloss), "run", args.program], args.runs
        )
        native_time, native_output = timed([str(native)], args.runs)

    if interpreted_output != native_output:
        sys.exit(
            "output mismatch:\n"
            f"  interpreted: {interpreted_output!r}\n"
            f"  native:      {native_output!r}"
        )

    print(f"program:     {args.program}")
    print(f"output:      {interpreted_output.strip()}")
    print(f"interpreted: {interpreted_time:.3f}s (best of {args.runs})")
    print(f"native:      {native_time:.3f}s (best of {args.runs})")
    if native_time > 0:
        print(f"speedup:     {interpreted_time / native_time:.1f}x")


if __name__ == "__main__":
    main()
