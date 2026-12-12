#!/usr/bin/env bash
# Serialized workspace gate.
#
# Many agents work in this repository at once. Each checkout has its own
# `target/`, but running the full gate (fmt, clippy, the whole test suite,
# rustdoc) in eight checkouts simultaneously exhausts memory and swaps. This
# wrapper takes a machine-wide lock so one gate runs at a time, and caps Cargo
# parallelism so a single gate cannot starve the machine either.
#
# Usage: scripts/gate.sh [--wait-seconds N]
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
lock="${TMPDIR:-/tmp}/rustblox-gate.lock"
wait_seconds=3600

while [[ $# -gt 0 ]]; do
    case "$1" in
        --wait-seconds) wait_seconds="$2"; shift 2 ;;
        *) echo "usage: $0 [--wait-seconds N]" >&2; exit 2 ;;
    esac
done

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
cd "$root"
exec flock --wait "$wait_seconds" "$lock" ./scripts/check.sh
