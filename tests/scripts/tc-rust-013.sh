#!/usr/bin/env bash
# TC-RUST-013: Non-interactive, Rust absent, rustup absent, curl absent → exit 2
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MIN_PATH=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME" "$MIN_PATH"' EXIT

# Build a minimal PATH with only tools install.sh needs — deliberately EXCLUDING curl
for _bin in bash sh sed grep cat rm mkdir chmod stat touch dirname basename find install printf; do
    _src=$(command -v "$_bin" 2>/dev/null || true)
    [[ -n "$_src" ]] && ln -sf "$_src" "$MIN_PATH/$_bin" 2>/dev/null || true
done
# Ensure mock systemctl is available for installer tests
ln -sf "$MOCK_SYSTEMCTL_DIR/systemctl" "$MIN_PATH/systemctl" 2>/dev/null || true

# Mock make (minimal path)
printf '#!/bin/sh\nexit 0\n' > "$MIN_PATH/make"
chmod +x "$MIN_PATH/make"

# Verify curl is genuinely absent with just MIN_PATH
if PATH="$MIN_PATH" command -v curl >/dev/null 2>&1; then
    echo "SKIP: TC-RUST-013 — could not exclude curl from test environment (curl found at $(PATH="$MIN_PATH" which curl))"
    exit 0
fi

# Verify rustup is also absent
if PATH="$MIN_PATH" command -v rustup >/dev/null 2>&1; then
    echo "SKIP: TC-RUST-013 — could not exclude rustup from test environment"
    exit 0
fi

OUTPUT=$(PATH="$MIN_PATH" HOME="$FAKE_HOME" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected exit 2 when no curl/rustup available"; exit 1; } \
    || RC=$?

[ "$RC" -eq 2 ] || { echo "FAIL: exit $RC (expected 2)"; echo "$OUTPUT"; exit 1; }

# Must direct user to https://rustup.rs
echo "$OUTPUT" | grep -qi "rustup\.rs\|https://rustup\|install rust\|manually" \
    || { echo "FAIL: error must direct user to rustup.rs; got: $OUTPUT"; exit 1; }

echo "PASS: TC-RUST-013"
