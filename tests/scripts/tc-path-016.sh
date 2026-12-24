#!/usr/bin/env bash
# TC-PATH-016: rc file exists but is not writable → warn, install still completes, exit 0
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'chmod 644 \"$FAKE_HOME/.bashrc\" 2>/dev/null || true; rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Create read-only .bashrc
touch "$FAKE_HOME/.bashrc"
chmod 444 "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

# Install must SUCCEED despite rc write failure
[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0 — rc write failure is non-fatal)"; echo "$OUTPUT"; exit 1; }

# Output must warn about rc modification failure
echo "$OUTPUT" | grep -qi "warn\|could not write\|not updated\|manual\|PATH" \
    || { echo "FAIL: must warn about rc write failure; got: $OUTPUT"; exit 1; }

# .bashrc must NOT contain the export line (write failed)
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    && { echo "FAIL: .bashrc should not have been modified (it was read-only)"; exit 1; } || true

echo "PASS: TC-PATH-016"
