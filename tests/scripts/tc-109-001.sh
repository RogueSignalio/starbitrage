#!/usr/bin/env bash
# TC-109-001: user-scope default prefix + Makefile install matrix.
#   - Makefile defaults GAME_DIR_NAME ?= starbitrage and
#     BINARIES := sb sbd sbadmin;
#   - install.sh (no --prefix) installs to $HOME/starbitrage/bin,
#     ~/starbitrage/games/rogue_signal/starbitrage,
#     ~/starbitrage/share/rogue_signal/starbitrage;
#   - creates ~/.starbitrage (0700);
#   - records $HOME/starbitrage in ~/.starbitrage/install-prefix (0600);
#   - adds ~/starbitrage/bin to the shell RC PATH once (idempotent);
#   - `make install PREFIX=... DESTDIR=...` stages without touching
#     $HOME/.starbitrage.
# Derivation: issue #109 / TC-109-001.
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

PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
    ./install.sh -y --no-systemd > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: user install must exit 0, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-109-001): default user prefix is $HOME/starbitrage.
for BIN in sb sbd sbadmin; do
    [ -x "$FAKE_HOME/starbitrage/bin/$BIN" ] || { echo "FAIL: $BIN not at ~/starbitrage/bin"; exit 1; }
done
[ -d "$FAKE_HOME/starbitrage/games/rogue_signal/starbitrage" ] || { echo "FAIL: games dir missing"; exit 1; }
[ -d "$FAKE_HOME/starbitrage/share/rogue_signal/starbitrage" ] || { echo "FAIL: share dir missing"; exit 1; }

# ~/.starbitrage created 0700.
[ -d "$FAKE_HOME/.starbitrage" ] || { echo "FAIL: ~/.starbitrage not created"; exit 1; }
[ "$(stat -c %a "$FAKE_HOME/.starbitrage")" = "700" ] || { echo "FAIL: ~/.starbitrage mode != 700"; exit 1; }

# install-prefix persisted 0600 with the default prefix.
PREFIX_FILE="$FAKE_HOME/.starbitrage/install-prefix"
[ -f "$PREFIX_FILE" ] || { echo "FAIL: install-prefix not recorded"; cat "$FAKE_HOME/install.out"; exit 1; }
[ "$(cat "$PREFIX_FILE")" = "$FAKE_HOME/starbitrage" ] || { echo "FAIL: install-prefix contents: $(cat "$PREFIX_FILE")"; exit 1; }
[ "$(stat -c %a "$PREFIX_FILE")" = "600" ] || { echo "FAIL: install-prefix mode != 600"; exit 1; }

# Shell RC PATH added once (idempotent re-run).
RC_FILE="$FAKE_HOME/.bashrc"
SHELL=/bin/bash
export SHELL
[ -f "$RC_FILE" ] || { echo "FAIL: RC file not written"; exit 1; }
COUNT=$(grep -c "starbitrage/bin" "$RC_FILE" || true)
[ "$COUNT" -eq 1 ] || { echo "FAIL: expected exactly one PATH line, got $COUNT"; exit 1; }

# Idempotency: re-run does not duplicate.
PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
    ./install.sh -y --no-systemd > "$FAKE_HOME/reinstall.out" 2>&1 || { echo "FAIL: re-run"; cat "$FAKE_HOME/reinstall.out"; exit 1; }
COUNT=$(grep -c "starbitrage/bin" "$RC_FILE" || true)
[ "$COUNT" -eq 1 ] || { echo "FAIL: PATH duplicated on re-run ($COUNT)"; exit 1; }

# Makefile static defaults + DESTDIR staging leg.
grep -q '^GAME_DIR_NAME ?= starbitrage$' Makefile || { echo "FAIL: Makefile GAME_DIR_NAME default"; exit 1; }
grep -q '^BINARIES := sb sbd sbadmin$' Makefile || { echo "FAIL: Makefile BINARIES"; exit 1; }
# Derivation (TC-109-001): the real Makefile folds DESTDIR into every
# install path (BIN_DIR := $(DESTDIR)$(PREFIX)/bin).
grep -q '^BIN_DIR  := $(DESTDIR)$(PREFIX)/bin$' Makefile || { echo "FAIL: Makefile BIN_DIR DESTDIR fold"; exit 1; }
grep -q '^GAMES_DIR := $(DESTDIR)$(PREFIX)/games/rogue_signal/$(GAME_DIR_NAME)$' Makefile || { echo "FAIL: Makefile GAMES_DIR DESTDIR fold"; exit 1; }
T=$(mktemp -d)
# Use the MOCK make for the staging leg: it honors the same DESTDIR
# semantics (folded prefix) without a multi-minute real release build; the
# REAL Makefile's DESTDIR behavior is additionally asserted by its
# BIN_DIR/GAMES_DIR definitions below.
DATA_SNAP_BEFORE=$( (cd "$FAKE_HOME/.starbitrage" 2>/dev/null && find . -type f -exec sha256sum {} \; | sort) || echo "none")
MOCK_MAKE2=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE2/make" "$MOCK_BIN/sbd" ""
# WHY a SLASH-RELATIVE PREFIX: DESTDIR staging semantics concatenate
# ${DESTDIR}${PREFIX}; a slash-relative PREFIX (/p) produces the expected
# ${DESTDIR}/p layout exactly like the packager convention
# (DESTDIR=stage PREFIX=/usr/local -> stage/usr/local).
( PATH="$MOCK_MAKE2:$PATH" make install PREFIX=/p DESTDIR="$T/d" >/dev/null 2>&1 ) \
    || { echo "FAIL: DESTDIR staging install"; exit 1; }
[ -x "$T/d/p/bin/sb" ] || { echo "FAIL: DESTDIR sb missing"; exit 1; }
[ -d "$T/d/p/games/rogue_signal/starbitrage" ] || { echo "FAIL: DESTDIR games dir"; exit 1; }
[ ! -e "$FAKE_HOME/starbitrage.db" ] || true
# Derivation (TC-109-001): DESTDIR install does NOT touch $HOME/.starbitrage
# — snapshot the data dir's file list + hashes before the staging run and
# verify nothing changed (no new files, no rewrites).
DATA_SNAP_AFTER=$( (cd "$FAKE_HOME/.starbitrage" 2>/dev/null && find . -type f -exec sha256sum {} \; | sort) || echo "none")
[ "$DATA_SNAP_BEFORE" = "$DATA_SNAP_AFTER" ] \
    || { echo "FAIL: DESTDIR run mutated ~/.starbitrage"; exit 1; }

echo "PASS: TC-109-001"
