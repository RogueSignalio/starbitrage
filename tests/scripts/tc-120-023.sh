#!/usr/bin/env bash
# TC-120-023 (#120 3A) [ANTI-REGR]: the generated passphrase value is NEVER
# printed — zero occurrences of the full value (and its 16-char prefix) in
# stdout, stderr, or the systemctl log across (a) a fresh systemd install,
# (b) a fresh --no-systemd install, and (c) a repeat upgrade.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

assert_no_secret_in() {
    local label="$1" haystack_file="$2" secret="$3"
    local prefix="${secret:0:16}"
    if grep -qF -- "$secret" "$haystack_file"; then
        echo "FAIL: full passphrase leaked into $label"
        exit 1
    fi
    if grep -qF -- "$prefix" "$haystack_file"; then
        echo "FAIL: 16-char passphrase prefix leaked into $label"
        exit 1
    fi
}

run_and_check() {
    local flag="$1" label="$2" home="$3"
    : > "$SYSTEMCTL_LOG"
    PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" HOME="$home" \
        ./install.sh -y $flag --prefix="$T/usr" >"$home/out.combined" 2>&1
    local pass="$home/.config/starbitrage/keystore.pass"
    local secret
    secret=$(cat "$pass")
    assert_no_secret_in "$label stdout/stderr" "$home/out.combined" "$secret"
    assert_no_secret_in "$label systemctl log" "$SYSTEMCTL_LOG" "$secret"
}

# (a) fresh systemd install.
H1=$(mktemp -d)
run_and_check "" "fresh systemd" "$H1"

# (b) fresh --no-systemd install.
H2=$(mktemp -d)
run_and_check "--no-systemd" "fresh non-systemd" "$H2"

# (c) repeat upgrade into the same HOME (idempotency leg).
run_and_check "" "repeat upgrade" "$H1"

rm -rf "$H1" "$H2"
echo "PASS: TC-120-023"