#!/usr/bin/env bash
# TC-INT-003: --dry-run with Rust absent — Rust prereq check is skipped entirely
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# No cargo/rustc in MOCK_BIN — Rust is absent
# No curl/rustup either
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --dry-run --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0 for dry-run)"; echo "$OUTPUT"; exit 1; }

# Must print the dry-run make command
echo "$OUTPUT" | grep -qi "\[dry-run\]\|would execute" \
    || { echo "FAIL: dry-run output not found; got: $OUTPUT"; exit 1; }

# make must NOT have been called (dry-run is a no-op)
# (mock make was in MOCK_BIN but it only runs if eval'd by install.sh)
# Verify by checking no real side effects: $FAKE_HOME/.bashrc should be untouched
[ ! -f "$FAKE_HOME/.bashrc" ] \
    || { echo "FAIL: .bashrc should not have been created during dry-run"; exit 1; }

# No Rust-related error output (Rust check was skipped)
echo "$OUTPUT" | grep -qi "cargo not found\|toolchain.*not found\|rustup" \
    && { echo "FAIL: dry-run should skip Rust prereq check; got: $OUTPUT"; exit 1; } || true

echo "PASS: TC-INT-003"
