#!/usr/bin/env bash
# Starts the voice server (Moonshine Base speech-to-text, via ONNX Runtime)
# on :8787, fetching the model first if it's missing. Kills whatever
# already holds the port so two servers never stack. No cmake needed — the
# `ort` crate downloads a prebuilt ONNX Runtime binary at build time.
#
# This is the only process Kite's Brain section needs besides the app
# itself — chat, memory and schedules run inside the app (../brain).
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

PORT="${VOICE_PORT:-8787}"
VOICE_PID=""

cleanup() {
  if [ -n "$VOICE_PID" ]; then
    echo "Stopping voice server (pid $VOICE_PID)..."
    kill "$VOICE_PID" 2>/dev/null || true
  fi
}
trap cleanup EXIT

pids=$(lsof -ti ":$PORT" 2>/dev/null || true)
if [ -n "$pids" ]; then
  echo "Port $PORT already in use (pid(s) $pids) — stopping it first..."
  kill $pids 2>/dev/null || true
  for _ in $(seq 1 20); do
    lsof -ti ":$PORT" >/dev/null 2>&1 || break
    sleep 0.25
  done
  lsof -ti ":$PORT" >/dev/null 2>&1 && kill -9 $pids 2>/dev/null || true
fi

if [ ! -f models/moonshine-base/tokenizer.json ]; then
  echo "Moonshine model missing, fetching it first..."
  ./models/fetch.sh
fi

echo "Starting voice server..."
cargo run -p voice >/tmp/voice-server.log 2>&1 &
VOICE_PID=$!
for _ in $(seq 1 120); do
  curl -s -m 1 "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1 && break
  sleep 1
done
echo "voice server up (pid $VOICE_PID, logs: /tmp/voice-server.log)"

wait "$VOICE_PID"
