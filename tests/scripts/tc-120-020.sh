#!/usr/bin/env bash
# TC-120-020 (#120 3A) [ADV][BVA]: the unified CSPRNG creator produces
# DISTINCT 256-bit passphrases across isolated sandboxes (systemd and
# non-systemd), each with the exact entropy shape (44 base64 chars, 32
# decoded bytes, mode 600 inside a 700 dir), and a directly-sourced unit
# test of sb_generate_passphrase_file.  No .tmp residue; neither value
# appears anywhere in install.sh.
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

# (a) Two isolated sandbox installs produce distinct passphrases.
H1=$(mktemp -d)
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" HOME="$H1" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1
H2=$(mktemp -d)
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" HOME="$H2" \
    ./install.sh -y --no-systemd --prefix="$T/usr" >/dev/null 2>&1

P1="$H1/.config/starbitrage/keystore.pass"
P2="$H2/.config/starbitrage/keystore.pass"
if cmp -s "$P1" "$P2"; then
    echo "FAIL: systemd and non-systemd installs produced identical passphrases"
    exit 1
fi
for f in "$P1" "$P2"; do
    [ "$(stat -c '%a' "$f")" = "600" ] || { echo "FAIL: $f mode != 600"; exit 1; }
    CHARS=$(tr -d '\n' < "$f" | wc -c | tr -d ' ')
    [ "$CHARS" -ge 44 ] || { echo "FAIL: $f only $CHARS base64 chars (< 44)"; exit 1; }
    DECODED=$(base64 -d < "$f" | wc -c | tr -d ' ')
    [ "$DECODED" -eq 32 ] || { echo "FAIL: $f decodes to $DECODED != 32 bytes"; exit 1; }
    if grep -qF -- "$(cat "$f")" install.sh; then
        echo "FAIL: $f value appears inside install.sh"
        exit 1
    fi
done
for h in "$H1" "$H2"; do
    if compgen -G "$h/.config/starbitrage/*.tmp" > /dev/null; then
        echo "FAIL: leftover .tmp in $h/.config/starbitrage"
        exit 1
    fi
    [ -d "$h/.config/starbitrage" ] && [ "$(stat -c '%a' "$h/.config/starbitrage")" = "700" ] \
        || { echo "FAIL: $h conf dir mode != 700"; exit 1; }
done
rm -rf "$H1" "$H2"

# (b) Direct sourced unit test: two consecutive creator calls differ.
U=$(mktemp -d)
SB_UNIT_OUT="$U"
export SB_UNIT_OUT
info() { :; }
source <(sed -n '/^sb_generate_passphrase_file() {/,/^}/p' install.sh)
sb_generate_passphrase_file "$U/a.pass"
sb_generate_passphrase_file "$U/b.pass"
cmp -s "$U/a.pass" "$U/b.pass" && { echo "FAIL: consecutive generator outputs identical"; exit 1; }
for f in "$U/a.pass" "$U/b.pass"; do
    [ "$(stat -c '%a' "$f")" = "600" ] || { echo "FAIL: $f mode != 600"; exit 1; }
    DECODED=$(base64 -d < "$f" | wc -c | tr -d ' ')
    [ "$DECODED" -eq 32 ] || { echo "FAIL: $f decodes to $DECODED != 32 bytes"; exit 1; }
    [ ! -e "$f.tmp" ] || { echo "FAIL: $f.tmp residue"; exit 1; }
done
rm -rf "$U"

echo "PASS: TC-120-020"