#!/usr/bin/env bash
# TC-103-001 [ANTI-REGR]: missing `make` prerequisite fails fast with exit 2
# and ZERO rustup/cargo invocations before exit.
# Derivation: issue #103 / TC-103-001 — install.sh wraps `make install`, so a
# host without make must fail immediately with a clear install hint, before
# any toolchain prompt or build attempt.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
RESTRICTED_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$RESTRICTED_BIN" "$FAKE_HOME"' EXIT

# A genuinely make-less PATH: every /usr/bin tool EXCEPT make, systemctl,
# sudo, and the Rust tools (which the MOCK_BIN provides) — the real
# /usr/bin/make must be unreachable.
for _tool in /usr/bin/*; do
    _name=$(basename "$_tool")
    case "$_name" in
        make|systemctl|sudo|rustc|rustup|cargo) continue ;;
    esac
    ln -sf "$_tool" "$RESTRICTED_BIN/$_name"
done

# A restricted PATH with bash, coreutils, and rustup/rustc/cargo mocks —
# but NO make.  The rust mocks record invocations so we can prove none ran.
cat > "$MOCK_BIN/rustc" <<'EOF'
#!/bin/sh
echo "MOCK-RUSTC-INVOKED $*" >> "${RUST_PROBE_LOG:-/dev/null}"
echo "rustc 1.100.1 (abc 2026-01-01)"
exit 0
EOF
cat > "$MOCK_BIN/cargo" <<'EOF'
#!/bin/sh
echo "MOCK-CARGO-INVOKED $*" >> "${RUST_PROBE_LOG:-/dev/null}"
exit 0
EOF
cat > "$MOCK_BIN/rustup" <<'EOF'
#!/bin/sh
echo "MOCK-RUSTUP-INVOKED $*" >> "${RUST_PROBE_LOG:-/dev/null}"
exit 0
EOF
chmod +x "$MOCK_BIN/rustc" "$MOCK_BIN/cargo" "$MOCK_BIN/rustup"

RUST_PROBE_LOG="$FAKE_HOME/rust-probes.log"
export RUST_PROBE_LOG
: > "$RUST_PROBE_LOG"

# The installer is EXPECTED to exit 2 here — capture instead of letting
# set -e abort the test.
PATH="$MOCK_BIN:$RESTRICTED_BIN" ./install.sh -y --no-systemd > "$FAKE_HOME/out.log" 2>&1 \
    && RC=0 || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: expected exit 2 without make, got $RC"; cat "$FAKE_HOME/out.log"; exit 1; }

# Derivation (TC-103-001): the error must instruct the operator to install
# make.
grep -qi "install make\|make.*required\|'make'" "$FAKE_HOME/out.log" \
    || { echo "FAIL: error must name the make prerequisite"; cat "$FAKE_HOME/out.log"; exit 1; }

# Derivation (TC-103-001): zero rustup/cargo invocations before exit.
[ ! -s "$RUST_PROBE_LOG" ] \
    || { echo "FAIL: toolchain was invoked before the make check"; cat "$RUST_PROBE_LOG"; exit 1; }

echo "PASS: TC-103-001"
