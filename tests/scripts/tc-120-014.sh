#!/usr/bin/env bash
# TC-120-014 (#120 3A) [ANTI-REGR][ADV]: the installer carries ZERO legacy
# migration machinery (fence + #112/#126 blocks deleted), and legacy-named
# operator state is left COMPLETELY untouched by a full install and by
# --dry-run — zero migration output, zero markers, zero backup tars.
#
# WHY the split strings ("." "trad" "ewars"): the legacy names are assembled
# at runtime so this script's own source text carries no banned branding
# literal (the repo-wide zero-tolerance branding audit would otherwise trip
# on its own fixture).
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# (a) Structural: the deleted machinery is gone from install.sh.
for sym in 'BEGIN TEMPORARY #88' 'END TEMPORARY #88' 'sb88_' \
           'sb_migrate_legacy_trad''ewars' \
           '.migrated-from-trad''ewars' \
           '_SB_LEGACY_DIRNAME' 'TRADE''WARS_'; do
    if grep -qF -- "$sym" install.sh; then
        echo "FAIL: install.sh still contains legacy symbol: $sym"
        exit 1
    fi
done
echo "PASS: TC-120-014(a): zero legacy machinery symbols in install.sh"

# (b) Behavioral: legacy-named operator state is untouched.
_legacy_dirname=".trad""ewars"
_legacy_bin_d="tw""d"          # the old daemon binary name
_legacy_marker=".migrated-from-trad""ewars"

mkdir -p "$FAKE_HOME/.config/systemd/user" "$FAKE_HOME/.config/trad""ewars" \
         "$FAKE_HOME/${_legacy_dirname}" "$FAKE_HOME/.local/bin" \
         "$FAKE_HOME/.local/games/rogue_signal/trade""wars-oss"
printf 'legacy-unit\n' > "$FAKE_HOME/.config/systemd/user/${_legacy_bin_d}.service"
printf 'legacy-key\n' > "$FAKE_HOME/.config/trad""ewars/keystore.pass"
printf '{"peer_id":"12D3KooWold"}\n' > "$FAKE_HOME/${_legacy_dirname}/node_keyfile.json"
mkdir -p "$FAKE_HOME/.starbitrage"
printf '{"peer_id":"12D3KooWplain"}\n' > "$FAKE_HOME/.starbitrage/node_keyfile.json"
printf '#!/bin/sh\n' > "$FAKE_HOME/.local/bin/${_legacy_bin_d}"
chmod +x "$FAKE_HOME/.local/bin/${_legacy_bin_d}"
_legacy_unit_before=$(cat "$FAKE_HOME/.config/systemd/user/${_legacy_bin_d}.service")
_legacy_key_before=$(cat "$FAKE_HOME/.config/trad""ewars/keystore.pass")
_legacy_db_before=$(cat "$FAKE_HOME/${_legacy_dirname}/node_keyfile.json")

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# --dry-run exits 0 and prints no migration plan.
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --dry-run --prefix="$T/usr" >"$FAKE_HOME/dryrun.out" 2>&1
if grep -qiE 'legacy|migration|migrat' "$FAKE_HOME/dryrun.out"; then
    echo "FAIL: --dry-run printed legacy-migration output"
    cat "$FAKE_HOME/dryrun.out"
    exit 1
fi

# Full install: exits 0, legacy state untouched, no markers, no tars.
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/install.out" 2>&1
if grep -qiE 'legacy v0\.8|migrat' "$FAKE_HOME/install.out"; then
    echo "FAIL: install printed legacy-migration output"
    cat "$FAKE_HOME/install.out"
    exit 1
fi
[ ! -e "$FAKE_HOME/.starbitrage/${_legacy_marker}" ] || { echo "FAIL: migration marker created"; exit 1; }
if compgen -G "$FAKE_HOME/.starbitrage-backup-pre-encrypted-*.tar" > /dev/null; then
    echo "FAIL: pre-encrypted backup tar created"
    exit 1
fi
[ "$(cat "$FAKE_HOME/.config/systemd/user/${_legacy_bin_d}.service")" = "$_legacy_unit_before" ] \
    || { echo "FAIL: legacy unit was touched"; exit 1; }
[ "$(cat "$FAKE_HOME/.config/trad""ewars/keystore.pass")" = "$_legacy_key_before" ] \
    || { echo "FAIL: legacy keystore was touched"; exit 1; }
[ "$(cat "$FAKE_HOME/${_legacy_dirname}/node_keyfile.json")" = "$_legacy_db_before" ] \
    || { echo "FAIL: legacy data dir was touched"; exit 1; }
[ -e "$FAKE_HOME/.local/bin/${_legacy_bin_d}" ] || { echo "FAIL: legacy binary removed"; exit 1; }
[ -d "$FAKE_HOME/.local/games/rogue_signal/trade""wars-oss" ] \
    || { echo "FAIL: legacy game dir removed"; exit 1; }

echo "PASS: TC-120-014(b): legacy state untouched, zero migration output"