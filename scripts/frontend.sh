#!/usr/bin/env bash
# Run the Mazam frontend dev server (Vite) on :5173. Proxies API/WS to :3100.
set -euo pipefail
cd "$(dirname "$0")/../web"
exec bun run dev --port 5173
