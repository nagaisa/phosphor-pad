#!/bin/sh
# Builds Phosphor and its plugins, then runs it here. Ctrl+R in this window restarts it after another build.
set -e
cd "$(dirname "$0")"
PATH="$PATH:$HOME/.cargo/bin"
cargo build --release
exec ./target/release/phosphor "$@"
