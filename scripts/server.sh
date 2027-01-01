#!/usr/bin/env bash
# Run the Mazam backend (fp-server) on :3100.
# Usage:
#   ./scripts/server.sh [store-dir]
# Store dir defaults to $MAZAM_STORE, else ~/Downloads/test-library/.mazam
# (index a folder first with fp-cli to create <folder>/.mazam;
#  a missing dir is created as an empty store you can upload into).
set -euo pipefail
cd "$(dirname "$0")/.."
STORE="${1:-${MAZAM_STORE:-$HOME/Downloads/test-library/.mazam}}"
export PORT="${PORT:-3100}"
cargo build --release -p fp-server
echo "fp-server: store=$STORE port=$PORT"
exec ./target/release/fp-server "$STORE"
