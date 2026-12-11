#!/usr/bin/env bash
# Frees Vite's dev port (1420) if a `./start.sh` run was left behind. Kite has no server.
cd "$(dirname "$0")"
pid=$(lsof -ti:1420 2>/dev/null || true)
if [ -n "$pid" ]; then
  kill $pid 2>/dev/null || true
  echo "✅ Stopped port 1420 (pid $pid)."
else
  echo "✅ Nothing running."
fi
