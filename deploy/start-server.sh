#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DATA="${SAVESYNC_DATA:-$ROOT/data}"
BIND="${SAVESYNC_BIND:-0.0.0.0:8787}"
BINARY="$ROOT/target/release/savesync-server"

if [[ "${1:-}" == "--build" ]] || [[ ! -x "$BINARY" ]]; then
  cargo build --release -p savesync-server --manifest-path "$ROOT/Cargo.toml"
fi

mkdir -p "$DATA"
TOKEN_FILE="$DATA/admin-token.txt"
if [[ ! -s "$TOKEN_FILE" ]]; then
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 24 >"$TOKEN_FILE"
  else
    head -c 32 /dev/urandom | base64 | tr -d '\n=' >"$TOKEN_FILE"
  fi
  chmod 600 "$TOKEN_FILE"
  echo "Generated admin token: $TOKEN_FILE"
fi
TOKEN="$(tr -d '\r\n' <"$TOKEN_FILE")"

echo
echo "SaveSync server starting"
echo "  admin UI: http://127.0.0.1:8787/admin"
echo "  data:     $DATA"
echo "  token:    $TOKEN_FILE"
echo
exec "$BINARY" --bind "$BIND" --data "$DATA" --admin-token "$TOKEN" serve
