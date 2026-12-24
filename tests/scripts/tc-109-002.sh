#!/usr/bin/env bash
# TC-109-002 [SEAM]: install-prefix persistence across runs.
#   (1) --prefix=<custom> installs there and records it;
#   (2) a run WITHOUT --prefix reads install-prefix and upgrades the custom
#       prefix in place (0 duplicate binaries under ~/starbitrage/bin);
#   (3) --uninstall WITHOUT --prefix reads install-prefix, removes the
#       custom prefix's files + the install-prefix record, and PRESERVES
#       ~/.starbitrage/{config.toml,node_keyfile.json,peers.json,starbitrage.db}.
# Derivation: issue #109 / TC-109-002.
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
export PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH"
export SHELL=/bin/bash

CUSTOM="$FAKE_HOME/games/sb-custom"

# (1) Custom prefix install.
./install.sh -y --no-systemd --prefix="$CUSTOM" > "$FAKE_HOME/s1.out" 2>&1 \
    || { echo "FAIL: step 1 custom install"; cat "$FAKE_HOME/s1.out"; exit 1; }
for BIN in sb sbd sbadmin; do
    [ -x "$CUSTOM/bin/$BIN" ] || { echo "FAIL: step 1 $BIN missing at custom prefix"; exit 1; }
done
PREFIX_FILE="$FAKE_HOME/.starbitrage/install-prefix"
[ "$(cat "$PREFIX_FILE")" = "$CUSTOM" ] || { echo "FAIL: step 1 install-prefix contents"; exit 1; }

# (2) No --prefix: upgrades the persisted custom prefix in place.
./install.sh -y --no-systemd > "$FAKE_HOME/s2.out" 2>&1 \
    || { echo "FAIL: step 2 upgrade"; cat "$FAKE_HOME/s2.out"; exit 1; }
for BIN in sb sbd sbadmin; do
    [ -x "$CUSTOM/bin/$BIN" ] || { echo "FAIL: step 2 $BIN missing after upgrade"; exit 1; }
done
[ ! -d "$FAKE_HOME/starbitrage/bin" ] \
    || { echo "FAIL: step 2 must not create duplicate binaries under ~/starbitrage/bin"; exit 1; }
[ "$(cat "$PREFIX_FILE")" = "$CUSTOM" ] || { echo "FAIL: step 2 install-prefix changed"; exit 1; }

# Seed preserved data files (the uninstall must keep them).
mkdir -p "$FAKE_HOME/.starbitrage"
printf 'data\n' > "$FAKE_HOME/.starbitrage/config.toml"
printf '{}\n' > "$FAKE_HOME/.starbitrage/node_keyfile.json"
printf '[]\n' > "$FAKE_HOME/.starbitrage/peers.json"
printf 'db\n' > "$FAKE_HOME/.starbitrage/starbitrage.db"

# (3) Uninstall without --prefix: reads the record, removes the custom
#     prefix files + record, preserves data.
./install.sh -y --uninstall > "$FAKE_HOME/s3.out" 2>&1 \
    && RC=0 || RC=$?
if [ "$RC" -ne 0 ]; then
    echo "FAIL: step 3 uninstall exited $RC"
    cat "$FAKE_HOME/s3.out"
    exit 1
fi
[ "$RC" -eq 0 ] || { echo "FAIL: step 3 uninstall exited $RC"; cat "$FAKE_HOME/s3.out"; exit 1; }
[ ! -e "$CUSTOM/bin/sb" ] || { echo "FAIL: step 3 binaries not removed"; exit 1; }
[ ! -d "$CUSTOM/games/rogue_signal/starbitrage" ] || { echo "FAIL: step 3 game dir not removed"; exit 1; }
[ ! -f "$PREFIX_FILE" ] || { echo "FAIL: step 3 install-prefix record not removed"; exit 1; }
for KEEP in config.toml node_keyfile.json peers.json starbitrage.db; do
    [ -f "$FAKE_HOME/.starbitrage/$KEEP" ] || { echo "FAIL: step 3 must preserve $KEEP"; exit 1; }
done

echo "PASS: TC-109-002"
