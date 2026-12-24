#!/usr/bin/env bash
# TC-88-027: `--dry-run -y --budget-mbps=50` makes zero filesystem writes.
# Derivation: AC§88 general dry-run convention extended to budget handling.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/make"
chmod +x "$MOCK_BIN/make"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Dry-run should never invoke sbd, but provide a mock just in case.
cat > "$MOCK_BIN/sbd" <<'MOCK'
#!/usr/bin/env bash
echo "mock sbd should not be called in dry-run" >&2
exit 1
MOCK
chmod +x "$MOCK_BIN/sbd"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh --dry-run -y --prefix="$T/usr" --budget-mbps=50 >"$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install.sh --dry-run exited $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Verify nothing was created.
if [[ -f "$FAKE_HOME/.starbitrage/config.toml" ]]; then
  echo "FAIL: config created during dry-run"; exit 1
fi
if [[ -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ]]; then
  echo "FAIL: passphrase file created during dry-run"; exit 1
fi
if [[ -f "$FAKE_HOME/.config/systemd/user/sbd.service" ]]; then
  echo "FAIL: unit file created during dry-run"; exit 1
fi
if [[ -f "$FAKE_HOME/.config/systemd/user/sbd.service.d/passphrase.conf" ]]; then
  echo "FAIL: drop-in created during dry-run"; exit 1
fi
if [[ -f "$SYSTEMCTL_LOG" ]]; then
  echo "FAIL: systemctl was invoked during dry-run"; exit 1
fi

# Verify dry-run mentioned the budget.
grep -q "budget_mbps=50" "$FAKE_HOME/install.out" || { echo "FAIL: dry-run did not mention budget"; cat "$FAKE_HOME/install.out"; exit 1; }

echo "PASS: TC-88-027"
