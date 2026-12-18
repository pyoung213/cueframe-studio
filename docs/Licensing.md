# Licensing and provenance

Cueframe Studio is intended to ship as a closed-source commercial product. Everything bundled into
the shipped app must allow that.

## Vendored code

| Path | From | Licence | Notes |
|---|---|---|---|
| `voicebox/` | github.com/jamiepine/voicebox at `3448b18eb769349bf64a1e54737aa368a1446678` (2026-12-16, v0.7.1), without history | MIT (source) | Keep `voicebox/LICENSE` and the copyright notice in the shipped app's credits. Modified here: rebrand, update checks off, LLM from the environment, reasoning-model requests, transcript correction, private voice auditions and name-only profile updates, hosted transcription (`CUEFRAME_TRANSCRIBE_MODEL`) |
| `crates/dsp`, `fixtures/` | audio-platform `plugins/dsp` and `fixtures/` at `b2e3c58` | Owner's own code | Same author; no third-party code |

## Voicebox components that cannot ship as they are

Voicebox's *source* is MIT, but its released binaries are GPL-3.0 because the Python sidecar bundles:

| Component | Licence | Used for | Plan |
|---|---|---|---|
| pedalboard | GPL-3.0 | Audio effects | Replace with `cueframe-audio` chains |
| espeak-ng (espeakng-loader, piper_phonemize) | GPL-3.0+ | Phonemes for Kokoro and similar engines | Drop those engines or use a permissive phonemizer |
| phonemizer-fork | GPL-3.0 | Phonemes | Same |
| pykakasi | GPL-3.0+ | Japanese readings | Drop or replace |

LGPL pieces (FFmpeg/LAME as separate executables, soxr, num2words) are acceptable if they stay
dynamically linked or separate processes, with their notices and source offers.

## FFmpeg

Studio reads video by running `ffprobe` and `ffmpeg` as separate processes (`crates/app/src/video.rs`);
nothing links against FFmpeg's libraries. For development `.mise.toml` installs conda-forge's
FFmpeg 8.1.2, whose current macOS build is configured with `--enable-gpl` (x264, x265). That is
acceptable on a developer machine but **must not ship**: release builds must bundle an FFmpeg built
without `--enable-gpl` and `--enable-nonfree` (no x264/x265) but with `--enable-libvpx` and
`--enable-libopus` (BSD-licensed), which video export uses to write WebM with VP9 and Opus, place `ffmpeg` and
`ffprobe` beside the Studio executable (Studio looks there before the PATH; `CUEFRAME_FFMPEG_DIR`
overrides both), and include FFmpeg's LGPL notice and source offer. H.264/HEVC decoding may still
need patent review per market. MPL-2.0 crates
(symphonia, cssparser) are acceptable with their notices.

## Model weights

Each TTS/STT/LLM model has its own licence, separate from the code. Before a model is offered in
the shipped app, record its licence here and confirm it allows commercial use and redistribution
(or download on demand under the user's acceptance). Known now:

| Model | Status |
|---|---|
| OmniVoice | CC-BY-NC: **excluded** from commercial builds |
| Qwen3-TTS family, Chatterbox, Kokoro, LuxTTS, TADA, Whisper, Parakeet, Qwen3 LLM | **To check** |

This page tracks engineering facts, not legal advice; have the final list reviewed before release.
