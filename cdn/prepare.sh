#!/usr/bin/env bash
# One command: fill cdn/ with both models and this machine's ONNX Runtime.
#
#   ./prepare.sh                         # bge-small + jina-code-v2 + runtime
#   ALL=1 ./prepare.sh                   # models + every supported runtime
#   ./prepare.sh bge-small               # only bge-small
#   ./prepare.sh jina-code-v2            # only jina-code-v2
set -euo pipefail
cd "$(dirname "$0")"

if [ "$#" -eq 0 ]; then
  models=(bge-small jina-code-v2)
else
  models=("$@")
fi
ort_version="${ORT_VERSION:-1.20.0}"

fetch() {
  local url="$1" dest="$2"
  if [ -s "$dest" ]; then
    echo "  have  $dest"
    return
  fi
  mkdir -p "$(dirname "$dest")"
  echo "  fetch $url"
  curl -fL --retry 3 --continue-at - --progress-bar -o "$dest" "$url"
  [ -s "$dest" ] || { echo "empty download: $dest" >&2; exit 1; }
}

prepare_model() {
  local model="$1" repo folder
  case "$model" in
    bge-small)
      repo="Xenova/bge-small-en-v1.5"
      folder="bge-small"
      ;;
    jina-code-v2|jina)
      model="jina-code-v2"
      repo="jinaai/jina-embeddings-v2-base-code"
      folder="jina-code-v2"
      ;;
    *)
      echo "usage: $0 [bge-small|jina-code-v2 ...]" >&2
      exit 2
      ;;
  esac

  echo "1/3  model: $model"
  # fastembed publishes model.onnx under onnx/ in the HF repo; the CDN is flat.
  for file in model.onnx tokenizer.json config.json special_tokens_map.json tokenizer_config.json; do
    if [ "$file" = "model.onnx" ]; then
      src="onnx/model.onnx"
    else
      src="$file"
    fi
    fetch "https://huggingface.co/$repo/resolve/main/$src" "$folder/$file"
  done
}

for model in "${models[@]}"; do
  prepare_model "$model"
done

echo "2/3  ONNX Runtime: v$ort_version"
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) current="macos-arm64" ;;
  Darwin/x86_64) current="macos-x64" ;;
  Linux/x86_64) current="linux-x64" ;;
  Linux/aarch64|Linux/arm64) current="linux-arm64" ;;
  *) current="" ;;
esac

if [ "${ALL:-0}" = "1" ]; then
  platforms=(macos-arm64 macos-x64 linux-x64 linux-arm64 windows-x64)
else
  if [ -z "$current" ]; then
    echo "unknown platform; run ALL=1 $0" >&2
    exit 2
  fi
  platforms=("$current")
fi

for platform in "${platforms[@]}"; do
  case "$platform" in
    macos-arm64) file="onnxruntime-osx-arm64-$ort_version.tgz" ;;
    macos-x64) file="onnxruntime-osx-x86_64-$ort_version.tgz" ;;
    linux-x64) file="onnxruntime-linux-x64-$ort_version.tgz" ;;
    linux-arm64) file="onnxruntime-linux-aarch64-$ort_version.tgz" ;;
    windows-x64) file="onnxruntime-win-x64-$ort_version.zip" ;;
    *) echo "unknown platform $platform" >&2; exit 2 ;;
  esac
  fetch "https://github.com/microsoft/onnxruntime/releases/download/v$ort_version/$file" \
    "onnxruntime/$file"
done

echo "3/3  checksums"
for file in onnxruntime/*.tgz onnxruntime/*.zip; do
  [ -e "$file" ] || continue
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file"
  else
    shasum -a 256 "$file"
  fi
done | tee onnxruntime/checksums.txt

cat <<EOF

Done. Upload the CONTENTS of cdn/ to your CDN, preserving the folders:

  bge-small/       default model
  jina-code-v2/    code model
  onnxruntime/     the runtime archive(s)

Then set:

  KITE_ONNX_ENABLE=1
  KITE_ONNX_MODEL=bge-small        # or jina-code-v2
  KITE_ONNX_MODEL_REVISION=main
  KITE_ONNX_MODEL_BASE_URL=https://your-cdn.example.com
  KITE_ONNX_RUNTIME_BASE_URL=https://your-cdn.example.com/onnxruntime
  KITE_ONNX_RUNTIME_SHA256=<sha from onnxruntime/checksums.txt>
EOF
