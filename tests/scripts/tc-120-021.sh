#!/usr/bin/env bash
# TC-120-021 (#120 3A) [ADV][BVA]: the passphrase creator is FAIL-CLOSED on
# a 0-byte entropy read — both exit-0 (silent EOF) and exit-1 (read error)
# mocked `head -c 32 /dev/urandom` legs, on BOTH the systemd and
# --no-systemd paths: every invocation exits non-zero (2) with an explicit
# entropy error on stderr and leaves NO keystore.pass, NO .tmp, NO
# passphrase.conf, and NEVER enables/starts sbd.service.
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

# make_mock_head <leg>: intercept `head -c 32 /dev/urandom`.
#   leg A (silent): exit 0 with ZERO bytes.
#   leg B (error):  exit 1.
# All other invocations delegate to the real /usr/bin/head.
make_mock_head() {
    local leg="$1"
    if [[ "$leg" = "A" ]]; then
        printf '#!/usr/bin/env bash\nif [[ "$1" = "-c" && "$2" = "32" && "$3" = "/dev/urandom" ]]; then\n    exit 0\nfi\nexec /usr/bin/head "$@"\n' > "$MOCK_HEAD_DIR/head"
    else
        printf '#!/usr/bin/env bash\nif [[ "$1" = "-c" && "$2" = "32" && "$3" = "/dev/urandom" ]]; then\n    exit 1\nfi\nexec /usr/bin/head "$@"\n' > "$MOCK_HEAD_DIR/head"
    fi
    chmod +x "$MOCK_HEAD_DIR/head"
}

# run_failclosed_leg <leg> <systemd-flag>: fresh sandbox, expect exit 2 +
# entropy error + nothing created + no enable/start.
run_failclosed_leg() {
    local leg="$1" flag="$2"
    make_mock_head "$leg"
    local H
    H=$(mktemp -d)
    : > "$SYSTEMCTL_LOG"
    set +e
    PATH="$MOCK_HEAD_DIR:$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" HOME="$H" \
        ./install.sh -y $flag --prefix="$T/usr" >"$H/install.out" 2>&1
    local rc=$?
    set -e
    [ "$rc" -ne 0 ] || { echo "FAIL: leg $leg $flag install exited 0 (weak install accepted)"; cat "$H/install.out"; rm -rf "$H"; exit 1; }
    [ "$rc" -eq 2 ] || { echo "FAIL: leg $leg $flag exit $rc != 2"; rm -rf "$H"; exit 1; }
    grep -qiE 'entropy|urandom|refusing to install' "$H/install.out" \
        || { echo "FAIL: leg $leg $flag missing explicit entropy error"; cat "$H/install.out"; rm -rf "$H"; exit 1; }
    [ ! -e "$H/.config/starbitrage/keystore.pass" ] || { echo "FAIL: leg $leg $flag created keystore.pass"; rm -rf "$H"; exit 1; }
    if compgen -G "$H/.config/starbitrage/*.tmp" > /dev/null; then
        echo "FAIL: leg $leg $flag left a .tmp"; rm -rf "$H"; exit 1
    fi
    [ ! -e "$H/.config/systemd/user/sbd.service.d/passphrase.conf" ] \
        || { echo "FAIL: leg $leg $flag created passphrase.conf"; rm -rf "$H"; exit 1; }
    if grep -qE '^systemctl --user (enable|start)' "$SYSTEMCTL_LOG"; then
        echo "FAIL: leg $leg $flag enabled/started sbd.service"
        rm -rf "$H"
        exit 1
    fi
    rm -rf "$H"
}

run_failclosed_leg "A" ""                # silent EOF, systemd path
run_failclosed_leg "A" "--no-systemd"   # silent EOF, non-systemd path
run_failclosed_leg "B" ""                # read error, systemd path
run_failclosed_leg "B" "--no-systemd"    # read error, non-systemd path

echo "PASS: TC-120-021"