#!/usr/bin/env bash
# The gate every change must pass before landing. Same as CI.
set -euo pipefail
cd "$(dirname "$0")/.."
if git ls-files --error-unmatch RobloxPlayer >/dev/null 2>&1; then
  echo "error: RobloxPlayer binary is tracked; remove it from the index" >&2; exit 1
fi
# Roblox Lua, ExtraContent and shader references are runtime-only (AGENTS.md); never tracked.
if roblox=$(git ls-files | grep -E '(^|/)(shaders-from-roblox|rbx-corescripts-cache|rbx-assets-cache|ExtraContent|CoreScripts|LuaPackages|CorePackages)/|(^|/)StarterScript\.lua$'); then
  echo "error: Roblox-owned files are tracked; remove them from the index:" >&2
  echo "$roblox" >&2; exit 1
fi
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
RUSTDOCFLAGS="${RUSTDOCFLAGS:--D warnings}" cargo doc --workspace --no-deps --locked
