#!/usr/bin/env bash
# Starts the Kite desktop app in development: `npx tauri dev` (which also runs Vite on
# http://localhost:1420). Kite is fully local: there is no server, no account and no
# sign-in. Your companies, chats and settings live in the app's data folder.
#
#   ./start.sh            run the app
#   ./start.sh -- ARGS    pass ARGS to `tauri dev`, e.g. ./start.sh -- --features semantic
#   ./stop.sh             free Vite's dev port if a run was left behind
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$PWD"

EXTRA=()
if [ "${1:-}" = "--" ]; then shift; EXTRA=("$@"); fi

# Anything left on Vite's dev port would block `tauri dev`.
pid=$(lsof -ti:1420 2>/dev/null || true)
if [ -n "$pid" ]; then
  echo "   Stopping port 1420 (pid $pid)"
  kill $pid 2>/dev/null || true
  sleep 1
fi

if [ ! -x "$ROOT/app/node_modules/.bin/tauri" ]; then
  echo "❌ The Tauri CLI is missing (app/node_modules/.bin/tauri). Run: pnpm install"
  exit 1
fi

echo "🚀 Launching Kite (npx tauri dev)..."
cd "$ROOT/app"
exec npx tauri dev ${EXTRA[@]+"${EXTRA[@]}"}
