#!/usr/bin/env bash
# Run Kite in development with the local ONNX semantic model enabled.
# Override any value from the shell, e.g. KITE_ONNX_MODEL=jina-code-v2 ./run.sh
set -euo pipefail
cd "$(dirname "$0")"

export KITE_ONNX_ENABLE=1
export KITE_ONNX_MODEL="${KITE_ONNX_MODEL:-bge-small}"
export KITE_ONNX_MODEL_REVISION="${KITE_ONNX_MODEL_REVISION:-main}"
export KITE_ONNX_MODEL_BASE_URL="${KITE_ONNX_MODEL_BASE_URL:-https://github.com/DivyamCode/models/releases/download}"
export KITE_ONNX_RUNTIME_BASE_URL="${KITE_ONNX_RUNTIME_BASE_URL:-https://github.com/DivyamCode/models/releases/download/onnxruntime}"
export KITE_ONNX_RUNTIME_SHA256="${KITE_ONNX_RUNTIME_SHA256:-2bcfaafa9ff0a3a94f78e3af2f135ffde5bb2d79b08e83a50dbc450b0d20ddae}"

exec npx tauri dev --features semantic "$@"
