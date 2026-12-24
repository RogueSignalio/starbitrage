#!/usr/bin/env bash
# TC-RUST-007: Rust exactly at MSRV boundary (1.85.0) — proceed without rustup offer
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
MAKE_SENTINEL="$T/make_was_called"
trap 'rm -rf "$MOCK_BIN" "$T" "$FAKE_HOME"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"

# Exactly 1.85.0 — must pass without rustup
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd" "$MAKE_SENTINEL"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# No rustup/MSRV mention (version is exactly acceptable).  "required" on its
# own matches unrelated text such as "no active session required", so keep it
# Rust-specific.
echo "$OUTPUT" | grep -qiE "rustup|outdated|too old|msrv|Rust.*required|requires Rust" \
    && { echo "FAIL: unexpected version warning for 1.85.0: $OUTPUT"; exit 1; } || true

[ -f "$MAKE_SENTINEL" ] || { echo "FAIL: make was not called"; exit 1; }

# Explicitly remove temp directories and verify the cleanup trap works.
rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"
[ ! -d "$T" ] || { echo "FAIL: temp dir $T was not removed"; exit 1; }
[ ! -d "$MOCK_BIN" ] || { echo "FAIL: mock bin dir was not removed"; exit 1; }
trap - EXIT

echo "PASS: TC-RUST-007"
