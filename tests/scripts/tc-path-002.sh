#!/usr/bin/env bash
# TC-PATH-002: Install dir not on PATH — non-interactive, SHELL=zsh → auto-add export to ~/.zshrc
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

# Create empty ~/.zshrc
touch "$FAKE_HOME/.zshrc"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/zsh" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# ~/.zshrc must contain the export
grep -qF "$T/usr/bin" "$FAKE_HOME/.zshrc" \
    || { echo "FAIL: export line not found in .zshrc"; cat "$FAKE_HOME/.zshrc"; exit 1; }

# ~/.bashrc must NOT contain the install dir path (zsh should use .zshrc)
if [[ -f "$FAKE_HOME/.bashrc" ]] && grep -qF "$T/usr/bin" "$FAKE_HOME/.bashrc"; then
    echo "FAIL: .bashrc should not have been modified when SHELL=zsh"
    exit 1
fi

echo "PASS: TC-PATH-002"
