#!/usr/bin/env bash
# TC-88-034: sb_create_passphrase_source() (permanent since #120 3A) never overwrites an existing file.
# Derivation: defense-in-depth guard for the creator function.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
trap 'rm -rf "$T" "$FAKE_HOME"' EXIT

mkdir -p "$FAKE_HOME/.config/starbitrage"
_pass_file="$FAKE_HOME/.config/starbitrage/keystore.pass"
printf 'pre-existing-passphrase-content\n' > "$_pass_file"
chmod 600 "$_pass_file"
_before_mode=$(stat -c %a "$_pass_file")

# Stub info() so sourcing the creator function does not write to stdout.
info() { :; }

# Source only the creator function definition from install.sh.
source <(sed -n '/^sb_create_passphrase_source() {/,/^}/p' install.sh)

# Call the creator directly against the existing file.
sb_create_passphrase_source

# Content must be unchanged.
[ "$(cat "$_pass_file")" = "pre-existing-passphrase-content" ] || { echo "FAIL: existing keystore.pass was overwritten"; exit 1; }

# Mode must be unchanged.
_after_mode=$(stat -c %a "$_pass_file")
[ "$_before_mode" = "$_after_mode" ] || { echo "FAIL: mode changed from $_before_mode to $_after_mode"; exit 1; }

echo "PASS: TC-88-034"
