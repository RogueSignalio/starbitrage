#!/usr/bin/env bash
# TC-PRE-001: Missing Rust toolchain (cargo) with no way to auto-install → exit code 2
#
# Updated for Issue #11: install.sh now auto-installs via rustup when cargo is absent
# in non-interactive mode. This test verifies the fallback error path — when Rust is
# missing AND neither rustup nor curl is available — exit 2 with guidance to rustup.rs.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MIN_PATH=$(mktemp -d)
trap 'rm -rf \"$T\" \"$MIN_PATH\" \"$FAKE_HOME\"' EXIT

# Build a minimal PATH: exclude curl (and rustup) to trigger the fallback error path.
# install.sh needs: bash, sed, grep, cat, rm, mkdir, chmod, stat, dirname, basename.
for _bin in bash sh sed grep awk cat rm mkdir chmod stat touch dirname basename find install; do
    _src=$(command -v "$_bin" 2>/dev/null || true)
    [[ -n "$_src" ]] && ln -sf "$_src" "$MIN_PATH/$_bin" 2>/dev/null || true
done
# Ensure mock systemctl is available for installer tests
ln -sf "$MOCK_SYSTEMCTL_DIR/systemctl" "$MIN_PATH/systemctl" 2>/dev/null || true
printf '#!/bin/sh\nexit 0\n' > "$MIN_PATH/make"
chmod +x "$MIN_PATH/make"

# Sanity check: curl must genuinely be absent from MIN_PATH
if PATH="$MIN_PATH" command -v curl >/dev/null 2>&1; then
    echo "SKIP: TC-PRE-001 — could not exclude curl from test PATH"
    exit 0
fi

OUTPUT=$(PATH="$MIN_PATH" ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected exit 2 when cargo absent and curl unavailable"; exit 1; } || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: exit code $RC (expected 2) for missing cargo/curl"; exit 1; }
echo "$OUTPUT" | grep -qi "cargo\|rust" || { echo "FAIL: error should mention cargo/Rust"; exit 1; }
echo "$OUTPUT" | grep -qi "rustup\.rs\|install rust\|manually" || { echo "FAIL: no install hint in output"; exit 1; }

echo "PASS: TC-PRE-001"
