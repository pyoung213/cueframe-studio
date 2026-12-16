# Roadmap

Future work. Nothing here is implemented until it moves into the README's status table.

1. **Video in the editor.** Decode video files for the Video track and the preview (platform
   decoders or an LGPL ffmpeg build), with their sound on its own lane. Today the Video track
   takes pictures and screenshots.
2. **Recording.** Microphone recording onto My Voice and as a voice sample; noise cleanup.
3. **Editor depth.** Track add/rename/reorder, clip colours and names, ripple delete, markers,
   keyboard trimming, waveform cache on disk, per-track effect chain editor with presets.
   A Cueframe icon and logo, our own update feed and signing key.
4. **Captions.** From narration word timing, styled and burned in or exported as SRT/VTT.
5. **Voice in the timeline.** Continuous narration across clips with word timing; generation
   progress per clip; record and clean voice takes.
6. **Capture and export.** Window capture per platform (ScreenCaptureKit, Windows Graphics Capture,
   PipeWire); video composition and export; port Cueframe's Director framing and captions.
7. **MCP.** Port Cueframe's agent tools onto the shared commands.
8. **Rust inference.** Move TTS/STT into Rust (candle or ONNX Runtime) so voice works on iOS and
   Android and the Python sidecar and its GPL parts leave the shipped app.
9. **Release.** Signing and notarization per platform, licence review, updater.

Mobile (iOS, Android) targets editing, review and recording first; screen capture of other apps and
local voice generation follow platform limits and step 8.
