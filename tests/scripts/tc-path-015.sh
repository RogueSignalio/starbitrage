#!/usr/bin/env bash
# TC-PATH-015: Custom --prefix=$HOME/myapp → rc export uses correct bin dir ($HOME/myapp/bin),
# not the default ~/.local/bin.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

# Mock cargo + rustc (Rust ok — version check passes)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Custom prefix: $FAKE_HOME/myapp
CUSTOM_PREFIX="$FAKE_HOME/myapp"
EXPECTED_BIN_DIR="$CUSTOM_PREFIX/bin"

# Create ~/.bashrc in FAKE_HOME (bash shell)
touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $CUSTOM_PREFIX/bin is NOT in PATH — PATH section should trigger

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$CUSTOM_PREFIX" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# ~/.bashrc must contain the export line for the CUSTOM bin dir
grep -qF "$EXPECTED_BIN_DIR" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line for '$EXPECTED_BIN_DIR' not found in ~/.bashrc"; \
         echo "~/.bashrc contents:"; cat "$FAKE_HOME/.bashrc"; exit 1; }

# Must NOT contain the default ~/.local/bin path (only custom prefix should appear)
grep -qF ".local/bin" "$FAKE_HOME/.bashrc" \
    && { echo "FAIL: ~/.bashrc should use custom prefix path, not default ~/.local/bin"; \
         cat "$FAKE_HOME/.bashrc"; exit 1; } || true

echo "PASS: TC-PATH-015"
