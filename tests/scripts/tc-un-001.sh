#!/usr/bin/env bash
# TC-UN-001: Uninstall does NOT remove ~/.starbitrage/
set -euo pipefail
cd "$(dirname "$0")/../.."
H=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf "$H" "$T"' EXIT

# Pre-capture toolchain dirs before overriding HOME (bash evaluates left-to-right
# in inline assignments so HOME override affects CARGO_HOME expansion below).
REAL_CARGO="${CARGO_HOME:-$HOME/.cargo}"
REAL_RUSTUP="${RUSTUP_HOME:-$HOME/.rustup}"

# Install with isolated HOME so ~/.starbitrage/ is created there
HOME="$H" CARGO_HOME="$REAL_CARGO" RUSTUP_HOME="$REAL_RUSTUP" \
  make install PREFIX="$T/usr" >/dev/null 2>&1

# Create a sentinel DB file
mkdir -p "$H/.starbitrage"
echo "game_data" > "$H/.starbitrage/starbitrage.db"

# Uninstall
HOME="$H" make uninstall PREFIX="$T/usr" >/dev/null 2>&1

# Binary should be gone
[ ! -e "$T/usr/bin/sb" ] || { echo "FAIL: binary still present after uninstall"; exit 1; }

# DB must be intact
[ -f "$H/.starbitrage/starbitrage.db" ] || { echo "FAIL: starbitrage.db was removed by uninstall"; exit 1; }
CONTENT=$(cat "$H/.starbitrage/starbitrage.db")
[ "$CONTENT" = "game_data" ] || { echo "FAIL: starbitrage.db was modified"; exit 1; }

echo "PASS: TC-UN-001"
