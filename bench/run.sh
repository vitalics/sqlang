#!/usr/bin/env bash
# Reproduce docs/benchmark.md: clone vite at a pinned commit, build, measure.
set -euo pipefail
cd "$(dirname "$0")/.."
VITE_REF=14c7399
DIR=target/bench/vite
if [ ! -d "$DIR" ]; then
  git clone -q https://github.com/vitejs/vite.git "$DIR"
fi
git -C "$DIR" checkout -q "$VITE_REF"
cargo build --release -q
python3 bench/bench.py "$DIR" "$PWD/target/release/sqlang"
