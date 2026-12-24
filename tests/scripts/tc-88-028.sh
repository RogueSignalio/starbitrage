#!/usr/bin/env bash
# TC-88-028: a rerun on an already-migrated host is idempotent.
# Derivation: AC§88 implicit "no manual steps" on repeated use.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Mock make that copies the mock sbd into the install prefix so the
# production path ($PREFIX/bin/sbd) resolves correctly.
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

# Mock sbd that records its invocations.
SBD_LOG="$FAKE_HOME/sbd.log"
cat > "$MOCK_BIN/sbd" <<MOCK
#!/usr/bin/env bash
set -euo pipefail
echo "sbd $*" >> "$SBD_LOG"
CONFIG=""
BUDGET=""
DATA_DIR=""
FORCE=false
while [[ \$# -gt 0 ]]; do
  case "\$1" in
    --init-config) shift ;;
    --config=*) CONFIG="\${1#--config=}"; shift ;;
    --config) shift; CONFIG="\$1"; shift ;;
    --budget-mbps=*) BUDGET="\${1#--budget-mbps=}"; shift ;;
    --budget-mbps) shift; BUDGET="\$1"; shift ;;
    --data-dir=*) DATA_DIR="\${1#--data-dir=}"; shift ;;
    --data-dir) shift; DATA_DIR="\$1"; shift ;;
    --force) FORCE=true; shift ;;
    *) echo "mock sbd: unhandled arg \$1" >&2; exit 1 ;;
  esac
done
[[ -n "\$CONFIG" ]] || { echo "mock sbd: --config required" >&2; exit 1; }
if [[ -f "\$CONFIG" ]] && ! \$FORCE; then
  echo "Error: config file already exists: \$CONFIG (use --force to overwrite)" >&2
  exit 1
fi
mkdir -p "\$(dirname "\$CONFIG")"
cat > "\$CONFIG" <<'INNER'
[daemon]
data_dir = "${DATA_DIR:-$HOME/.starbitrage}"
log_level = "info"
pid_file = "sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "$HOME/.starbitrage/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
INNER
if [[ -n "\$BUDGET" ]]; then
  echo "budget_mbps = \$BUDGET" >> "\$CONFIG"
fi
cat >> "\$CONFIG" <<'INNER'
available_default_mbps = 1.0
rotating_slots = 3

[reputation]
alpha = 0.3
INNER
MOCK
chmod +x "$MOCK_BIN/sbd"

# First run.
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" --budget-mbps=42 >"$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: first install.sh exited $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

# Capture state after first run.
CONFIG="$FAKE_HOME/.starbitrage/config.toml"
[ -f "$CONFIG" ] || { echo "FAIL: config not created on first run"; exit 1; }
grep -qE '^budget_mbps = 42$' "$CONFIG" || { echo "FAIL: budget not set on first run"; cat "$CONFIG"; exit 1; }

# Second run with the same budget flag must not call --init-config (config exists)
# and must leave the budget untouched.
PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" --budget-mbps=99 >"$FAKE_HOME/install2.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: second install.sh exited $RC"; cat "$FAKE_HOME/install2.out"; exit 1; }

# budget_mbps must still be 42 (existing value preserved).
if ! grep -qE '^budget_mbps = 42$' "$CONFIG"; then
  echo "FAIL: budget_mbps changed on rerun"
  cat "$CONFIG"
  exit 1
fi

# sbd should not have been invoked on the second run because config exists.
if [[ -f "$SBD_LOG" ]]; then
  COUNT=$(wc -l < "$SBD_LOG" | tr -d ' ')
  if [[ "$COUNT" -ne 1 ]]; then
    echo "FAIL: expected sbd to be called exactly once (first run), got $COUNT"
    cat "$SBD_LOG"
    exit 1
  fi
fi

echo "PASS: TC-88-028"
