#!/usr/bin/env bash
# TC-PATH-103: Bare "Run 'tw --help'" is absent (or accompanied by PATH guidance) when PATH was updated
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc 2025-01-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"
touch "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# $T/usr/bin is NOT in SAFE_PATH → PATH section will trigger
OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC"; echo "$OUTPUT"; exit 1; }

# The bare "Run 'tw --help'" message must be gone OR conditioned on PATH guidance.
# Fail only if the bare message appears WITHOUT any surrounding path guidance.
if echo "$OUTPUT" | grep -qF "Run 'tw --help'" && \
   ! echo "$OUTPUT" | grep -qiE 'new terminal|open a new|source.*rc|full path|/usr/bin/tw'; then
    echo "FAIL: bare 'Run tw --help' present without PATH guidance"
    echo "$OUTPUT"
    exit 1
fi
echo "PASS: TC-PATH-103"
