#!/usr/bin/env bash
# TC-105-002 [BVA]: MSRV boundary matrix.
#   (a) rustc 1.84.9 (MSRV - 1) -> reported < 1.85.0, triggers
#       `rustup update stable` (tc-rust-009/018 behavior preserved);
#   (b) rustc 1.85.0 (MSRV)  -> passes immediately, 0 rustup calls;
#   (c) rustc 1.100.1 (> MSRV) -> passes immediately, 0 rustup calls.
# Derivation: issue #105 / TC-105-002.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$FAKE_HOME"' EXIT

make_rust_mock() {
    local _ver="$1"
    # The mock rustc reads its version from a state file so the mock
    # rustup can "upgrade" it (mirrors the real update-stable flow).
    printf '%s\n' "$_ver" > "$RUSTC_STATE_FILE"
    cat > "$MOCK_BIN/rustc" <<'EOF'
#!/bin/sh
[ "$1" = "--version" ] && echo "rustc $(cat "$RUSTC_STATE_FILE") (abc1234 2026-01-01)"
exit 0
EOF
    chmod +x "$MOCK_BIN/rustc"
}

export RUSTC_STATE_FILE="$FAKE_HOME/rustc-version"

cat > "$MOCK_BIN/rustup" <<'EOF'
#!/usr/bin/env bash
echo "rustup $*" >> "$RUSTUP_CALLS_LOG"
# `update stable` upgrades the rustc mock to a compliant version so the
# installer's post-update re-verify succeeds.
if [ "$1 $2" = "update stable" ]; then
    printf '1.100.1
' > "$RUSTC_STATE_FILE"
fi
exit 0
EOF
chmod +x "$MOCK_BIN/rustup"

cat > "$MOCK_BIN/cargo" <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x "$MOCK_BIN/cargo"


MOCK_MAKE_DIR=$(mktemp -d)
sb_install_mock_sbd "$MOCK_MAKE_DIR/sbd"
sb_install_mock_make "$MOCK_MAKE_DIR/make" "$MOCK_MAKE_DIR/sbd"

run_case() {
    local _ver="$1" _label="$2"
    : > "$RUSTUP_CALLS_LOG"
    make_rust_mock "$_ver"
    PATH="$MOCK_MAKE_DIR:$MOCK_BIN:$PATH" \
        ./install.sh -y --no-systemd > "$FAKE_HOME/case.out" 2>&1 \
        || { echo "FAIL: ${_label} install failed"; cat "$FAKE_HOME/case.out"; exit 1; }
}

# (a) MSRV - 1: reported below MSRV and rustup update stable fires.
export RUSTUP_CALLS_LOG="$FAKE_HOME/rustup-calls.log"
run_case "1.84.9" "1.84.9"
grep -q "1.85.0 is required" "$FAKE_HOME/case.out" \
    || { echo "FAIL: 1.84.9 must be reported as below the 1.85.0 MSRV"; cat "$FAKE_HOME/case.out"; exit 1; }
grep -q "rustup update stable" "$RUSTUP_CALLS_LOG" \
    || { echo "FAIL: 1.84.9 must trigger rustup update stable"; cat "$RUSTUP_CALLS_LOG"; exit 1; }

# (b) MSRV: passes immediately, zero rustup calls.
run_case "1.85.0" "1.85.0"
[ ! -s "$RUSTUP_CALLS_LOG" ] \
    || { echo "FAIL: 1.85.0 must make zero rustup calls"; cat "$RUSTUP_CALLS_LOG"; exit 1; }

# (c) > MSRV: passes immediately, zero rustup calls.
run_case "1.100.1" "1.100.1"
[ ! -s "$RUSTUP_CALLS_LOG" ] \
    || { echo "FAIL: 1.100.1 must make zero rustup calls"; cat "$RUSTUP_CALLS_LOG"; exit 1; }

echo "PASS: TC-105-002"
