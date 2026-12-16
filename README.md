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
| `voicebox/` | Voicebox 0.7.1's Python backend, run headless as the voice engine (TTS, cloning, transcription). Cueframe adds endpoints for transcript correction by an LLM that keeps every spoken word (Azure supported), narration editing and per-engine compilation, narration generation (takes, pitch and gaps rendered by `cueframe`), and re-toning a finished take with the four tone knobs. Voicebox's React and Tauri UI are not used; a Narration page and tone knobs prototyped there are a reference for the Rust UI |
| Not yet wired | No studio UI yet: it will be our own Rust UI over the crates and the voice engine. Storage, capture, export and MCP are not started. See the [roadmap](docs/Roadmap.md) |

## Run it

```bash
scripts/bootstrap.sh
cargo x voice
```

`scripts/bootstrap.sh` installs mise, which installs Rust, Python 3.12 and uv from `.mise.toml`, then
runs `cargo x setup`: the voice engine's Python environment and the `cueframe` tool. Run it again
after pulling a tool bump. `cargo x voice` starts the voice engine headless on
http://localhost:17493 (API docs at `/docs`). Voicebox's own React and Tauri UI is not used; the
studio's UI will be our own Rust UI.

| Command | What it does |
|---|---|
| `cargo x voice` | The headless voice engine, reloading on changes |
| `cargo x check` | Rust format check, clippy and the Cueframe crates' tests; run it before pushing |
| `cargo x test` | Every Rust test plus the voice engine's Cueframe tests |

Every command and flag is in [docs/commands.md](docs/commands.md).

### Language model

Transcript correction and other LLM steps use a local Qwen model unless an OpenAI-compatible
endpoint is set in the environment, which wins over the app's saved settings. For an Azure
deployment:

```sh
export AZURE_OPENAI_ENDPOINT=https://<resource>.services.ai.azure.com
export AZURE_OPENAI_API_KEY=...            # never commit it
export CUEFRAME_LLM_MODEL=gpt-5.4-mini     # the deployment name
cargo x voice
```

Any other server works with `CUEFRAME_LLM_ENDPOINT` (…/v1), `CUEFRAME_LLM_MODEL` and
`CUEFRAME_LLM_API_KEY`. Reasoning models are detected and sent `max_completion_tokens`.

See [architecture](docs/Architecture.md), [licensing](docs/Licensing.md) and [roadmap](docs/Roadmap.md).
