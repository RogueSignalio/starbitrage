#!/usr/bin/env bash
# TC-105-003 [ADV]: a BROKEN non-rustup rustc (exit 127, shared-library
# stderr) with --no-install-rust: the installer preserves and displays the
# real diagnostic (never "<empty output>") and exits 2.
# Derivation: issue #105 / TC-105-003.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$MOCK_BIN" "$RESTRICTED_BIN" "$FAKE_HOME"' EXIT

# Broken rustc: writes a shared-library diagnostic to stderr, exits 127.
cat > "$MOCK_BIN/rustc" <<'EOF'
#!/bin/sh
echo "rustc: shared library libLLVM.so missing" >&2
exit 127
EOF
chmod +x "$MOCK_BIN/rustc"
# cargo missing entirely would hit the "not found" path; keep a broken one
# so the rustc arm is what runs.
printf '#!/bin/sh\nexit 127\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
# NO rustup on PATH: the real rustup lives in ~/.cargo/bin, so a restricted
# bin dir (symlinked /usr/bin minus the rust tools) keeps it unreachable —
# a genuinely non-rustup host with only the broken rustc.
RESTRICTED_BIN=$(mktemp -d)
for _tool in /usr/bin/*; do
    _name=$(basename "$_tool")
    case "$_name" in
        rustc|rustup|cargo|systemctl) continue ;;
    esac
    ln -sf "$_tool" "$RESTRICTED_BIN/$_name"
done

PATH="$MOCK_BIN:$RESTRICTED_BIN" \
    ./install.sh -y --no-systemd > "$FAKE_HOME/install.out" 2>&1 \
    && RC=0 || RC=$?
[ "$RC" -eq 2 ] || { echo "FAIL: broken non-rustup rustc must exit 2, got $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Derivation (TC-105-003): the REAL stderr is preserved and displayed.
grep -q "libLLVM.so missing" "$FAKE_HOME/install.out" \
    || { echo "FAIL: the real libLLVM.so diagnostic must be displayed"; cat "$FAKE_HOME/install.out"; exit 1; }
grep -q "<empty output>" "$FAKE_HOME/install.out" \
    && { echo "FAIL: must never print <empty output>"; cat "$FAKE_HOME/install.out"; exit 1; }

echo "PASS: TC-105-003"
