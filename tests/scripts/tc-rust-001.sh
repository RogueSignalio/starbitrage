#!/usr/bin/env bash
# TC-RUST-001: Rust >= 1.85 already present — no rustup interaction, install proceeds
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo (ok)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Mock rustc — version 1.86.0 (above MSRV)
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock make that installs a mock sbd and records it was called.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# rustup must NOT be mentioned in output
echo "$OUTPUT" | grep -qi "rustup\|msrv\|1\.85\|toolchain" \
    && { echo "FAIL: unexpected rustup/version mention in output: $OUTPUT"; exit 1; } || true

# make must have been called (install proceeded)
[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called"; exit 1; }

echo "PASS: TC-RUST-001"
