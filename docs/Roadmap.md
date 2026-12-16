# Roadmap

Future work. Nothing here is implemented until it moves into the README's status table.

1. **One app shell.** Rename Voicebox's Tauri app to Cueframe Studio (bundle id, icons, updater keys),
   bring `voicebox/tauri/src-tauri` into the Cargo workspace, and expose `cueframe-core` edits as
   Tauri commands. Keep Voicebox's voice screens working while the editor grows beside them.
2. **Storage.** Atomic, revision-checked project files with request ids, as in Cueframe; immutable
   media library; durable jobs.
3. **Multitrack audio.** Decode imported music and recordings (symphonia), mix tracks with clip
   gain and fades, per-track chains, live playback (cpal), microphone recording onto a recording track.
4. **Editor UI.** One timeline (video, narration, music, recording lanes), one inspector, chain
   editor with presets. Design from the concept art in `docs/Design/`.
5. **Voice in the timeline.** Generate narration per clip or as one continuous take through the
   sidecar; clone and keep the user's own voices; record and clean voice takes.
6. **Capture and export.** Window capture per platform (ScreenCaptureKit, Windows Graphics Capture,
   PipeWire); video composition and export; port Cueframe's Director framing and captions.
7. **MCP.** Port Cueframe's agent tools onto the shared commands.
8. **Rust inference.** Move TTS/STT into Rust (candle or ONNX Runtime) so voice works on iOS and
   Android and the Python sidecar and its GPL parts leave the shipped app.
9. **Release.** Signing and notarization per platform, licence review, updater.

Mobile (iOS, Android) targets editing, review and recording first; screen capture of other apps and
local voice generation follow platform limits and step 8.
