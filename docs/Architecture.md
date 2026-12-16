# Architecture

One app on every platform: a Tauri 2 shell (from Voicebox) with a React interface, a Rust core
for all project rules and audio, and, for now, Voicebox's Python model server as a hidden sidecar.

```text
React UI ──Tauri commands──▶ app shell (Rust) ──▶ cueframe-core   (projects, tracks, clips)
MCP client ──stdio──────────▶      │          ──▶ cueframe-audio  (effect chains) ─▶ dsp
                                   │          ──▶ storage / capture / export   (to build)
                                   └──HTTP, localhost──▶ voice sidecar (Voicebox backend, Python)
```

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `cueframe-core` | Project values, track kinds, clip timing, edit operations and their validation, project JSON | serde, uuid |
| `cueframe-audio` | Chain specs (JSON, schema 1), building and running chains, offline render | dsp, serde |
| `dsp` | Filters, dynamics, EQ, limiter, reverb, pitch and more; allocation-free | std |

## Timeline model

Time is in microseconds (`u64`), so cuts can land between video frames and at sample accuracy.
A project holds typed tracks. Video clips go only on video tracks and audio clips only on narration,
music or recording tracks. Clips on a track are sorted and never overlap. Every edit either succeeds
whole or leaves the project unchanged. Trimming a clip's start moves its source in-point with it,
and cannot reach before the source. A track can name one effect chain.

Project and chain files carry a `schema_version`. A newer version is refused before decoding,
so it is never rewritten.

## Effect chains

A chain is a list of up to 16 effects: `cleanup`, `equalizer` (up to 8 bands), `compressor` and
`limiter`. It runs on 32-bit float stereo frames. `Chain::process` keeps state across calls and is
safe on the audio thread. `Chain::render` processes a whole clip and removes the chain's latency.
`crates/audio/chains/voice-clean.json` is the built-in narration cleanup. Its structure follows
audio-platform's `plugins/chains`, but each slot holds its settings inline instead of a plug-in preset.

## Voice

Voicebox runs TTS, cloning and transcription in its Python backend (MLX on Apple Silicon, PyTorch
elsewhere). The plan is in [Roadmap](Roadmap.md): first launch it as a sidecar behind the studio's
own shell, then move inference into Rust so voices work on iOS and Android and the Python runtime
and its GPL parts leave the shipped app.
