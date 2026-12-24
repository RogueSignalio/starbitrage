#!/usr/bin/env bash
# TC-120-022 (#120 3A) [ADV][BVA]: the passphrase creator is FAIL-CLOSED on
# a SHORT (<32-byte) entropy read that itself exits 0 (silent truncation
# past pipefail) — a mocked `head -c 32 /dev/urandom` yielding exactly 16
# random bytes.  Both the systemd and --no-systemd installs exit non-zero
# with the byte-count mismatch, and nothing is installed.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
MOCK_HEAD_DIR=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$MOCK_HEAD_DIR" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock head: `head -c 32 /dev/urandom` yields exactly 16 random bytes
# (delegating to the real head with -c 16) and exits 0 — a silent short
# read that pipefail alone cannot catch.
printf '#!/usr/bin/env bash\nif [[ "$1" = "-c" && "$2" = "32" && "$3" = "/dev/urandom" ]]; then\n    exec /usr/bin/head -c 16 /dev/urandom\nfi\nexec /usr/bin/head "$@"\n' > "$MOCK_HEAD_DIR/head"
chmod +x "$MOCK_HEAD_DIR/head"

run_short_leg() {
    local flag="$1"
    local H
    H=$(mktemp -d)
    : > "$SYSTEMCTL_LOG"
    set +e
    PATH="$MOCK_HEAD_DIR:$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" HOME="$H" \
        ./install.sh -y $flag --prefix="$T/usr" >"$H/install.out" 2>&1
    local rc=$?
    set -e
    [ "$rc" -eq 2 ] || { echo "FAIL: $flag leg exit $rc != 2 (a weak 128-bit passphrase may have been installed)"; cat "$H/install.out"; rm -rf "$H"; exit 1; }
    grep -qE 'short entropy read \(16 bytes != 32\)' "$H/install.out" \
        || { echo "FAIL: $flag leg missing byte-count mismatch error"; cat "$H/install.out"; rm -rf "$H"; exit 1; }
    [ ! -e "$H/.config/starbitrage/keystore.pass" ] || { echo "FAIL: $flag leg created keystore.pass"; rm -rf "$H"; exit 1; }
    if compgen -G "$H/.config/starbitrage/*.tmp" > /dev/null; then
        echo "FAIL: $flag leg left a .tmp"; rm -rf "$H"; exit 1
    fi
    [ ! -e "$H/.config/systemd/user/sbd.service.d/passphrase.conf" ] \
        || { echo "FAIL: $flag leg created passphrase.conf"; rm -rf "$H"; exit 1; }
    if grep -qE '^systemctl --user (enable|start)' "$SYSTEMCTL_LOG"; then
        echo "FAIL: $flag leg enabled/started sbd.service"
        rm -rf "$H"
        exit 1
    fi
    rm -rf "$H"
}

run_short_leg ""                # systemd path
run_short_leg "--no-systemd"    # non-systemd path

echo "PASS: TC-120-022"