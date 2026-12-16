# Architecture

One app on every platform: our own Rust UI (to build) over a Rust core for all project rules and
audio, with Voicebox's Python server running headless as the voice engine.

```text
Rust UI (to build) ──▶ cueframe-core   (projects, tracks, clips)
MCP client ─────────▶ cueframe-audio  (effect chains) ─▶ dsp
        │           ──▶ storage / capture / export   (to build)
        └──HTTP, localhost──▶ voice engine (Voicebox backend, Python, headless)
                                   └──subprocess──▶ cueframe (performance rules, rendering)
```

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `cueframe-core` | Project values, track kinds, clip timing, edit operations and their validation, project JSON | serde, uuid |
| `cueframe-audio` | Chain specs (JSON, schema 1), building and running chains, offline render | dsp, serde |
| `dsp` | Filters, dynamics, EQ, limiter, reverb, pitch and more; allocation-free | std |
| `cueframe-cli` | The `cueframe` binary: one JSON request on stdin, one JSON answer on stdout, `{"error"}` and exit 1 on failure | core, audio, hound |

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

### Narration in the voice server

Until the shell calls the crates directly, the voice server runs `cueframe` as a subprocess
(`backend/services/cueframe_cli.py`; `CUEFRAME_CLI`, else the `cueframe` sidecar beside the frozen
engine in the installed app, else the workspace's `target/` build):

- `POST /narration/edit` → `performance-edit` (from text, style a range, insert or remove a cue).
- `POST /narration/compile` → `performance-compile` with the engine's abilities; returns the
  takes and what that engine can't perform.
- `POST /narration/generate` queues a normal generation (source `narration`): each take is
  synthesized, then `narration-render` pitch-shifts takes, inserts gaps and writes one WAV.
  That clean render is kept as the generation's `original` version; with a `tone`, `tone-render`
  runs it through the voice chain into a `tone` version that becomes the default.
- `GET /narration/tone` → `tone`: the voice default (`Tone::VOICE`). The same command checks a
  tone before any synthesis starts.
- `PUT /narration/{id}/tone` re-renders a finished narration's clean take with new knobs and
  replaces its previous tone version, so turning a knob never re-synthesizes or piles up files.
  Tone versions are marked with the effect type `cueframe_tone`.

The prototype Narration page in Voicebox's React app (`app/src/components/NarrationTab`), not used
by the studio but kept as the reference for the Rust UI, keeps its draft in local storage. Selections
snap to whole words; a caret after a word places a cue after its punctuation. The **Sound** knobs
(drag up or down, arrow keys, double-click to reset) re-tone the page's last take 400 ms after the
last move and play it; a move while that take is still generating applies once it finishes.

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
