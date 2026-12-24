#!/usr/bin/env bash
# TC-RUST-017: rustup installation fails (curl exits 1) → clear error, exit 2
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# No cargo/rustc — Rust absent, triggers rustup install attempt
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

# curl mock: exits 1 (simulating download failure)
printf '#!/bin/sh\necho "curl: connection failed" >&2\nexit 1\n' > "$MOCK_BIN/curl"
chmod +x "$MOCK_BIN/curl"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) \
    && { echo "FAIL: expected non-zero exit when curl fails"; exit 1; } \
    || RC=$?

[ "$RC" -eq 2 ] || { echo "FAIL: exit $RC (expected 2)"; echo "$OUTPUT"; exit 1; }

# Must give a clear error directing to manual install
echo "$OUTPUT" | grep -qi "rustup\.rs\|failed\|manually\|install rust" \
    || { echo "FAIL: error must mention rustup.rs or manual install; got: $OUTPUT"; exit 1; }

echo "PASS: TC-RUST-017"
