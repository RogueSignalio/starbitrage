#!/usr/bin/env bash
# TC-105-001 [ANTI-REGR]: rustc is a rustup shim with NO default toolchain
# (rustc --version writes the "could not choose a version" error to stderr
# and exits 1); the installer surfaces the real stderr, runs
# `rustup default stable`, verifies >= 1.85.0, and installs cleanly.
# The rustup mock switches rustc to 1.100.1 ONLY on `rustup default stable`
# (NOT on `rustup update stable`).
# Derivation: issue #105 / TC-105-001.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

# State file: default toolchain unset until `rustup default stable` runs.
STATE="$FAKE_HOME/rustup-default-set"
touch "$FAKE_HOME/rustup-calls.log"

cat > "$MOCK_BIN/rustc" <<'EOF'
#!/usr/bin/env bash
# Shim: fails until a default toolchain is configured (the state file).
if [[ -f "$RUSTUP_DEFAULT_STATE" ]]; then
    echo "rustc 1.100.1 (abc1234 2026-01-01)"
    exit 0
fi
echo "error: rustup could not choose a version of rustc to run, because one wasn't specified explicitly, and no default is configured." >&2
exit 1
EOF
cat > "$MOCK_BIN/cargo" <<'EOF'
#!/usr/bin/env bash
if [[ -f "$RUSTUP_DEFAULT_STATE" ]]; then
    exit 0
fi
echo "error: rustup could not choose a version of cargo to run" >&2
exit 1
EOF
cat > "$MOCK_BIN/rustup" <<'EOF'
#!/usr/bin/env bash
echo "rustup $*" >> "$RUSTUP_CALLS_LOG"
case "$1 $2" in
    "default stable")
        touch "$RUSTUP_DEFAULT_STATE"
        echo "default toolchain set to 'stable'"
        exit 0
        ;;
    "update stable")
        # TC-105-001: `update` alone must NOT fix the shim — only
        # `default stable` configures the default toolchain.
        exit 0
        ;;
esac
echo "mock rustup: unhandled $*" >&2
exit 1
EOF
chmod +x "$MOCK_BIN/rustc" "$MOCK_BIN/cargo" "$MOCK_BIN/rustup"

export RUSTUP_DEFAULT_STATE="$FAKE_HOME/no-default"
rm -f "$RUSTUP_DEFAULT_STATE"
export RUSTUP_CALLS_LOG="$FAKE_HOME/rustup-calls.log"

sb_install_mock_sbd "$MOCK_BIN/sbd-real" 2>/dev/null || true
# cargo runs `make install` via the real Makefile in this test?  No — the
# installer's make is the real one; keep a mock make that installs the mock
# sbd (the real cargo/make never run: the mock cargo above exits 0 and the
# mock make does the file placement).
MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_BIN/rustc-dummy" ""
# Provide a mock sbd for placement.
sb_install_mock_sbd "$MOCK_MAKE_DIR/sbd"
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_MAKE_DIR/sbd"

PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
    ./install.sh -y --no-systemd > "$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install must exit 0 after toolchain recovery, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-105-001): the REAL stderr is surfaced (not "<empty output>"
# and not mislabeled "too old").
grep -q "no default is configured" "$FAKE_HOME/install.out" \
    || { echo "FAIL: rustc's real stderr must be surfaced"; cat "$FAKE_HOME/install.out"; exit 1; }
grep -q "<empty output>" "$FAKE_HOME/install.out" \
    && { echo "FAIL: must never print <empty output>"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-105-001): `rustup default stable` was invoked.
grep -q "rustup default stable" "$RUSTUP_CALLS_LOG" \
    || { echo "FAIL: rustup default stable not invoked"; cat "$RUSTUP_CALLS_LOG"; exit 1; }

# Post-recovery verification ran (rustc >= 1.85.0 reported active).
grep -q "1.100.1" "$FAKE_HOME/install.out" \
    || { echo "FAIL: post-recovery version not verified/reported"; cat "$FAKE_HOME/install.out"; exit 1; }

echo "PASS: TC-105-001"
