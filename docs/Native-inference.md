# Native speech inference: evaluation (#85)

Can Studio drop the Python voice engine for transcription and speech generation by running
models in Rust? Measured on 2026-12-17 on an Apple Silicon Mac (macOS 27.2), with candle 0.9
(`candle-core`, `candle-nn`, `candle-transformers`: MIT OR Apache-2.0, pure Rust, no system
tools). The bench is `tools/bench-stt` (its own Cargo workspace, not linked into the app;
`tools/bench-stt/run.sh` reproduces it). No dependency is adopted by this evaluation.

## Transcription

**Samples.** Three tutorial-style passages (`tools/bench-stt/texts.txt`) spoken by two macOS
system voices: 6 clips, 61.5 s, 16 kHz mono. They are clean synthetic speech with exact reference
text, so they show speed, memory and gross failures, not accuracy on real microphones, accents or
noise. Word error rate counts “30” for “thirty” as an error.

**Method.** candle's Whisper encoder and decoder, greedy decoding, no timestamps, one 30-second
window per clip; real-time factor (RTF) is transcription time over audio length (lower is faster);
memory is the process's peak resident size from `/usr/bin/time -l`.

| Model (licence) | Device | WER | RTF | Peak memory | Notes |
|---|---|---|---|---|---|
| whisper-tiny.en (Apache-2.0 per its card) | CPU | 1.1% | 0.11 | 597 MB | Only “30”/“thirty” |
| whisper-tiny.en | Metal | 1.1% | 0.13 | 395 MB | Metal start-up outweighs the gain on a tiny model |
| whisper-base.en (Apache-2.0) | CPU | 43% (5/6 clips exact) | 0.21 on the 5 | 946 MB | One clip looped (“sats/sats/…”) to the token limit |
| whisper-base.en | Metal | 43% (5/6 clips exact) | 0.022 on the 5 | 667 MB | Same loop; ~45× faster than real time otherwise |
| whisper-large-v3-turbo (MIT) | — | not run | — | — | 1.6 GB of weights did not fit on this machine's disk |

**What is missing natively** compared with the Python engine: word timestamps (Studio's
captions, retakes and cut suggestions need word timings; candle's Whisper has no
cross-attention/DTW alignment, so it would have to be written), temperature fallback and
compression-ratio checks (the base.en loop above is exactly what they prevent), long-audio
windowing and voice activity detection, Parakeet (CC-BY-4.0; needs an ONNX runtime and a TDT
decoder), and MLX speed on Apple Silicon. Not compared: the current engine itself, which is not
installed on this machine (its PyTorch/MLX setup is several GB).

**Decision: go, conditionally, for transcription.** candle Whisper is permissively licensed,
needs no Python or system libraries, runs far faster than real time on Metal and fits in well
under 1 GB for base-size models. Adopt it in a later issue (#86) only together with: word
timestamps, temperature fallback with repetition checks, a measured comparison against the
current engine on real recordings, and large-v3-turbo measured on a machine with room for it.

### Adopted (#86)

`crates/stt` (`cueframe-stt`) implements it with `openai/whisper-base` (multilingual, Apache-2.0)
on the CPU. Of the conditions above: word timestamps (cross-attention DTW) and temperature fallback
with a compression-ratio check are in; so are 30-second windowing, language tokens and detection,
and a stricter no-speech rule after whisper-base turned a 440 Hz tone into "bye bye" and silence
into "you". `cargo x stt-check` on 2026-12-17 (Apple Silicon, release build, CPU):

| Sample | WER | Speed (time / audio) |
|---|---|---|
| Three English passages, Samantha, language given or detected | 2.9%, 0%, 0% | 0.24–0.29 |
| Those passages twice over with pauses, 68 s, three windows | 1.6% (one word dropped) | 0.23 |
| Spanish passage, Mónica, given or detected | 18.8% ("elige doblar" misheard) | 0.44 |
| 3 s silence, 3 s hiss | no words | — |

Every passage in the joined recording is heard starting where it was placed (within −0.1/+0.6 s).

Still open before the Python path can go (#88): accuracy on real microphone recordings and a
side-by-side with the engine's Whisper (not downloaded on this machine, and downloading it into a
person's engine was out of scope), and whisper-small or large-v3-turbo on a machine with room, to
decide whether base is good enough outside English.

## Speech generation and cloning

Not benchmarked: no candidate runs the engine's voices natively today.

| Option | Licence | Status in Rust |
|---|---|---|
| Qwen3-TTS (current engine's main model) | Apache-2.0 | No Rust implementation; candle has the Qwen3 language model but not Qwen3-TTS's speech tokenizer/codec. Porting both is the work |
| Chatterbox (cloning) | MIT | No Rust implementation; would need its token model, flow-matching decoder and vocoder ported |
| Kokoro-82M via ONNX (`ort`, onnxruntime MIT) | Apache-2.0 weights | Runs in principle, but its phonemizer is espeak-ng (GPL-3.0): a release blocker unless an English G2P is ported (misaki, Apache-2.0, is Python) |
| candle's own TTS models: Parler-TTS, MetaVoice, CSM (with Mimi/SNAC/DAC codecs) | Per model card; CSM needs a Llama 3.2 backbone (Llama licence) | Implemented in candle 0.9, but none is a model the engine offers, and cloning quality is unmeasured |

**Decision: no-go for now for generation.** Keep the Python engine for TTS and cloning until a
port of the engine's own model (Qwen3-TTS or Chatterbox) exists and is measured for quality,
speed and memory against the Python output; that is #87's first step. Do not ship Kokoro with
espeak-ng.
