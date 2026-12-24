#!/usr/bin/env bash
# TC-88-001: Fresh install creates ~/.config/starbitrage at mode 700.
# Derivation: AC§88 bullet "~/.config/starbitrage/ with mode 700".
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Mock make so the test never builds real binaries; mock sbd satisfies the
# post-install executable check in install.sh.
sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

[ -d "$FAKE_HOME/.config/starbitrage" ] || { echo "FAIL: ~/.config/starbitrage not created"; exit 1; }
MODE=$(stat -c "%a" "$FAKE_HOME/.config/starbitrage")
[ "$MODE" = "700" ] || { echo "FAIL: mode is $MODE, expected 700"; exit 1; }

echo "PASS: TC-88-001"
