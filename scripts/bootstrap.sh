#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
cd "$here"

step() { printf '\n==> %s\n' "$1"; }

if ! command -v mise >/dev/null 2>&1; then
  step "Installing mise"
  if command -v brew >/dev/null 2>&1; then
    brew install mise
  else
    curl -fsSL https://mise.run | sh
    export PATH="$HOME/.local/bin:$PATH"
  fi
fi

step "Installing Rust and the tools from .mise.toml"
mise trust "$here/.mise.toml" >/dev/null
mise install

step "Setting up the voice engine"
mise run install

step "Ready"
echo "Run 'cargo x app' to open Cueframe Studio, 'cargo x check' before pushing to main."
if ! mise doctor 2>/dev/null | grep -q "activated: yes"; then
  echo "Tip: add 'eval \"\$(mise activate $(basename "$SHELL"))\"' to your shell rc so Rust, Python and uv are on PATH."
fi
