# Cueframe Studio

Narrated product videos, voice and sound in one app: record or import footage, generate or record
voice, bring in music, cut everything on one multitrack timeline, clean it up with effect chains,
and export. Assistants can drive it through MCP.

This is the commercial successor to the macOS-only Cueframe proof of concept, which stays in its
own repository and keeps working. Nothing here is released yet.

## Status

| Part | State |
|---|---|
| `crates/core` | Projects, typed tracks (video, narration, music, recording), clips; split, trim, move with overlap and media checks; versioned JSON that refuses newer files |
| `crates/audio` | JSON effect chains (cleanup, 8-band EQ, compressor, true-peak limiter) with latency-compensated offline render; built-in **Clean Voice** chain |
| `crates/dsp` | DSP from audio-platform, with its reference-parity tests and fixtures |
| `voicebox/` | Voicebox 0.7.1 source, unmodified, to become the app shell and voice engine |
| App shell, storage, capture, export, MCP | Not started; see the [roadmap](docs/Roadmap.md) |

## Develop

Requires Rust 1.99 (pinned in `rust-toolchain.toml`).

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

Voicebox builds on its own for now: see [voicebox/README.md](voicebox/README.md) (Bun, Python 3.11+, Tauri 2).

See [architecture](docs/Architecture.md), [licensing](docs/Licensing.md) and [roadmap](docs/Roadmap.md).
