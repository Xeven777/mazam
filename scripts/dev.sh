#!/usr/bin/env bash
# Run backend (:3100) + frontend (:5173) together. Ctrl-C stops both.
# Usage: ./scripts/dev.sh [store-dir]   (same default as scripts/server.sh)
set -euo pipefail
cd "$(dirname "$0")/.."
STORE="${1:-${MAZAM_STORE:-$HOME/Downloads/test-library/.mazam}}"
export PORT="${PORT:-3100}"
cargo build --release -p fp-server
echo "fp-server: store=$STORE port=$PORT"
./target/release/fp-server "$STORE" &
SERVER_PID=$!
trap 'kill $SERVER_PID 2>/dev/null || true' EXIT INT TERM
sleep 1
cd web
bun run dev --port 5173
