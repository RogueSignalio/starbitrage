#!/usr/bin/env bash
# TC-PATH-105: No spurious new-terminal guidance when install dir is already on PATH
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

# $T/usr/bin IS on PATH → PATH section must be suppressed
SAFE_PATH="$T/usr/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC"; echo "$OUTPUT"; exit 1; }

# When PATH already includes the install dir, the installer should NOT
# mention "new terminal" or "source" — no PATH update was needed.
echo "$OUTPUT" | grep -qiE 'new terminal|open a new|source.*rc' \
    && { echo "FAIL: spurious new-terminal message when PATH already set"; echo "$OUTPUT"; exit 1; }
echo "PASS: TC-PATH-105"
