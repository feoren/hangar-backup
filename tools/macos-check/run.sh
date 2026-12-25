#!/bin/bash
# Checks the agent and the icon for macOS on Linux: code only macOS compiles is type-checked and
# linted on every push, without waiting for one of GitHub's Macs. Nothing is linked and no test
# runs; the weekly CI run on a Mac does that. Needs python3 with ziglang (requirements.txt here).
#
#   bash tools/macos-check/run.sh
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
cd "$here/../.."
target=aarch64-apple-darwin
rustup target add "$target"
export CC_aarch64_apple_darwin="$here/zig-cc"
export AR_aarch64_apple_darwin="$here/zig-ar"
# The cc crate would ask xcrun for it.
export SDKROOT=/
cargo clippy --locked --target "$target" -p hangar-backup-agent -p hangar-backup-tray --all-targets -- -D warnings
