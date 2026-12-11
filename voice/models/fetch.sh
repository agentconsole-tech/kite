#!/usr/bin/env bash
# Downloads the Moonshine Base ONNX model the `stt` crate expects at its
# default path: a flat directory with encoder_model.onnx,
# decoder_model_merged.onnx and tokenizer.json (transcribe-rs's layout).
# Source is onnx-community/moonshine-base-ONNX on Hugging Face (MIT,
# optimum-exported from UsefulSensors/moonshine-base) — its encoder/decoder
# files live under an `onnx/` subdir there, so this flattens them on the
# way down. Not run automatically by any build step — model weights don't
# belong in git, so this is the one manual step to get the voice server
# runnable.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"

repo="https://huggingface.co/onnx-community/moonshine-base-ONNX/resolve/main"
out="moonshine-base"

if [ -f "$out/encoder_model.onnx" ] && [ -f "$out/decoder_model_merged.onnx" ] && [ -f "$out/tokenizer.json" ]; then
  echo "$out/ already present, skipping download."
  exit 0
fi

mkdir -p "$out"

echo "Downloading Moonshine Base (ONNX, ~250MB) from Hugging Face..."
curl -L --fail -o "$out/encoder_model.onnx.part" "$repo/onnx/encoder_model.onnx"
mv "$out/encoder_model.onnx.part" "$out/encoder_model.onnx"

curl -L --fail -o "$out/decoder_model_merged.onnx.part" "$repo/onnx/decoder_model_merged.onnx"
mv "$out/decoder_model_merged.onnx.part" "$out/decoder_model_merged.onnx"

curl -L --fail -o "$out/tokenizer.json.part" "$repo/tokenizer.json"
mv "$out/tokenizer.json.part" "$out/tokenizer.json"

echo "Saved to models/$out/"
