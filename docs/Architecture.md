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

## Tone

People see four knobs per track: warmth, clarity, air (−1…1) and evenness (0…1). Projects
store only those values. `cueframe_audio::tone::voice_chain` turns them into the hidden chain:
80 Hz rumble cut, a low shelf for warmth, a mud cut and presence bell for clarity, a high shelf
for air, an RMS compressor whose threshold, ratio and make-up follow evenness, and a −1 dBFS
limiter. Each knob moves its band by about ±3 dB; the chain itself is never shown.

## Performance

A narration clip can carry a `Performance`: an ordered list of text passages, each with an
emotion and a pitch offset (−6…+6 semitones), and cues between them (breath, pause, laugh,
chuckle, sigh, cough, gasp, clear throat). Edits address character offsets in the words, split
passages as needed, and fail without changing anything.

`Performance::compile` takes an engine's abilities (the bracket tags it performs and whether it
follows a prose instruction, from Voicebox's `GET /engines`) and returns the takes to synthesize:

- Emotion becomes a prose instruction on instruct engines (Qwen CustomVoice/VoiceDesign), a
  leading tag on tag engines that have one (Chatterbox Turbo: angry, happy, surprised,
  sarcastic, whispering), and is otherwise listed as unsupported.
- Cues become inline tags where the engine performs them. A breath it cannot voice becomes a
  350 ms gap; a pause is always a gap. Other cues are listed as unsupported, never dropped silently.
- Pitch is applied after synthesis with `cueframe_audio::pitch::shift` (WSOLA time-stretch plus
  resampling), which keeps the take's length so word timing holds.

## Voice

Voicebox runs TTS, cloning and transcription in its Python backend (MLX on Apple Silicon, PyTorch
elsewhere). The plan is in [Roadmap](Roadmap.md): first launch it as a sidecar behind the studio's
own shell, then move inference into Rust so voices work on iOS and Android and the Python runtime
and its GPL parts leave the shipped app.

The voice library is Voicebox's profiles: record, capture or upload a sample, transcribe it with
Whisper, then edit the transcript. **Fix with AI** (`POST /transcribe/correct`) asks the LLM to
correct misheard words and punctuation while keeping every spoken word, fillers included,
because the transcript must match the recording for cloning. Voicebox's own refinement prompt
removes fillers and is meant for dictation, not samples.

An LLM named in the environment (`CUEFRAME_LLM_*`, or `AZURE_OPENAI_*` with
`CUEFRAME_LLM_MODEL`) wins over the endpoint saved in the app's settings, so keys stay out of
the database. Endpoints must be HTTPS (or localhost).
