#!/usr/bin/env bash
# TC-PATH-006: System-wide install (--system) → skip PATH modification entirely
# Requires EUID=0 (root). Skipped if not running as root.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

if [[ "$EUID" -ne 0 ]]; then
    echo "SKIP: TC-PATH-006 requires EUID=0 (run as root or in a root container)"
    exit 0
fi

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf \"$MOCK_BIN\" \"$T\" \"$FAKE_HOME\"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.86.0 (abc1234 2025-06-01)"\nexit 0\n' \
    > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

# System install as root — no privilege escalation needed
OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    ./install.sh -y --system --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# No rc file should have been modified
[ ! -f "$FAKE_HOME/.bashrc" ] \
    || grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc" \
    && { echo "FAIL: .bashrc must not be modified for system install"; exit 1; } || true

[ ! -f "$FAKE_HOME/.zshrc" ] \
    || grep -qF "$T/usr/bin" "$FAKE_HOME/.zshrc" \
    && { echo "FAIL: .zshrc must not be modified for system install"; exit 1; } || true

[ ! -f "$FAKE_HOME/.profile" ] \
    || grep -qF "$T/usr/bin" "$FAKE_HOME/.profile" \
    && { echo "FAIL: .profile must not be modified for system install"; exit 1; } || true

echo "PASS: TC-PATH-006"
