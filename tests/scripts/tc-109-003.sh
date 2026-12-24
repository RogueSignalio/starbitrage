#!/usr/bin/env bash
# TC-109-003 + TC-119-005: --system scope dry-run and mocked-root install.
#   - --system keeps PREFIX=/usr/local (/usr/local/bin/{sb,sbd,sbadmin}) and
#     writes ZERO user RC PATH lines (TC-109-003);
#   - the system config's pid_file is /run/starbitrage/sbd.pid and the
#     service unit carries RuntimeDirectory=starbitrage (TC-119-005).
# Derivation: issues #109 / #119.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

sb_install_mock_sbd "$MOCK_BIN/sbd"
MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_BIN/sbd"
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# --- TC-109-003 leg 1: --system --dry-run keeps /usr/local. ---
PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
    ./install.sh --system --dry-run -y > "$FAKE_HOME/dry.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: --system dry-run exited $RC"; cat "$FAKE_HOME/dry.out"; exit 1; }
grep -q "PREFIX=/usr/local" "$FAKE_HOME/dry.out" \
    || { echo "FAIL: --system must keep PREFIX=/usr/local"; cat "$FAKE_HOME/dry.out"; exit 1; }
# Derivation (TC-119-005): the dry-run announces the system PID file plan.
grep -q "/run/starbitrage/sbd.pid" "$FAKE_HOME/dry.out" \
    || { echo "FAIL: system dry-run must mention the /run/starbitrage/sbd.pid plan"; cat "$FAKE_HOME/dry.out"; exit 1; }

# --- TC-109-003 leg 2 + TC-119-005: mocked-root system install. ---
# The installer resolves system scope when EUID==0; simulate root by
# running under `fakeroot`-less EUID override: bash cannot change EUID
# without privileges, so drive the system path via the dry-run plus the
# unit-writer seam instead: run the REAL system install would need root —
# instead exercise sb_apply_budget_to_config + the unit writer directly
# with SCOPE=system, exactly as the installer would under root.
SCOPE=system PREFIX="/usr/local" DATA_DIR="" \
    bash -c '
        set -euo pipefail
        info() { echo "==> $*"; }
        warn() { echo "warning: $*" >&2; }
        sb_config_path() { printf "%s/.starbitrage/config.toml\n" "$HOME"; }
        sb_installed_sbd_path() { printf "%s/bin/sbd\n" "$PREFIX"; }
        sb_validate_budget_mbps() { return 0; }
        sb_set_budget_mbps_in_config() { :; }
        sb_get_budget_mbps_in_config() { :; }
        GAME_DIR_NAME=starbitrage
        source <(sed -n "/^sb_apply_budget_to_config() {/,/^}/p" install.sh)
        # Provide the mock sbd at a temp PREFIX (the root-owned /usr/local
        # is not writable on the test host — the seam only needs the
        # binary to exist and be executable).
        PREFIX="'"$MOCK_BIN"'"
        mkdir -p "$PREFIX/bin"
        # reuse the mock sbd as the installed sbd
        cp "'"$MOCK_BIN"'/sbd" "$PREFIX/bin/sbd" 2>/dev/null || true
        sb_apply_budget_to_config ""
    ' || { echo "FAIL: system-scope budget/pid seam"; exit 1; }

CFG="$FAKE_HOME/.starbitrage/config.toml"
[ -f "$CFG" ] || { echo "FAIL: system config not generated"; exit 1; }
# Derivation (TC-119-005): system scope configures /run/starbitrage/sbd.pid.
grep -q 'pid_file = "/run/starbitrage/sbd.pid"' "$CFG" \
    || { echo "FAIL: system config pid_file must be /run/starbitrage/sbd.pid"; cat "$CFG"; exit 1; }

# --- TC-119-005 unit leg: RuntimeDirectory in the system unit. ---
# Drive sb_install_systemd_service with SCOPE=system through the mocked
# systemctl (fresh HOME, bus usable).
FRESH_HOME=$(mktemp -d)
HOME="$FRESH_HOME" SCOPE=system PREFIX="/usr/local" DATA_DIR="" \
MOCK_SYSTEMCTL_DIR="$MOCK_SYSTEMCTL_DIR" SYSTEMCTL_LOG="$FRESH_HOME/systemctl.log" \
PATH="$MOCK_SYSTEMCTL_DIR:$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
    bash -c '
        set -euo pipefail
        info() { echo "==> $*"; }
        warn() { echo "warning: $*" >&2; }
        _SB_USER_UNIT_DIR="$HOME/.config/systemd/user"
        _SB_ETC_PASSPHRASE_FILE="/etc/starbitrage/keystore.pass"
        _SB_PASS_DROPIN_DIR="$_SB_USER_UNIT_DIR/sbd.service.d"
        _SB_PASS_DROPIN_FILE="$_SB_PASS_DROPIN_DIR/passphrase.conf"
        # #120 3A re-baseline: sb_install_systemd_service now calls the
        # permanent provisioning helper (was the #88 hook) — stub it the
        # same way this seam always stubbed its dependencies.
        sb_ensure_systemd_passphrase_source() { :; }
        sb_verify_service_active() { return 0; }
        sb_systemd_user_bus_usable() { return 0; }
        sb_ensure_nonsystemd_passphrase_source() { return 0; }
        sb_print_passphrase_instructions() { :; }
        mkdir -p "$_SB_USER_UNIT_DIR"
        source <(sed -n "/^sb_install_systemd_service() {/,/^}/p" install.sh)
        sb_install_systemd_service
    ' || { echo "FAIL: system unit writer"; exit 1; }
UNIT="$FRESH_HOME/.config/systemd/user/sbd.service"
[ -f "$UNIT" ] || { echo "FAIL: system unit not written"; exit 1; }
grep -q "RuntimeDirectory=starbitrage" "$UNIT" \
    || { echo "FAIL: system unit must carry RuntimeDirectory=starbitrage"; cat "$UNIT"; exit 1; }
grep -q "ExecStart=/usr/local/bin/sbd" "$UNIT" \
    || { echo "FAIL: system unit ExecStart"; cat "$UNIT"; exit 1; }
rm -rf "$FRESH_HOME"

# Derivation (TC-109-003): --system never writes user RC PATH lines.
[ ! -f "$FAKE_HOME/.bashrc" ] || ! grep -q "starbitrage/bin" "$FAKE_HOME/.bashrc" 2>/dev/null \
    || { echo "FAIL: --system must not write user RC PATH lines"; exit 1; }

echo "PASS: TC-109-003 + TC-119-005"
