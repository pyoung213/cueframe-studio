#!/usr/bin/env bash
# Reproduces docs/Native-inference.md's transcription numbers on macOS: speaks texts.txt with two
# system voices, downloads Whisper weights from Hugging Face and transcribes on CPU and Metal.
# Needs ~0.5 GB free for tiny.en and base.en (large-v3-turbo adds 1.6 GB). Not part of the app.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="${BENCH_DIR:-$(mktemp -d)}"
mkdir -p "$work/samples" "$work/models"
while IFS='|' read -r id text; do
  for voice in Samantha Daniel; do
    say -v "$voice" -o "$work/samples/$id-$voice.aiff" "$text"
    ffmpeg -v error -y -i "$work/samples/$id-$voice.aiff" -ar 16000 -ac 1 "$work/samples/$id-$voice.wav"
  done
done < "$here/texts.txt"
cargo build --release --features metal --manifest-path "$here/Cargo.toml"
for model in ${MODELS:-whisper-tiny.en whisper-base.en}; do
  mkdir -p "$work/models/$model"
  for file in config.json tokenizer.json model.safetensors; do
    [ -s "$work/models/$model/$file" ] ||
      curl -sfL -o "$work/models/$model/$file" "https://huggingface.co/openai/$model/resolve/main/$file"
  done
  for device in cpu metal; do
    /usr/bin/time -l "$here/target/release/bench-stt" "$work/models/$model" "$device" - \
      "$work"/samples/*.wav > "$work/$model-$device.jsonl" 2> "$work/$model-$device.time"
    echo "$model $device: $(grep 'maximum resident' "$work/$model-$device.time")"
  done
done
echo "Transcripts in $work/*.jsonl"
