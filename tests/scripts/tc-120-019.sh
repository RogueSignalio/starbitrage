#!/usr/bin/env bash
# TC-120-019 (#120 3A) [SEAM]: all THREE non-systemd triggers route through
# the unified passphrase creator with accurate skip reasons — (1) --no-systemd,
# (2) systemctl present but the user bus unusable (#104), (3) no systemctl on
# PATH — each creating 0700 dir + 0600 32-byte keystore.pass and ZERO service
# files; a repeat install preserves keystore.pass byte-for-byte.
#
# WHY the sequential shared FAKE_HOME: the mock systemctl reads its
# sentinels ($FAKE_HOME/sbd-active, $FAKE_HOME/bus-unusable) from the
# common helper's FAKE_HOME, so every leg runs in that sandbox (cleaned
# between legs) rather than a per-leg HOME.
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

# A coreutils-only PATH directory WITHOUT systemctl (leg 3): symlinks to
# every external install.sh might need, deliberately excluding systemctl.
NO_SYSTEMCTL_DIR=$(mktemp -d)
# NOTE: bash/sh must be present too — the mock binaries carry
# `#!/usr/bin/env bash` shebangs, and `env` resolves them via PATH.
for tool in bash sh sed grep awk install chmod cat date rm mv mkdir head \
            base64 wc tr seq dirname basename uname sort cut env sleep \
            touch readlink realpath stat id whoami hostname; do
    if command -v "$tool" >/dev/null 2>&1; then
        ln -sf "$(command -v "$tool")" "$NO_SYSTEMCTL_DIR/$tool"
    fi
done

check_nonsystemd_state() {
    local reason_needle="$1" out="$2"
    local home="$FAKE_HOME"
    local pass="$home/.config/starbitrage/keystore.pass"
    [ -d "$home/.config/starbitrage" ] || { echo "FAIL: conf dir missing"; exit 1; }
    [ "$(stat -c '%a' "$home/.config/starbitrage")" = "700" ] || { echo "FAIL: conf dir != 700"; exit 1; }
    [ -f "$pass" ] || { echo "FAIL: keystore.pass missing"; exit 1; }
    [ "$(stat -c '%a' "$pass")" = "600" ] || { echo "FAIL: keystore.pass != 600"; exit 1; }
    local decoded
    decoded=$(base64 -d < "$pass" | wc -c | tr -d ' ')
    [ "$decoded" -eq 32 ] || { echo "FAIL: keystore.pass $decoded != 32 bytes"; exit 1; }
    [ ! -e "$home/.config/systemd/user/sbd.service" ] || { echo "FAIL: service file created"; exit 1; }
    [ ! -e "$home/.config/systemd/user/sbd.service.d" ] || { echo "FAIL: drop-in created"; exit 1; }
    grep -q "$reason_needle" "$out" || { echo "FAIL: skip reason '$reason_needle' missing"; cat "$out"; exit 1; }
    grep -q 'export STARBITRAGE_KEYSTORE_PASSPHRASE_FILE=' "$out" \
        || { echo "FAIL: export line missing"; cat "$out"; exit 1; }
}

# --- (1) explicit --no-systemd ---
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --no-systemd --prefix="$T/usr" >"$FAKE_HOME/leg1.out" 2>&1
check_nonsystemd_state "Service setup was skipped due to --no-systemd" "$FAKE_HOME/leg1.out"

# Repeat into the same HOME: byte-for-byte idempotency.
PASS_BEFORE=$(cat "$FAKE_HOME/.config/starbitrage/keystore.pass")
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --no-systemd --prefix="$T/usr" >"$FAKE_HOME/leg1-repeat.out" 2>&1
cmp -s <(printf '%s\n' "$PASS_BEFORE") "$FAKE_HOME/.config/starbitrage/keystore.pass" \
    || { echo "FAIL: repeat install overwrote keystore.pass"; exit 1; }
grep -q 'Existing passphrase file kept untouched' "$FAKE_HOME/leg1-repeat.out" \
    || { echo "FAIL: repeat run missing keep-untouched notice"; cat "$FAKE_HOME/leg1-repeat.out"; exit 1; }

rm -rf "$FAKE_HOME/.config/starbitrage" "$FAKE_HOME/.config/systemd"

# --- (2) systemctl present, user bus unusable (#104) ---
touch "$FAKE_HOME/bus-unusable"
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/leg2.out" 2>&1
check_nonsystemd_state "systemd user bus is unavailable" "$FAKE_HOME/leg2.out"
rm -f "$FAKE_HOME/bus-unusable"
rm -rf "$FAKE_HOME/.config/starbitrage" "$FAKE_HOME/.config/systemd"

# --- (3) no systemctl on PATH at all (coreutils dir without systemctl) ---
PATH="$MOCK_BIN:$NO_SYSTEMCTL_DIR" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/leg3.out" 2>&1
check_nonsystemd_state "systemd not available" "$FAKE_HOME/leg3.out"

rm -rf "$NO_SYSTEMCTL_DIR"
echo "PASS: TC-120-019"