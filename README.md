# Cueframe Studio

Narrated product videos, voice and sound in one app: record or import footage, generate or record
voice, bring in music, cut everything on one multitrack timeline, clean it up with effect chains,
and export. Assistants can drive it through MCP.

This is the commercial successor to the macOS-only Cueframe proof of concept, which stays in its
own repository and keeps working. Nothing here is released yet.

## Status

| Part | State |
|---|---|
| `crates/core` | Projects, typed tracks (video, narration, music, recording), clips; split, trim, move with overlap and media checks; versioned JSON that refuses newer files. Per-track **tone** knobs. Narration **performance** markup (breath, laugh, cough, pauses; emotion and pitch per passage) compiled to what each voice engine can perform, with anything unsupported reported |
| `crates/audio` | Effect chains (cleanup, 8-band EQ, compressor, true-peak limiter) with latency-compensated render; the hidden voice chain behind the tone knobs; length-preserving pitch shift |
| `crates/dsp` | DSP from audio-platform, with its reference-parity tests and fixtures |
| `crates/cli` | `cueframe` binary: JSON in, JSON out. Edits and compiles performances and renders narration takes (pitch, gaps) to one WAV, runs audio through the tone chain, so the voice server uses the Rust rules instead of copying them |
| `voicebox/` | Voicebox 0.7.1, renamed Cueframe Studio (name, bundle id, visible text), inherited update checks off. Voice samples can be corrected by an LLM that keeps every spoken word; the LLM can come from the environment (Azure supported). A **Narration** page writes a script, then directs it: emotion and pitch on selected words, cues between them, a warning for anything the chosen engine can't perform, and one generated take. Four **Sound** knobs (warmth, clarity, air, evenness) re-tone the last take in place, without synthesizing again |
| Not yet wired | The Rust crates reach the app only through the voice server calling `cueframe`; there are no Tauri commands yet. Narration is a page, not yet a timeline lane, and its tone is per page, not per track. Storage, capture, export and MCP are not started. See the [roadmap](docs/Roadmap.md) |

## Develop

Requires Rust 1.99 (pinned in `rust-toolchain.toml`).

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

### Voice engine

The voice engine is Voicebox's Python server. One-time setup (Python 3.12, Bun):

```sh
cd voicebox
python3.12 -m venv backend/venv
backend/venv/bin/python -m pip install -r backend/requirements.txt
backend/venv/bin/python -m pip install --no-deps -r backend/requirements-nodeps.txt
backend/venv/bin/python -m pip install -r backend/requirements-mlx.txt   # Apple Silicon
bun install
```

Transcript correction and other LLM steps use a local Qwen model unless an OpenAI-compatible
endpoint is set in the environment, which wins over the app's saved settings. For an Azure
deployment:

```sh
export AZURE_OPENAI_ENDPOINT=https://<resource>.services.ai.azure.com
export AZURE_OPENAI_API_KEY=...            # never commit it
export CUEFRAME_LLM_MODEL=gpt-5.4-mini     # the deployment name
backend/venv/bin/python -m uvicorn backend.main:app --port 17493
```

Any other server works with `CUEFRAME_LLM_ENDPOINT` (…/v1), `CUEFRAME_LLM_MODEL` and
`CUEFRAME_LLM_API_KEY`. Reasoning models are detected and sent `max_completion_tokens`.
Run the backend tests with `backend/venv/bin/python -m pytest backend/tests` (install
`pytest pytest-asyncio` first), and the app with `bun run dev` from `voicebox/`.

See [architecture](docs/Architecture.md), [licensing](docs/Licensing.md) and [roadmap](docs/Roadmap.md).
