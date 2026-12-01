#!/bin/sh
# Release build against the fork tag pinned in Cargo.toml.
set -e
cd "$(dirname "$0")/.."
# no gcc/clang: zig is the C toolchain
if ! command -v gcc >/dev/null && ! command -v clang >/dev/null; then
    set -a && . ./.env.example && set +a
fi
cargo build --release
echo "built target/release/tbrowse"
