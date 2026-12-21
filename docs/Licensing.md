# Licensing and provenance

Cueframe Studio is intended to ship as a closed-source commercial product. Everything bundled into
the shipped app must allow that.

## What ships and what does not

| Component | Ships? | Licence | Notice duties |
|---|---|---|---|
| `cueframe-studio`, `cueframe` (our crates, `crates/dsp`) | Yes | Ours (`UNLICENSED`, closed) | None |
| Third-party Rust crates linked into those two binaries | Yes | See below; checked by `cargo x licenses` | Licence texts (and Apache NOTICE files) in the app's credits; MPL-2.0 symphonia: say where its source is |
| `cueframe-capture` (macOS window capture, `crates/app/capture/macos.swift`) | Yes | Ours; uses Apple's ScreenCaptureKit and AVFoundation system frameworks | None |
| Windows capture helper | Our C++ code using Windows Graphics Capture, D3D11 and Media Foundation system APIs | Ours | No bundled encoder |
| Linux window capture | zbus and rustix (MIT) for portal D-Bus calls, file descriptor transfer and process signals unavailable in std. GStreamer tools and plugins are external system programs, never bundled or linked. | MIT for both Rust crates | Include their MIT notices |
| FFmpeg `ffmpeg` / `ffprobe` executables | Yes, as separate processes | LGPL build required (see FFmpeg) | LGPL notice and source offer |
| Voice engine (`voicebox/backend`, Python runtime and packages) | Not yet decided: today it is a development sidecar | MIT source; GPL packages inside | See "Voicebox components" |
| Model weights | Not bundled; downloaded on first use | Per model, below | Per model, below |
| `xtask`, `scripts/`, `voicebox/` web/Tauri apps (deleted), mise/conda FFmpeg, pytest, uv | No (development only) | Various | None |

### Rust crates

`cargo x licenses` (part of `cargo x check`) walks the normal dependencies of `cueframe-studio` and
`cueframe-cli` on every target and fails when a crate has no SPDX licence, or no choice of
licences that are all allowed. Allowed: MIT, Apache-2.0 (with or without LLVM-exception),
BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, Unlicense, CC0-1.0, 0BSD, BSL-1.0, NCSA,
MPL-2.0. GPL, LGPL and AGPL are allowed only as one choice beside an allowed one (taken as the
allowed one). On 2026-12-17 it found 583 crates and no blockers (the rise from 517 is candle,
tokenizers and their dependencies for on-device transcription, all MIT/Apache-2.0 or similar).
Notable entries:

| Crate | Licence | Taken as |
|---|---|---|
| symphonia and its codec crates (12) | MPL-2.0 | MPL-2.0: file-level copyleft, unmodified, source location in credits |
| self_cell (via cosmic-text) | Apache-2.0 OR GPL-2.0-only | Apache-2.0 |
| r-efi (UEFI targets only, not built for desktop) | MIT OR Apache-2.0 OR LGPL-2.1+ | MIT |
| libfuzzer-sys (via rav1e, only under `cfg(fuzzing)`, not built) | (MIT OR Apache-2.0) AND NCSA | — |

## Release blockers

Each of these must be resolved before a commercial release:

1. **No third-party notices file yet.** The app needs a credits screen or file with each shipped
   crate's licence text, FFmpeg's LGPL notice and source offer, Voicebox's MIT notice and model
   attributions. Nothing generates it yet.
2. **FFmpeg build.** Only the development (GPL) build exists; an LGPL build with VP9/Opus must be
   produced and bundled (see FFmpeg).
3. **Voice engine GPL packages.** pedalboard, pykakasi, and espeak-ng/phonemizer (pulled in for
   Kokoro and misaki) are GPL; the Python sidecar cannot ship with them (see below and #88).
4. **Model weights:** OmniVoice is non-commercial and must stay out; TADA needs a decision on the
   Llama 3.2 licence; Parakeet needs attribution (CC-BY-4.0).
5. **Packaging.** There is no packaged build to inspect yet; the check covers what Cargo links.
   When release packaging lands (#88, #89), check the bundle's files against this table.

## Vendored code

| Path | From | Licence | Notes |
|---|---|---|---|
| `voicebox/` | github.com/jamiepine/voicebox at `3448b18eb769349bf64a1e54737aa368a1446678` (2026-12-16, v0.7.1), without history | MIT (source) | Keep `voicebox/LICENSE` and the copyright notice in the shipped app's credits. Modified here: rebrand, update checks off, LLM from the environment, reasoning-model requests, transcript correction, private voice auditions and name-only profile updates, hosted transcription (`CUEFRAME_TRANSCRIBE_MODEL`) |
| `crates/stt/src/model.rs` | candle-transformers 0.9.2 `models/whisper/model.rs` (itself after OpenAI's `whisper/model.py`, MIT) | MIT OR Apache-2.0 | Keep candle's licence text in the credits. Modified here: tracing spans removed, plain `candle_nn` linear layers, decoder cross-attention weights kept for word timing |
| `crates/dsp`, `fixtures/` | audio-platform `plugins/dsp` and `fixtures/` at `b2e3c58` | Owner's own code | Same author; no third-party code. The rack's reverb and delay (`reverb.rs`, `echo.rs`) are from here, unmodified |
| `fixtures/speech/lj-speech.m4a` | One clip of the LJ Speech dataset (keithito.com/LJ-Speech-Dataset), re-encoded as AAC | Public domain | Test audio only; not shipped |

## Artwork

The app icon and logo in `assets/brand` are original to Cueframe Studio, drawn from scratch as SVG
in December 2026 with no third-party artwork; their provenance is in `assets/brand/README.md`. The
logo's name is set in Fira Sans (SIL Open Font License 1.1), which iced already bundles. Voicebox's
icons were deleted with its UI and none ship.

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

## MP4 export (H.264 and AAC)

The project owner confirmed licensing clearance on 2026-12-20 for the proposed macOS route. Studio uses Apple’s system encoders through the existing external FFmpeg process. No additional codec library is bundled. The owner’s confirmation is the basis for enabling this path. No licence agreements were independently reviewed here.

| Encoder | Where | Code licence | Patents |
|---|---|---|---|
| VideoToolbox H.264 and AudioToolbox AAC, through FFmpeg's `h264_videotoolbox` and `aac_at` | macOS | System frameworks; both work in an LGPL FFmpeg | macOS licenses AVC for a consumer's personal, non-commercial use only and says commercial use needs additional licensing (macOS licence agreement, H.264/AVC notice) |
| Media Foundation H.264 and AAC, through FFmpeg's `h264_mf` and `aac_mf` | Windows | System frameworks; LGPL FFmpeg | Windows terms not reviewed; nothing tested |
| libx264 | Any | GPL: must not ship | Same patents |
| libopenh264 | Any | BSD | Cisco's royalty cover applies to the binary Cisco distributes, not to one we build; terms not reviewed |
| FFmpeg's own `aac` | Any | LGPL | Same AAC patents |

- **H.264 pool (Via LA).** Its [briefing](https://via-la.com/wp-content/uploads/2025/09/avcweb.pdf)
  charges encoder and decoder products nothing for the first 100,000 units a year, then $0.20 each,
  and free internet video nothing. That term ended on 2025-12-31, so the current one must be checked.
- **AAC pool (Via LA).** Its [programme page](https://www.via-la.com/licensing-programs/aac/) charges
  nothing for distributing AAC, but makers of encoders need a licence, charged per unit. No free
  allowance was found.

**Tested platforms on 2026-12-20**

| Platform | Encoder and playback checks | MP4 export |
|---|---|---|
| macOS 26.7.3 arm64 | FFmpeg 8.1.2 with VideoToolbox H.264 and AudioToolbox AAC. QuickTime Player played an 18 s, 1920 × 1080, 30 fps cut with stereo audio and burned captions. | Enabled after a successful test encode |
| macOS without usable system encoders | Restricted process listed both but failed to open them. | WebM fallback |
| Windows and Linux | Untested and outside this clearance | Disabled |

## Model weights

Each TTS/STT/LLM model has its own licence, separate from the code. Before a model is offered in
the shipped app, record its licence here and confirm it allows commercial use and redistribution
(or download on demand under the user's acceptance). Known now:

Licences as the Hugging Face model cards state them on 2026-12-17 (repositories named in
`voicebox/backend`):

| Model | Repositories | Licence | Status |
|---|---|---|---|
| OmniVoice | k2-fsa/OmniVoice | CC-BY-NC (no SPDX tag on the card) | **Excluded** from commercial builds |
| TADA | HumeAI/tada-1b, tada-3b-ml (codec: MIT) | Llama 3.2 Community Licence | **Blocker until reviewed**: commercial use allowed with conditions (attribution, acceptable-use policy, user cap) |
| Parakeet TDT 0.6B v3 | nvidia/…, istupakov/…-onnx, mlx-community/… | CC-BY-4.0 | Allowed with attribution |
| Kokoro-82M | hexgrad/Kokoro-82M | Apache-2.0 | Weights allowed; its phonemizer (espeak-ng) is GPL, see blockers |
| Qwen3-TTS (0.6B/1.7B Base, CustomVoice, VoiceDesign) and mlx conversions | Qwen/…, mlx-community/… | Apache-2.0 | Allowed |
| Qwen3 LLM (0.6B, 1.7B, 4B) and mlx 4-bit conversions | Qwen/…, mlx-community/… | Apache-2.0 | Allowed |
| Chatterbox, Chatterbox Turbo, multilingual mlx | ResembleAI/…, mlx-community/… | MIT | Allowed |
| LuxTTS | YatharthS/LuxTTS | Apache-2.0 | Allowed |
| Whisper base/small/medium/large-v3 | openai/… | Apache-2.0 | Allowed; `openai/whisper-base` is what Studio downloads for on-device word timing (attribute OpenAI in the credits) |
| Whisper large-v3-turbo | openai/whisper-large-v3-turbo | MIT | Allowed |

A card's licence is the publisher's statement; conversions (mlx-community, onnx) inherit the
original's terms whatever their own card says.

Native inference options and their licences are evaluated in docs/Native-inference.md.

This page tracks engineering facts, not legal advice; have the final list reviewed before release.
