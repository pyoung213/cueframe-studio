# Cueframe Studio

Narrated product videos, voice and sound in one app: record or import footage, generate or record
voice, bring in music, cut everything on one multitrack timeline, clean it up with effect chains,
and export. Assistants can drive it through MCP.

This is the commercial successor to the macOS-only Cueframe proof of concept, which stays in its
own repository and keeps working. Nothing here is released yet.

## Status

| Part | State |
|---|---|
| `crates/app` | **Cueframe Studio**, the app (iced). Editor with preview, transport and a multitrack timeline (Video, Narration, Music, My Voice). Add typed tracks, drag track headers to reorder and double-click to rename, select clips, drag to move or across lanes, trim either edge, snap, split, delete, undo/redo, change a clip's speed (linked sound follows) drag, scale or crop a picture right on the preview, draw zooms and highlights there, and hide sensitive areas in every frame. Dub a cut into another language: Make dub under Language forks it, keeps each line's original words and take until it is translated and generated again, and flags untranslated lines and speakers without a voice for the language. Make landscape, portrait and square cuts: Shape in the project panel forks the open cut and fills the new frame around each shot's camera focus, with captions kept clear of phone controls and any focus that no longer fits flagged for a look before export. Record a take at the playhead into My Voice or a selected speaker lane, audition it with or without cleanup, then place or discard it. On-clip volume, pan, de-esser and tone automation, timeline clip gain and speed, lane mute and solo, track volume and four tone knobs on voice tracks, or a Clean, Podcast, Broadcast or Music bed preset on any sound track with its stage order editable on demand. Media library (import sound and pictures; files copied in). Narration page (write and reorder speaker-tagged dialogue without audio, direct cues, feelings and pitch, generate with a voice, place on a reusable named speaker lane or replace a take at its original time). Voices page (preview and rename saved voices, replace or relink project voices while keeping rendered audio, ready-made voices; a new voice in four steps: record or import, trim and loop a 5–30 second waveform selection, type or retry the transcript and review optional AI corrections, then audition private lines with editable delivery, compare takes and choose Save voice to publish it across projects). Live mixing through each voice track's tone chain, WAV export of the same mix, and WebM (VP9 + Opus) video export composed exactly like the preview. Sound check (loudness, peak, clipping and pauses, each time clickable). Projects saved atomically on every change, with named checkpoints you can restore and undo. Starts and stops the voice engine itself |
| `crates/core` | Projects, project-specific speakers and dialogue turns, media library, typed tracks (video, narration, music, recording), clips; serializable split, trim, move, delete, replacement and mix commands with overlap and media checks; versioned JSON that refuses newer files. Per-track **tone** knobs. Narration **performance** markup (breath, laugh, cough, pauses; emotion and pitch per passage) compiled to what each voice engine can perform, with anything unsupported reported |
| `crates/stt` | On-device transcription: Whisper on candle in pure Rust, words timed by dynamic time warping over cross-attention, 30-second windows, temperature fallback and no words for silence or noise. Studio uses it for word timing once its model is downloaded |
| `crates/audio` | Effect chains (cleanup, 8-band EQ, compressor, true-peak limiter) with latency-compensated render; the hidden voice chain behind the tone knobs; length-preserving pitch shift |
| `crates/dsp` | DSP from audio-platform, with its reference-parity tests and fixtures |
| `crates/cli` | `cueframe` binary: JSON in, JSON out. Edits and compiles performances and renders narration takes (pitch, gaps) to one WAV, runs audio through the tone chain, so the voice server uses the Rust rules instead of copying them |
| `voicebox/` | Voicebox 0.7.1's Python backend only, run headless as the voice engine (TTS, cloning, transcription); its React, web and Tauri apps are deleted. Cueframe adds endpoints for transcript correction by an LLM that keeps every spoken word (Azure supported), narration editing and per-engine compilation, narration generation (takes, pitch and gaps rendered by `cueframe`), and re-toning a finished take |
| MCP | `cueframe mcp` connects an MCP client to the running Studio: `connect` returns a handle bound to the open project; agents read its tracks, media, selection, scenes and timeline ranges, read and add camera zooms and highlights (`get_camera`, `camera_focus`), read and write the cast and script and speak chosen lines onto speaker lanes as a job (`get_cast`, `generate_turns`), apply command batches to live work or drafts (by the project inspector's Agent access: Review, Suggest or Edit), undo, redo and use checkpoints. Agent drafts wait in the top bar: review each proposal against the earlier version, accept or reject it on its own or send it back with a note, or accept all (after a checkpoint) or discard. See [Agents](#agents) |
| Video | Import mp4, mov, m4v, webm, mkv and avi footage (read by a separate FFmpeg process); its sound is extracted into the library and lands on a linked "Footage sound" lane that moves, trims and splits with the picture (silent footage gets none); the Video track holds it beside pictures and the preview follows the audio clock and shows the exact frame under the playhead, variable frame rate included; ← and → step one frame; video clips show cached thumbnails that follow trims and zoom |
| Artwork | Original app icon and logo in `assets/brand` (SVG source, rendered sizes and a macOS `.icns`); Studio shows the icon on its window |
| Not yet | Linked footage sound, screen capture on Windows and Linux, video export, captions, recording narration onto the timeline. See the [roadmap](docs/Roadmap.md) |

Camera moves on picture clips can zoom to a focus area, hold and return. The shared
`set_camera` command drives preview and video export. Canvas controls are still planned.

**Capture window…** on the Media page (macOS) lists open windows, counts down from 3 and records
the chosen one until Stop, then imports the recording like any video. Moving or resizing the window
keeps recording (a resized window scales into the first size); closing it stops the recording and
imports what was captured; refused Screen Recording permission imports nothing and says how to
turn it on. The pointer's position and clicks over the window are recorded with it (never keys),
follow trims, speed and placement, and agents read them with `get_capture_events`. The camera
panel's **Suggest from clicks** drafts zooms that arrive before each burst of clicks and hold
through what the narration says there.

On Windows, build from an MSVC developer prompt with the C++ tools and a recent
Windows SDK. **Capture window…** uses Windows Graphics Capture and Media Foundation
to record a silent MP4. This experimental path still needs Windows build, playback
and display scaling verification (#60).

On Linux, **Capture window…** opens the desktop picker. Choose one window,
then use **Stop** to import video without audio or click data. This experimental
path requires a ScreenCast portal with window support, PipeWire, GStreamer
tools with pipewiresrc, VP8 and WebM plugins, and ffprobe. Real desktop
verification is pending in #61.

A scene's **Fit footage to narration** retimes its footage (and linked sound) between 0.75× and
1.5×, trimming the end if needed, so the scene ends just after its last narration word; the
scene panel shows the resulting length, or why it cannot fit, and Preview fit opens a draft to
accept or discard. The inspector's **Brand style** sets the caption font, canvas colour and camera
easing, and saves them with the caption treatment as a named style any project can preview and
apply.

In Narration, save each speaker’s lines and choose **Generate script**. New takes start
at the playhead in script order. Retry a failed line or cancel it to let later lines
through. Existing takes stay playable until their replacements succeed.

Select a dialogue clip to adjust its pause in 100 ms steps. A negative pause lets the
next speaker interrupt. **Listen** plays the edit in context. For a different-length
retake, keep later lines in place or ripple them by the duration change.

In **Preview voice**, choose a saved voice to open a conversation. Direct a candidate
reply and compare the current and previous versions against the same opening line.
Only **Save voice** adds the candidate to the library.

Pick a timed narration word in Story and choose **Retake sentence**. Edit the words
and delivery, generate, then listen in context before keeping the existing timing or
moving the rest of that narration lane. **Emphasize** raises the selected words by
two semitones, up to the normal pitch limit.

MCP clients can call `get_timed_words` for a scene or time range. Read the draft
first, then use `retake_sentence` with a word ID, the draft revision, a replacement
performance and `keep` or `ripple`. Poll `get_job` for unsupported marks and the
range to audition with `render_preview` on that draft.

For a highlight, create a draft, regenerate any revised dialogue and wait for the
jobs to finish. Call `make_highlight` with the latest draft revision, `target_us`
(60000000 for a minute), ranked scene IDs in `scenes` and optional `priority_turns`.
Check `actual_us` before review. Whole scenes may leave time unused.

The [mobile prototype](crates/mobile/README.md) edits a copy of project.json.
It supports scene selection, 100 ms trims and draft review. It is source-only
and has not yet been tested on a device.

Voice previews wait for the cloning model and start automatically when it is ready. Save voice saves the previewed voice to your local library.

On first use, voice sample transcription waits up to ten minutes for the local engine to download its speech model, then retries the same recording automatically.

## Edit a voice clip

Drag the left track header to reorder tracks. Double-click a name or use **⌘R** (**Ctrl+R** on other platforms) to rename it. Enter saves and Escape cancels.

Click the waveform and press **S** to split. Drag either piece by its middle to move it, or drag an edge to trim.
Use **Gain** and **Speed** above the timeline. Press **A** or choose **Automation**, then pick a control. Click the line to add a point, drag a point to move just that one, double-click it to reset it or right-click to remove it. Hold **Shift** for fine moves. The selected point shows its exact time and value above the timeline, where you can type new ones.
Press **B** or choose **Pencil** to draw freehand across the waveform. Escape drops the stroke under way, then leaves automation, then clears the selection.
Right-click a clip for splitting, trimming, renaming, coloring and deleting. Fades need no automation: point at a sound clip and drag the gold grip in either upper corner inward, then drag the diamond to bend it. `[` fades in up to the playhead and `]` fades out from it. The clip panel takes exact seconds.

To crossfade two sound clips, drag one over the end of the other, or select one that touches another and press `C`. Drag the grips to change the length and the diamond to bend it; right-click a handle to cut straight again. The clip panel has exact seconds and equal power or linear. Each clip needs some sound left past the cut.
Drag a hollow diamond up or down to bend a sloped segment. **Option-drag** (**Alt-drag** on other platforms) works between points even when a segment is too short for a handle. Right-click the diamond to straighten the segment.
**Reset curve** clears just the selected control. **Done** returns to moving and trimming.
All audio clips offer volume and pan. Voice clips also offer de-essing. Warmth, clarity, air and evenness are available in **Track mix** with any voice preset. Custom keeps its own knob settings and tone curves. The presets share a separate set of adjustments. Right-click a knob, or click its label, to draw its curve on the selected clip; the command palette has the same as **Automate air** and so on. The rack stays open: while a clip's curve is playing, a gold bead and **Clip +40** show its value over the track's own setting. **Bypass curve** plays the track's setting and keeps the curve. **Reset curve** deletes it.
Open **Clip** to play the selection, click a timed word for sentence edits, or expand **Word timing**. Generated lines also offer **Edit narration**.
Select **Track mix** or a lane name for track effects. On a narration or recording track, raise **De-esser** to soften sharp S sounds. Zero bypasses it.

## Run it

```bash
scripts/bootstrap.sh
cargo x app
```

`scripts/bootstrap.sh` installs mise, which installs Rust, Python 3.12 and uv from `.mise.toml`, then
runs `cargo x setup`: the voice engine's Python environment and the `cueframe` tool. Run it again
after pulling a tool bump. `cargo x app` opens Cueframe Studio, which starts the voice engine out
of sight and stops it on quit. Projects live in `~/Movies/Cueframe Studio` (`CUEFRAME_PROJECTS`
overrides). The first narration asks to download its speech model (Qwen CustomVoice 1.7B, 3.4 GB).
`cargo x voice` runs just the engine on http://localhost:17493 (API docs at `/docs`); the app uses
it if it is already running.

| Command | What it does |
|---|---|
| `cargo x app` | Cueframe Studio |
| `cargo x voice` | Just the headless voice engine, reloading on changes |
| `cargo x check` | Rust format check, clippy and the Cueframe crates' tests; run it before pushing |
| `cargo x test` | Every Rust test plus the voice engine's Cueframe tests |
| `cargo x stt-check` | On-device transcription against the reference speech (macOS; downloads whisper-base) |

Every command and flag is in [docs/commands.md](docs/commands.md).

### Agents

Studio serves MCP while it is open. `cargo x setup` (or `cargo x app`) builds the `cueframe`
tool; register it with your MCP client as a stdio server, for example in Claude Code:

```bash
claude mcp add cueframe -- "$PWD/target/debug/cueframe" mcp
```

Ask for an edit in the command palette (⌘K, then "Ask agent: …"): the connected agent reads it
with `get_requests`, drafts the change and answers with `answer_request`, and the draft opens for
review. With no agent connected nothing is sent or changed.

[docs/Agent-workflow.md](docs/Agent-workflow.md) walks an agent through inspecting, proposing,
checking, revising, rendering and presenting a draft on fixture media, with a runnable client.

Start Studio first. The adapter finds it through a connection file only your user can read
(`~/Library/Application Support/Cueframe Studio/mcp.json` on macOS, `%APPDATA%\Cueframe Studio`
on Windows, `$XDG_CONFIG_HOME/cueframe-studio` elsewhere; `CUEFRAME_MCP_FILE` overrides it),
which holds a random localhost port and a token that changes on every launch. Agents call
`connect` first; its handle stops working when the connection closes or you open another
project.

### Language model

Transcript correction and other LLM steps use a local Qwen model unless an OpenAI-compatible
endpoint is set in the environment, which wins over the app's saved settings. For an Azure
deployment:

```sh
export AZURE_OPENAI_ENDPOINT=https://<resource>.services.ai.azure.com
export AZURE_OPENAI_API_KEY=...            # never commit it
export CUEFRAME_LLM_MODEL=gpt-5.4-mini     # the deployment name
cargo x app
```

To transcribe voice samples with an Azure transcription deployment instead of the local Whisper,
also set `CUEFRAME_TRANSCRIBE_MODEL` to its deployment name (for example `gpt-4o-transcribe`). It
uses the same endpoint and key. Subtitles and other timed transcripts stay on Whisper.

Any other server works with `CUEFRAME_LLM_ENDPOINT` (…/v1), `CUEFRAME_LLM_MODEL` and
`CUEFRAME_LLM_API_KEY`. Reasoning models are detected and sent `max_completion_tokens`.

See [architecture](docs/Architecture.md), [licensing](docs/Licensing.md), [native inference](docs/Native-inference.md) and [roadmap](docs/Roadmap.md).

## [Desktop walkthrough](docs/Design/README.md)

Switch between Editor and Voices in the header. Voice drafts stay open while editing the project. Cancel asks before discarding a draft.

Voice previews start with one neutral line. The local engine checks delivery options before showing them. Speech downloads and transcription have separate progress states.

Use Browse in Narration to audition library voices, then Use voice to return to the speaker. Open the row menu to rename or remove a voice.

Choose New voice to record or import audio. Trim a 5–30 second sample and choose Transcribe selection. Check the words alongside the waveform. Studio flags repeated endings for review. Then name the voice and generate a preview.

Generate a single test line. Compare the preview with the original sample or the previous take. Expand Voice settings for pitch, supported delivery and pauses.

Opening another project resets agent access to Suggest.

Choose **?** or press **⌘K** (**Ctrl+K** on other platforms) to see every command by group with its shortcut, or search by what you'd call it: “cut”, “fade”, “rename”, “loudness”. A command that can't run says why. Shortcuts never fire while you type in a field, and Escape first leaves the field, then closes what is open one step at a time.

Settings groups project format and access, captions, tools and the local engine. Select a clip or track for its inspector and press Escape to dismiss it.

Story shows scene thumbnails and clickable transcript text. Split and Delete appear when a clip is selected. Playback holds the last frame at the end.

### Narration shortcuts

In the script editor, use Command/Ctrl+1 to write and Command/Ctrl+2 to direct. On smaller windows scroll below the script for the take controls. Media keeps Import and Capture together below its title.

Click the body of a waveform to select and seek. Press S to split, leaving at least 10 ms on each side. Dragging moves the clip without seeking.

Choose **Captions** in Story to edit them over the picture. The preview shows the caption as you type it, in the cut's look: Clean, Boxed or Large, at the bottom or top. **Previous** and **Next** move between captions, and a word in Story goes to its caption. Moving on or closing keeps what you typed, as one undo step each. Captions show here even when the video won't have them. When a line is cut or retaken, its correction stays listed to use again or remove. Lines without timed words are named with a button to time them.

On a Mac, `cargo x install` puts Studio in your Applications folder. **Settings → About** shows the version, build and place of the copy that is running, and **Copy diagnostics** for a bug report, without your files, names or words. When another build is installed over the running one, a line under the top bar offers **Relaunch**. It asks first if a change isn't saved, a take isn't placed or an export is running.

An empty project offers its first steps where the picture will be: **Import video or audio**, **Write narration**, **Record your voice** or **Start a script**. Drop files there too. They go once something is on the timeline. **Projects** shows the open project with its versions and checkpoints, then your other projects with a picture, length and last edit. Each opens on the cut you left it on.

Every change is saved as you make it; the word beside the title says so. If a save fails, try again or **Save a copy** with its media somewhere else. Quitting or opening another project waits for your answer while changes aren't saved. If a project file is damaged or a save was cut off, **Projects** shows what can be recovered before you restore it. The damaged file is kept.

**Export** shows what will be made before you choose where it goes. Pick video (MP4 on compatible Macs or WebM), sound (WAV) or captions (SRT, WebVTT), the whole cut or the part marked with **I** and **O**, the picture size and frame rate, and the full mix or one track. Captions can be off, drawn in the picture, or saved in a file beside the export. Files from a marked part start at zero. On macOS, Studio selects MP4 by default for video after a short test of the system H.264 and AAC encoders succeeds. If you type an MP4 filename with another format selected, Studio asks before changing the extension. Problems that would stop the export are listed with a button that goes to them.

Export honors mutes. Sound check follows the chosen mix while monitor solo stays independent. A line at the bottom follows the file: cancel it, or play it and show it in its folder when it is done. Canceling or failing leaves an earlier file as it was, and trying again keeps your choices. Only a WAV shows its size beforehand; a WebM is made to a quality, not a size.

A word beside the project's title says how much is in progress. Click it for the list: script lines, takes, word timing, imports, exports and agents' jobs, each with Show and the Cancel, Stop or Retry that fits it. The voice engine speaks one line at a time, so later lines wait in the list and take any edits you make before their turn. When the script is spoken while you work elsewhere, a line at the bottom takes you back to it. Leaving the project or quitting stops its lines after asking; they are listed as not finished when you come back, and Generate script picks them up without repeating the ones already placed. If the voice engine stops answering, the line it had fails with a Retry, and Studio starts the engine again and carries on with the lines still waiting. If it will not start, they fail too; Retry, or **Settings → Voice engine → Start again**, tries once more.

Narration reports elapsed time, playback and take length. Cancel targets a single generation. Detach stops waiting while a request or transfer is pending. Retry reuses the unchanged script and voice. A failed regeneration can restore the last good take.

Hover a shortened clip title to read more. The playback controls stay in place when you select a clip. Tab and Shift+Tab move between focusable fields.

Drag a panel edge to resize it. Double-click its divider to restore the default width. Media and Narration share the preview area while the timeline stays full width.

Shift-click clips, or drag a rectangle from an empty part of a lane, to choose several. Drag one to move them all and keep their timing; hold **Option/Alt** to leave the originals and drag copies. Linked sound follows once. If anything would collide or start before zero, nothing moves and the clips stay chosen. Controls that edit one clip are hidden while several are chosen.

Press **L** or choose **Loop** beside Play to repeat a stretch while you adjust the sound: the marks set with **I** and **O**, or the selected clip when there are no marks. The ruler shows what repeats. Edits are heard as they are made, playback stays inside the stretch, and exports are never shortened. Moving the marks or trimming the clip moves the loop. Clearing the marks or deleting the clip turns it off.

Hold **Command/Ctrl** and scroll over the timeline to zoom where the pointer is. The zoom buttons, **=** and **-** zoom around the playhead. Press **0**, choose **Fit project** or double-click the ruler to see the whole edit.
Drag the line under a track's header to make that track taller, and double-click it to put it back.
Clips and edges stick to nearby edges, the playhead and the grid, which gets finer as you zoom in, down to single frames. A line shows what they stuck to, beside the exact start, end and length. Press **N** to turn snapping off, or hold **Command/Ctrl** while dragging to place something freely.

Narration starts with one line. Choose a voice, write the line, generate and listen, then Place. The destination shows where it will land. Script opens the cast and multi-turn tools. Select a generated clip and choose Edit narration to replace it or Cancel edit to leave it unchanged.

**How it's said** holds what every line shares. Under Delivery, start from Documentary, Conversational, Dramatic or Instructional, then change the direction, feeling and pitch they fill in. **This line** gives the open line its own. The panel shows what the next take will get, and names anything the chosen voice can't follow. Under Pronunciation, list a name and how to say it, and **Listen** speaks it in two sentences. Only whole words match; the script, search and captions keep your spelling. Takes made before a change are marked and keep their sound until you generate them again; **Generate script** redoes marked script lines.

If media files go missing, the rest keeps playing and **Media** lists what is gone, where it's used and which other cuts share it. **Search a folder…** puts back files that hold exactly what was lost, under any name, and asks about ones that only share a name. **Locate file…** takes one you choose. A file that is too short for any cut or of another kind is refused. Reattached a drive? **Look again**.

In Media, filter by type or search by name. Preview leaves the playhead alone. Drag the poster or name onto an empty compatible lane. Enter in Search adds the first match to Music or Video. Dropping files from Finder imports them into the library only.

Select an audio track header or Track mix to open the lower rack. Compare dry affects monitoring only. Drag device titles or select one and use Alt+Left/Right. Bypass preserves the slot and its settings. **Edit** opens a device in the rack: the EQ draws its response, with bands to drag, double-click to add and right-click to remove; the compressor, limiter and utility have knobs. Every value can also be typed, and each change is one undo step. The compressor and limiter show how far they turn the sound down while playing. **Reset to** the preset puts one device back; choosing another preset puts all of them back.

**Noise and breaths** on a voice track takes steady room noise (up to 18 dB) and breaths (up to 20 dB) out of its recordings, each with its own strength. **Recording** and **Cleaned** compare the two at the same voice level, and zero or Bypassed plays the recording exactly. It says what it found. It works best with at least a moment of room sound by itself. Noise that comes and goes, music under a voice, and breaths that run into a word stay, and a recording under half a second plays as it is. The recorded file never changes.

**+ Reverb** and **+ Delay** add a room or echoes to a sound track; **Take out** removes them. Neither is in any preset. Echoes always die away: feedback stops at 90%. A tail carries over gaps, into the next clip and round a loop. It stops where the cut or an exported range ends, with a 20 ms fade, so exports are no longer than the timeline; leave room after the last sound if its tail should be heard. Starting playback or an export partway through starts with nothing ringing.

**Chains** in the rack keeps a track's sound under a name: its devices, order, bypass and, on voice tracks, the de-esser and tone knobs. Open it on any track, in any project, and pick a saved chain to hear it there. Switch between the track now and the chain, then apply it as one undo step or cancel. Nothing in the project changes before that. Clips keep their curves. Chains can be renamed, duplicated and removed; projects that used one keep their own copy. They are stored in the `chains` folder beside your projects.

Track and master meters show live stereo peaks. Hover for held dBFS and click the bars to reset clipping. Click the master dBFS value to analyze loudness in LUFS and seek to findings. A mix finding selects the loudest estimated contributing clip at that instant.

Edit a narration clip and generate alternate readings. A and B loop the line with one second of context and the rest of the mix. Keep timing leaves later clips in place. Ripple shifts later lines on that track. Discard removes the take from the list and retains the recording for history.

Click an aligned Story word, drag Selection end to the last word, then choose Retake selection. Preview the join at natural speed or fit to the selection or remaining scene. Fit changes speed and pitch within 0.90–1.10×. Adjust a pause by dragging or entering milliseconds and press Apply to ripple that voice lane.
