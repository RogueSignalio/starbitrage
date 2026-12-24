#!/usr/bin/env bash
# TC-88-024: existing active `budget_mbps` is never overwritten on a rerun.
# Derivation: AC§88 — never overwrite an existing active budget_mbps.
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

cat > "$MOCK_BIN/sbd" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
CONFIG=""
BUDGET=""
DATA_DIR=""
FORCE=false
while [[ $# -gt 0 ]]; do
  case "$1" in
    --init-config) shift ;;
    --config=*) CONFIG="${1#--config=}"; shift ;;
    --config) shift; CONFIG="$1"; shift ;;
    --budget-mbps=*) BUDGET="${1#--budget-mbps=}"; shift ;;
    --budget-mbps) shift; BUDGET="$1"; shift ;;
    --data-dir=*) DATA_DIR="${1#--data-dir=}"; shift ;;
    --data-dir) shift; DATA_DIR="$1"; shift ;;
    --force) FORCE=true; shift ;;
    *) echo "mock sbd: unhandled arg $1" >&2; exit 1 ;;
  esac
done
[[ -n "$CONFIG" ]] || { echo "mock sbd: --config required" >&2; exit 1; }
if [[ -f "$CONFIG" ]] && ! $FORCE; then
  echo "Error: config file already exists: $CONFIG (use --force to overwrite)" >&2
  exit 1
fi
mkdir -p "$(dirname "$CONFIG")"
cat > "$CONFIG" <<EOF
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
budget_mbps = 10
available_default_mbps = 1.0
rotating_slots = 3

[reputation]
alpha = 0.3
EOF
MOCK
chmod +x "$MOCK_BIN/sbd"

# Pre-create an existing config with an active budget so the rerun exercises
# the "existing config" branch instead of creating a fresh one.
CONFIG="$FAKE_HOME/.starbitrage/config.toml"
mkdir -p "$(dirname "$CONFIG")"
cat > "$CONFIG" <<'EOF'
[daemon]
data_dir = "/tmp"
log_level = "info"
pid_file = "sbd.pid"

[node]
node_type = "homestar"

[api]
unix_socket = "/tmp/sbd.sock"

[network]
listen_addrs = ["/ip4/0.0.0.0/tcp/4001"]
bootstrap_nodes = []
max_peers = 50
peer_store_file = "peers.json"
budget_mbps = 10
available_default_mbps = 1.0
rotating_slots = 3

[reputation]
alpha = 0.3
EOF

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" --budget-mbps=99 >"$FAKE_HOME/install.out" 2>&1
RC=$?
[ "$RC" -eq 0 ] || { echo "FAIL: install.sh exited $RC"; cat "$FAKE_HOME/install.out"; exit 1; }

[ -f "$CONFIG" ] || { echo "FAIL: config not present"; exit 1; }
if ! grep -qE '^budget_mbps = 10$' "$CONFIG"; then
  echo "FAIL: existing budget_mbps was overwritten"
  cat "$CONFIG"
  exit 1
fi

# TC-88-024 also requires a clear notice that the existing value was kept.
if ! grep -q "Existing budget_mbps=10" "$FAKE_HOME/install.out"; then
  echo "FAIL: installer did not print existing-budget notice"
  cat "$FAKE_HOME/install.out"
  exit 1
fi
if ! grep -qF -- "--budget-mbps=99 was requested" "$FAKE_HOME/install.out"; then
  echo "FAIL: installer did not print requested-budget notice"
  cat "$FAKE_HOME/install.out"
  exit 1
fi

echo "PASS: TC-88-024"
