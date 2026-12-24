#!/usr/bin/env bash
# TC-PATH-008: rc file already contains the export line → do NOT add a duplicate
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Pre-populate .bashrc with the export line (simulate prior install run)
printf '# Added by starbitrage installer\nexport PATH="%s/bin:$PATH"\n' "$T/usr" \
    > "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# Exactly one export line (no duplicate)
COUNT=$(grep -c "$T/usr/bin" "$FAKE_HOME/.bashrc" || true)
[ "$COUNT" -eq 1 ] \
    || { echo "FAIL: expected 1 export line, found $COUNT"; cat "$FAKE_HOME/.bashrc"; exit 1; }

echo "PASS: TC-PATH-008"
