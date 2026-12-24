#!/usr/bin/env bash
# TC-88-035: a missing $PREFIX/bin/sbd makes the budget step fail loudly,
# even when another sbd is available on PATH.
# Derivation: issue #89 U8 — production must use the installed sbd only.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
DECOY_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$DECOY_BIN" "$FAKE_HOME"' EXIT

# Mock make that does NOT install sbd (simulating a failed install).
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# A decoy sbd on PATH that must NOT be used.
printf '#!/bin/sh\necho "decoy sbd called" >&2; exit 0\n' > "$DECOY_BIN/sbd"
chmod +x "$DECOY_BIN/sbd"

if PATH="$MOCK_BIN:$DECOY_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" --budget-mbps=42 >"$FAKE_HOME/install.out" 2>&1; then
  RC=0
else
  RC=$?
fi

# The installer must exit non-zero because the installed sbd is missing.
if [ "$RC" -eq 0 ]; then
  echo "FAIL: install.sh should have failed when installed sbd is missing (got exit 0)"
  cat "$FAKE_HOME/install.out"
  exit 1
fi

# The installer must report that the installed sbd is missing.
if ! grep -q "installed sbd not found or not executable at" "$FAKE_HOME/install.out"; then
  echo "FAIL: installer did not report missing installed sbd"
  cat "$FAKE_HOME/install.out"
  exit 1
fi

# The decoy sbd must not have been invoked to create a config.
if [[ -f "$FAKE_HOME/.starbitrage/config.toml" ]]; then
  echo "FAIL: config was created via decoy sbd on PATH"
  exit 1
fi

echo "PASS: TC-88-035"
