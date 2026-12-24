#!/usr/bin/env bash
# TC-PATH-014: SHELL=/usr/bin/fish (unknown shell) → falls back to ~/.profile
# The installer does not recognise fish as bash or zsh, so it uses ~/.profile.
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

# Create ~/.profile in FAKE_HOME (but NOT ~/.bashrc or ~/.zshrc)
touch "$FAKE_HOME/.profile"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
# Install dir ($T/usr/bin) is NOT in PATH — PATH section should trigger

OUTPUT=$(PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/usr/bin/fish" \
    ./install.sh -y --user --prefix="$T/usr" 2>&1) && RC=0 || RC=$?

[ "$RC" -eq 0 ] || { echo "FAIL: exit $RC (expected 0)"; echo "$OUTPUT"; exit 1; }

# ~/.profile must contain the export line (fish fell back to ~/.profile)
grep -qF "$T/usr/bin" "$FAKE_HOME/.profile" \
    || { echo "FAIL: export line not found in ~/.profile; fish shell should fall back to ~/.profile"; \
         echo "~/.profile contents:"; cat "$FAKE_HOME/.profile"; exit 1; }

# ~/.bashrc must NOT have been created (only ~/.profile should be used)
[ ! -f "$FAKE_HOME/.bashrc" ] \
    || { echo "FAIL: ~/.bashrc should not have been created for fish shell"; exit 1; }

# ~/.zshrc must NOT have been created
[ ! -f "$FAKE_HOME/.zshrc" ] \
    || { echo "FAIL: ~/.zshrc should not have been created for fish shell"; exit 1; }

echo "PASS: TC-PATH-014"
