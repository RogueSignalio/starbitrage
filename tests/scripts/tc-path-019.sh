#!/usr/bin/env bash
# TC-PATH-019: Sourcing rc file fails (syntax error in rc) → install still succeeds, exit 0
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

# Create .bashrc with a parse-level syntax error at the top (causes source to fail)
# Use 'if then' which bash rejects before executing ANY commands in the file.
printf 'if then\n# existing config above this\n' > "$FAKE_HOME/.bashrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

# Install must SUCCEED despite source failure
[ "$RC" -eq 0 ] \
    || { echo "FAIL: exit $RC (expected 0 — source failure is non-fatal)"; echo "$OUTPUT"; exit 1; }

# Output must warn about source failure
echo "$OUTPUT" | grep -qi "warn\|could not source\|syntax\|PATH may not\|source" \
    || { echo "FAIL: must warn about source failure; got: $OUTPUT"; exit 1; }

# .bashrc must still have the export line appended (the write succeeded, only source failed)
grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    || { echo "FAIL: export line should be present in .bashrc even though source failed"; cat "$FAKE_HOME/.bashrc"; exit 1; }

echo "PASS: TC-PATH-019"
