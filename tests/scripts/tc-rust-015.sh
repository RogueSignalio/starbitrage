#!/usr/bin/env bash
# TC-RUST-015: Rust not on PATH — interactive — user declines rustup offer → exit 2
# NOTE: Requires TTY simulation via 'expect'. Skipped if expect is unavailable.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

if ! command -v expect >/dev/null 2>&1; then
    echo "SKIP: TC-RUST-015 requires 'expect' for TTY simulation (not available)"
    exit 0
fi

MOCK_BIN=$(mktemp -d)
T=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$T" "$FAKE_HOME"' EXIT

# No cargo, no rustc, no curl in MOCK_BIN (Rust absent, no auto-installer)
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

SAFE_PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
INSTALL_SH="$(pwd)/install.sh"

# expect script: spawns install.sh, supplies empty prefix/game-dir/data-dir
# by pressing Enter, then answers 'n' to the rustup offer
RC=0
expect - <<EXPECTEOF || RC=$?
set timeout 15
spawn env PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$SAFE_PATH" HOME="$FAKE_HOME" SHELL="/bin/bash" \
    bash "$INSTALL_SH" --user --prefix="$T/usr"
expect {
    -re {(?i)(install via rustup|Rust not found).*\[Y/n\]} {
        send "n\r"
        exp_continue
    }
    -re {\[.*\]:} {
        send "\r"
        exp_continue
    }
    eof
}
catch wait result
set ec [lindex \$result 3]
if {\$ec != 2} {
    puts "FAIL: exit \$ec (expected 2)"
    exit 1
}
EXPECTEOF

[ "$RC" -eq 0 ] || { echo "FAIL: expect script returned $RC"; exit 1; }

echo "PASS: TC-RUST-015"
