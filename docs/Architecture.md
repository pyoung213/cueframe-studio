# Architecture

One app on every platform: Cueframe Studio, an iced app over a Rust core for all project rules
and audio, with Voicebox's Python server running headless as the voice engine.

```text
cueframe-studio (iced) ──▶ cueframe-core   (projects, media, tracks, clips, performance)
                       ──▶ cueframe-audio  (tone chains) ─▶ dsp
                       ──▶ rodio/symphonia (decode, output)
        └──HTTP, localhost──▶ voice engine (Voicebox backend, Python, headless, started by the app)
                                   └──subprocess──▶ cueframe (performance rules, rendering)
```

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `cueframe-studio` | The app: pages, timeline canvas, mixer, project storage, voice-engine client and supervisor | core, audio, iced, rodio, reqwest, rfd |
| `cueframe-core` | Project values, media library, track kinds, clip timing, edit operations and their validation, project JSON | serde, uuid |
| `cueframe-audio` | Chain specs (JSON, schema 1), building and running chains, offline render | dsp, serde |
| `dsp` | Filters, dynamics, EQ, limiter, reverb, pitch and more; allocation-free | std |
| `cueframe-cli` | The `cueframe` binary: one JSON request on stdin, one JSON answer on stdout, `{"error"}` and exit 1 on failure | core, audio, hound |

## The app

`crates/app` is one iced window: a top bar (project, Media/Narration/Voices, agent drafts,
undo/redo, save state, export) over the editor. Media, Narration and Voices open as a drawer beside
the canvas, so the playhead, selection and playback carry on underneath; choosing the open one
again closes it. `layout.rs` decides which side panels fit: the canvas keeps at least 480 px, the
story panel collapses first and then the inspector, and an open drawer takes the story panel's
place. The top bar and transport wrap instead of clipping in narrow windows, and ⌘E exports from
anywhere but the project list, as Space plays.

- **Editor.** Preview of the picture under the playhead, transport, and the timeline canvas
  (`timeline.rs`): a scrubbable ruler, one lane per track, waveforms from 10 ms peaks. Dragging a
  clip moves it (across lanes of the same media), dragging an edge trims it, and both snap to clip
  edges and the playhead. Every edit goes through `cueframe-core`, so a refused edit changes
  nothing and says why. Story and the inspector sit beside the preview so opening either preserves timeline width. Audio gain, speed and waveform drawing live above the timeline.
  Drawing hides the clip inspector. Voice clips show playable text using the same word links
  and sentence actions as Story. Music leaves the inspector closed until requested.
  The Clip button preserves selection when closed. Track mix owns level, presets, voice
  de-essing and tone or music ducking. Lane headers own mute and solo. Each drag is one undo step.
- **Media.** Import copies a file into the project's `media/` folder under a new name and records
  it as an asset; audio is decoded once on import, so files that can't play are refused.
- **Narration.** The performance editor: Write for the words, Direct for cues, feelings and pitch
  on whole-word selections (`script.rs` maps the Direct view, with cue tokens inline, back to
  word offsets). Generate asks the engine for a clean take; Place routes it to the chosen speaker’s lane
  with its performance, or replaces the clip it was opened from.
- **How it's said (schema 32).** Core `direction.rs` owns what a project adds to a line when it is
  spoken: `Project.pronunciations` and `Project.delivery` (prose instruction, feeling, pitch).
  `Project::direction(line, speaker)` picks the rules found in the line and its delivery: the line's
  own (`Performance.delivery`), else its speaker's, else the project's. `Direction::sent` makes the performance the
  engine gets, and every path uses it: single takes, retakes, the script queue and agents' jobs. With
  nothing set it is the written performance, byte for byte. Rules match whole words, longest first,
  in one pass over the written text, so they can't chain or loop; a match with a cue inside is left
  alone. A passage's feeling replaces the delivery's and its pitch adds to it.
  Each clip keeps its written performance and the `direction` it was spoken with. `Project::outdated`
  compares that with today's, which marks takes without touching them, and `Direction::align` times
  the written words from what was said for them. `compile` reports an instruction the engine can't
  follow as `written direction`; `engine.rs` also reports it when an older `cueframe` tool ignores it. `direction.rs` in
  the app is the panel. It asks the engine once per voice what it leaves out.
- **Dialogue.** `dialogue.rs` queues saved turns against their assigned voice profiles.
  The engine is serial, so `Queue::pump`, run after every message, sends one line at a time; a queued line follows edits until it is sent. Completed WAVs wait in script order behind pending or failed
  lines until retry or cancellation. Each request snapshots the turn, voice and previous
  clip. A changed snapshot or superseded request cannot commit. The session stores each
  accepted take as one undo step. Failed placements remove the new WAV. Schema 22 adds an
  optional turn ID to narration clips, absent on older projects. Only the original clip
  retains the link through splits and copies.
  The inspector sends `set_turn_gap` with a signed microsecond gap. Core shifts that
  turn and subsequent script clips together, allowing overlaps across speakers.
  A changed take length pauses the queue for Keep timing or Ripple. Ripple shifts
  only later script clips. Lane collisions leave the prior take and buffered audio
  available. The session records each timing decision as one undoable edit.

- **Sentence retakes.** Core derives the selected sentence from heard words and
  cuts at silence midpoints. The editor reuses Write and Direct for this excerpt.
  Emphasis adds two semitones. Preview mixes the proposed edit with one second of
  surrounding audio on each side without committing it. Keep timing leaves later
  clips in place and refuses collisions. Ripple moves the rest of the same lane.
  Split neighbors keep their source windows and original timed cues. The session
  commits the replacement once, after checking that the source clip is unchanged.

- **MCP retakes.** Word IDs include the draft or project ID, revision, clip ID
  and word index. An edit invalidates previous IDs. `retake_sentence` requires
  Suggest or Edit and an existing draft. It resolves the clip's saved voice and
  renders off the UI thread. Studio checks cancellation, access and revision
  before committing. Only Studio creates the internal media command. Stable split
  IDs keep replayed proposals consistent and a failed placement removes its WAV.

- **Highlight drafts.** Core reserves scenes containing required turns, fills
  remaining time in priority order and keeps story order. Cuts through narration
  or recordings are refused. MCP applies the intervening ripple deletes from
  right to left in one revision-checked draft edit. Live work stays untouched.

- **Timeline takes.** **● Record** in the transport (`take.rs`) records from the same microphone
  code, up to 30 minutes, into the selected clip's voice lane or the first My Voice lane, starting
  at the playhead. The take is reviewed before anything changes: play it with or without cleanup
  (high-pass at 80 Hz, quiet ends trimmed with 150 ms of room, peak raised toward −1 dBFS by at
  most +12 dB), then Place or Discard. Silence (usually a refused microphone permission) cannot be
  placed; a capture that stops early keeps what was heard and says so. Only Place stores a WAV and
  edits the project; a collision there changes nothing, removes the stored file and keeps the take.
- **Conversation auditions.** A saved profile reads an editable opening line. The
  private candidate supplies the selected reply. Studio decodes both before starting
  playback and queues them on one player. Changing partners drops the old prompt.
  Neither auditioning nor discarding writes to the cast or timeline.

- **Voices.** The engine's profiles: ready-made Qwen CustomVoice speakers, or a new voice
  (`new_voice.rs`), one screen per step: **Record** from the default microphone (`record.rs`:
  mono, up to 30 s) or choose a file. **Select** keeps the original mono frames at their source
  rate in memory. Drag either edge to trim, loop the range, reset or record again. Only a 5–30 s
  selection without silence-only or clipped audio can advance. The flow writes those frames to
  one temporary WAV shared by replay, transcription and cloning and removes it on replacement
  or exit. **Check the
  words** allows manual entry and retries. Editing invalidates the pending request ID. AI
  corrections and retries over existing words require explicit review. A changed range keeps
  old text for reference only, while an unchanged range preserves the transcript. Name the voice and generate one editable preview. Editing
  a line stops local polling and invalidates its request ID. Studio uses the engine’s existing hidden clone owner
  field with a reserved non-UUID owner, `cueframe:audition`. Auditions poll `/system/readiness` for the requested speech model, show available progress and queue lines until it is ready. A failed download can be retried without losing the sample. Save voice retains the same local profile
  once a line is playable. Back removes the trial and retains the WAV and words. Discard exits
  after cleanup. The engine removes interrupted trials on startup. Cleanup checks ownership
  under a SQLite write lock so it cannot delete an already published profile.

**Session.** `session.rs` owns the open project: its directory, undo and redo history, the
pending slider gesture, the last save result and a revision number. Every change, undo and redo
goes through it, saves once, bumps the revision and sends a `Change` (revision and any save
error) to each subscriber. An edit or batch that names an older revision than the current one is
refused as stale and changes nothing; the live editor passes no revision. Pages never mutate the
project directly.

**What a draft changes.** `cueframe_core::changes::summarize(before, after)` compares two
versions by stable IDs. A clip that keeps its ID was moved, trimmed or changed in place; a new ID
was added and a missing one removed, so moving a scene never reads as deleting and recreating its
media. Clips that travelled with their scene fold into the scene's move, and clips a ripple
shifted by the same amount become one change. Each change carries what (clip, scene, track,
project), its kind, IDs, timeline range, duration delta and a description; changes are grouped by
the scene they land in, and identical versions report nothing. Drafts keep the project they were
forked from, so the top bar's draft chip reads like "3 changes in 2 scenes · 1.0 s shorter" with
the list on hover, and MCP `get_draft` returns the same summary as `changes`.

**Reviewing a draft.** Review on a draft chip turns the editor into a read-only view of the draft
or of the work it was forked from: timeline, picture, captions, story and playback all read
`shown()`, while live work is untouched and edits, undo and redo pause. Before/After switches at
the same content: `changes::matching_time` follows the clip under the playhead by its ID (or a
part split from it, or where its trimmed remainder begins) into the other version, so it holds
across ripple cuts and scene moves. Each change in the inspector has ▶ to play a second either
side of it, in the earlier version for removals. Done, Accept or Discard leave review and restore
the selection, scene and playhead from before; so does the agent dropping the draft.

**Asking an agent.** Typing a request in the command palette (⌘K) offers a last row, "Ask agent:
…". Studio cannot reach an agent on its own, so `mcp::ask` keeps the request (one at a time) with
the selection as context: playhead, the selected or current scene, the selected clip and the
marked range. It is refused, with nothing queued or changed, when no agent is connected to the
project or agent access is Review. The agent reads it with `get_requests`, works in a draft and
calls `answer_request` with the draft (refused while the draft changes nothing) or a short
question. A draft answer opens straight into Review, so the person previews the change without a
chat panel and accepts or discards it; a question shows as a notice. Invalid commands fail in
`apply_edits` and leave the draft and live work as they were. The project panel shows the waiting
request with Cancel.

**Deciding proposals.** Each `apply_edits` batch on a draft becomes a proposal (`session::Proposal`):
its commands pinned to the IDs they created (`Command::pinned`) so they replay identically, what
it changed, and the earlier proposals it builds on (they share a clip, scene or created ID; the
lane a clip sits on does not count). `Session::decide` accepts one, together with the open
proposals it builds on, as one live undo step; rejects it (and so drops whatever builds on it from
the draft); or marks it for revision with a note the agent reads in `get_draft`. Accepting moves
the draft's base to the new live work and rebuilds the draft from its open proposals, so the
draft stays current. When the person changed live work meanwhile, accepting is refused until
`reconcile` replays the open proposals on current work; any that no longer apply are marked for
revision with the reason. Accept all saves a "Before agent draft" checkpoint, then promotes. MCP:
`decide_proposal`, `reconcile_draft`, `apply_edits` returns the new `proposal`, `get_draft` lists
proposals with status, note, dependencies and changes.

**Alternate cuts.** A project folder holds its main cut in `project.json` and alternates in
`cuts/<id>.json`, all sharing `media/`. Each cut is a full project with its own ID and title, so it
has its own undo history (switching reopens the session), checkpoints, MCP handles and export
names. `store::save` writes a project to its cut's file; `.last` remembers the folder and cut.
The Projects page lists the cuts: Save as new cut forks the open one under a new name and opens
it, Open switches, Remove deletes an alternate (never the main or open cut) along with media
files that no other cut or checkpoint uses.

**Output shapes.** Each cut has an `aspect` (schema 21): landscape 1920 × 1080, portrait
1080 × 1920 or square 1080 × 1080. Preview, export, range previews and agents' frames all compose at
that canvas (or a scaled copy of it). The `reframe` command, in `core::reframe`, moves a cut to
another shape: a full-frame picture (no crop, covering the old canvas) is scaled to cover the new
one with 2% overscan, since frames round pictures to even pixels, and slid within reach to centre
the union of its camera focus targets, or what it showed before when it has none; picture in
picture keeps its placement. Every camera move's focus is carried through the source picture into
the new canvas; one that no longer fits whole is kept to its visible part and its clip gets
`check_framing`, which the edit check reports as `framing` and the Shape panel lists, until a
`clip_picture`, `set_camera` or `camera_focus` on that clip settles it. The command carries picture
sizes by asset; Studio and the MCP handler fill in those of videos it has read, and stills are taken
to be the shape of the old canvas. Shape in the project panel forks the open cut as "<title> ·
Portrait" and reframes the copy, so the original composition stays as it was and one undo returns
the copy to it. Burned-in captions keep 10% side margins everywhere; tall frames keep 10% from the
top and 18% from the bottom, clear of the controls phones lay over video.

**Dubbed cuts.** `core::dub`. A cut can be made the version of its script in another language
(schema 23: the project's `dub` language tag and each turn's `original` performance). Make dub,
under Language in the project panel, forks the open cut as "<title> · ES" and applies the `dub`
command to the copy: each line keeps its original words, and every take, with its word timings
and captions, stays where it is. A line counts as translated once its words differ from the
original; until then the edit check reports it as `untranslated`, the Narration page labels it
and `render_turn` refuses it, so the original audio is never replaced by the same words in
another voice. Translating a line and generating it replaces only that line's take (keep or
ripple), and timing edits in the dub never touch the original cut. Voices are mapped per speaker in
the dub's own cast; `dub_gaps` lists speakers with no voice, a voice missing from the library or one
in another language (by primary language subtag), and untranslated lines. Agents read the same
through `get_cast` (`dub`, and `original_text` and `translated` on each turn) and translate with
`edit_turn`; they cannot apply `dub` themselves, since a dub is always a new cut the person makes.

**Agent access.** Agent access, in the project inspector, sets what agents may do for every connection at
once: Review reads only, Suggest (the default at launch) also forks and edits drafts, and Edit
also applies live batches, undoes and redoes, restores checkpoints, promotes drafts and exports.
The session enforces it: each agent-reachable mutation takes an `Actor` and calls `allow`
before touching anything, and agent jobs and exports call `allow` again before they publish, so
lowering access stops work already under way. The person at the keyboard is never limited.
`connect` and `get_revision` report the current level.

**Drafts.** `fork_draft` copies the live project at the current revision into an in-memory
draft with its own revision. Batches applied to a draft never touch the live project, its
history, revision, file or playback, and are not autosaved. Discard drops it. Promote replaces
the live project with the draft as one undoable change, but only while the live revision still
equals the one the draft was forked from; otherwise it is refused as stale and the draft is kept.

**Storage.** `~/Movies/Cueframe Studio/<title>-<id>/project.json` plus `media/` and `exports/`.
Every change saves by writing `project.json.tmp` and renaming it. A file from a newer build is
refused on open and never rewritten, even when it replaced ours while the project was open; a locked
file is refused too. `Session::durable` is the last revision on disk. A gesture saves once, on release.

**Recovery.** `recovery.rs` keeps one copy of each cut's last complete save in `recovery/`, written
after the save itself. At open, a `.json.tmp` that reads and differs is an interrupted save and moves
there too. Projects lists both with title, time and length before restoring. A damaged file is moved
to `recovery/<cut>-<time>.damaged` and the last save put back under the same ID, so checkpoints and
other cuts still fit; an interrupted save opens as a new cut. This is about files: undo is the
session's history, and checkpoints are the person's named versions. `saving.rs` holds a close or
switch while the last save has failed, after trying once more. Save a copy makes a separate project
of the cut and its media.

**Build identity.** `cargo x install` (`xtask/src/install.rs`) compiles the build number (commit count), revision and time into Studio and writes the same facts to the bundle's Info.plist, with the project format it reads. `about.rs` compares the two when the window gets focus. A missing, incomplete or older-format copy is explained and never opened. Relaunch first runs the installed copy with `--about`, then goes through the same hold as quitting (`saving.rs`: unsaved changes, an unplaced take, a running export), and a small shell waits for this process to end before opening the app, so two copies never share a project or the voice engine. Nothing is downloaded or replaced by the app itself.

**Starting.** `start.rs` has the Projects page and an empty project's first steps, shown while no clip is on any track. `store::open` goes back to the cut named in the project's `.active-cut`, written by `remember`, and to the main cut without it. The list reads only each project's JSON and `cache/cover.png`, a 320-pixel copy of the first preview picture seen after opening, and never its media. Creating a project while the open one is untouched names that one instead of adding an empty folder.

**Checkpoints.** The Projects page saves a named checkpoint of the open project to
`checkpoints/<id>.json` (name, time and the project JSON; media stays in `media/` and is never
copied). Restore reads it back through `Project::from_json`, so a newer format is refused, and
refuses a checkpoint of another project or one whose media files are gone. A restore replaces the
project through the session as one new revision that Undo reverses.

**Speaker lanes.** Headers and waveforms use the same cast colors. Click a lane name for
its inspector. Mute is saved per track. Solo is temporary, respects mute and applies to both
playback and WAV export. Turning it off leaves the prior mute settings intact.

**Sound.** `mixer.rs` mixes all unmuted audio tracks at 48 kHz stereo, block by block: clip gain
and fades, each Narration and My Voice track through `voice_chain(tone)`, track gain, then a hard
clip at full scale. Playback streams that mix to the default output; Export renders the same mix
to a 32-bit float WAV. Changing anything while playing restarts the mix from the playhead.

**Window capture (macOS).** `crates/app/capture/macos.swift` is a small ScreenCaptureKit program,
`cueframe-capture`, that `crates/app/build.rs` compiles with `swiftc` (Xcode command line tools;
without them Studio builds and says capture is missing). Like ffmpeg it runs as a separate process:
`windows` prints recordable windows as JSON (Studio's own left out), `record ID OUT.mov` records one
window with `SCRecordingOutput` (H.264, 30 fps, cursor shown, `scalesToFit` so a resized window
stays whole) until it reads `stop` or stdin closes, and prints `started`, then `finished` (seconds,
and a reason when the window closed or the stream stopped) or `failed` (permission off, window
gone). `capture.rs` treats only a `finished` with a file of at least 0.5 s as a recording, removes
anything else, and Studio imports the file through `store::import` and deletes the temporary copy.
A packaged app puts `cueframe-capture` beside the Studio executable, where it is looked for first.

**Windows capture.** The optional `cueframe-capture.exe` checks the selected
window handle against its process ID after countdown. A free-threaded Windows
Graphics Capture pool is recreated on size changes. D3D11 rows are fitted into
the original aspect ratio at up to 1920×1080. Media Foundation writes H.264 at
frame-relative timestamps. Stop or window closure finalizes the file for import.
Verify by moving a clock window between displays at 100% and 150%, stopping,
scrubbing through the change and reopening the project. Repeat with countdown
cancellation and window closure. Check for leftover helper processes and files.
The portable scaling check is `clang++ -std=c++17 crates/app/capture/fit_test.cpp -o /tmp/cue-fit-test && /tmp/cue-fit-test`.

**Linux capture.** Studio starts a separate copy with `--portal-record`.
It subscribes before requesting a window, accepts one explicitly identified
window stream and gives only the portal's PipeWire file descriptor and node
to gst-launch. Stop sends SIGINT with EOS enabled to finalize WebM. Studio
reads the duration from ffprobe and uses the same import and cleanup as macOS.
Closing the picker or revoking the session discards the unfinished recording.
To verify on Linux, record a visible stopwatch for ten seconds, stop and compare
the elapsed time in the first and last frames against the timeline. Repeat with
Cancel and with access revoked and check that neither adds an asset.

**Capture events.** While recording, the helper samples the pointer at 60 Hz and the primary
button's state, and writes `OUT.mov.events.json`: the frame size, `unavailable: ["keys"]`, pointer
positions (only when over the window and when moved) and presses over the window, in recording
time and as fractions of the recorded frame. A resized window is mapped the way ScreenCaptureKit
draws it (scaled to fit the first size from the top left). Keys, typed text and anything outside
the window are never recorded. Studio checks the file and keeps it beside the media file
(`media/<file>.events.json`; removing the media with its cut removes it), so the project format
does not change. Core `capture::CaptureEvents::on_timeline` maps events through the clip's in-point,
speed and picture placement onto timeline time and canvas fractions (null where a crop or the
canvas edge hides them). MCP `get_capture_events {start_us, end_us, limit?}` answers up to 2000
events with `more`, each clip's `unavailable` signals, and `without_events` for picture clips that
have none, so an agent never invents targets.

**Suggested camera moves.** `Project::suggest_camera(track, clip, events)` (core `direct.rs`) turns
a capture's clicks into `camera_focus` commands: clicks within 1.5 s and 0.2 of the canvas are one
target (the camera holds still through a burst instead of chasing each click), centred on their
mean; a move starts 0.8 s before the first click so its 0.6 s ease has arrived, holds 1.2 s past
the last, and keeps holding to the end of the narration phrase spoken over it (a sentence end or
a 0.4 s pause, at most 6 s after the last click). A move hands over before the next target, skips
time an existing move covers, and the set is checked to apply together. No clicks, no
suggestions: the inspector says to draw a zoom by hand. The camera panel's Suggest from clicks
opens them as a draft in Review; MCP `suggest_camera {track, clip}` returns them unapplied.
Windows and Linux capture are #60 and #61.

**Fitting footage to narration.** `Project::plan_fit(scene)` (core `fit.rs`) says what fitting a
scene would do: the scene should end `TAIL_US` (0.5 s) after its last narration word; its picture
clips, and sound linked to them, are retimed about the scene start by one factor, so shot order
and sync are kept. Footage plays at most 1.5× faster (the rest of its end is then trimmed by a
ripple delete) and at most 0.75× slower (more time opens after the scene; later work moves on).
Narration never moves. It refuses, changing nothing, when there is no narration, when narration
crosses the scene's edge (no speech would be cut), when a shot or its linked sound crosses an
edge, or when the footage is short even at 0.75×. `Command::FitScene` does it as one change. The
scene panel shows the plan or the reason; Preview fit opens it as a draft in Review. MCP: the
`fit_scene` command, and `get_scene` answers the plan under `fit`.

**Brand styles.** A project's look besides its edit is `caption_style` plus `brand` (schema 20):
caption font family, canvas colour (what shows where no picture covers the frame) and the easing
new camera moves get. The inspector's Brand style section sets them (each change is
`Command::ApplyBrand`, one undo) and saves them by name to `<projects folder>/styles/<name>.json`,
shared by every project. Preview on a saved style forks a person's draft with that style applied
and opens it in Review, so the person compares before and after; accepting is one undo step.
`burn::caption` uses the named font when the font database has it (any case) and otherwise the
font it always used, and warns in the inspector; the saved style and project keep the name, so the
font returns once installed.

**Cut suggestions.** `Project::suggest_cuts` (core, `suggest.rs`) takes measured evidence: the
mix's silent stretches and the picture's unchanging ones (with whether each is a deliberate
still). A silence of at least 1 s becomes a cut after removing spoken words (word timings on
unmuted tracks), deliberate stills and any moment the picture changes (a silent click or scroll),
then 0.25 s padding each side; pieces under 0.5 s are dropped. Silence over an unchanging picture
is a loading screen, otherwise a pause. `cuts::suggest` gathers the evidence with the same mixer
and visual analysis as `analyze_audio`/`analyze_video`. The inspector's Suggested cuts lists them
with a Cut/Keep choice and the time removed, and applies the chosen ones as one batch (one undo).
MCP `suggest_cuts` (a job, Review) returns them with `commands` to put in a draft.

**Transitions.** A scene may carry a `transition` (schema 18): `dissolve` or `fade_black`,
0.1–2 s, and whether sound fades too. It enters that scene, centred on its start, and takes at
most half of the scene and half of the scene before it (`Project::transitions`), so short scenes
shorten it and nothing on the timeline moves. `compose::shot_at` returns the stronger side as the
shot with a `Blend` (the other side and both weights in thousandths); `compose::render` draws
both and weighs them, so preview, export and MCP frames agree. The outgoing clip plays on past its
end (holding its last frame), the incoming one holds its first frame before it starts. With
sound on, sound clips that end or start on the boundary fade over that half (`mixer::Mix::new`);
sound running through the boundary is untouched.

**Ducking.** A music track with `duck_db` (schema 16, −3 to −30 dB; inspector "Duck under
dialogue", MCP `ducking`) dips while dialogue is audible. Core decides what counts as dialogue
(`Track::keys_ducking`: unmuted Narration and Recording tracks in the mix). `Mix::new` builds the
curve offline over the whole project, whatever the start: the mean square of each dialogue
track's clips (gain and fades, before tone) per 10 ms hop, audible above −45 dBFS on any one
track, so overlapping speakers count once; `cueframe_audio::duck::gains` holds 0.3 s, then
smooths with a 50 ms attack and 250 ms release. The block loop only interpolates that curve, so
playback allocates nothing and hears the same music the export writes.

**Video.** `video.rs` runs `ffprobe` to read a file's size, length, whether it has sound and
the presentation time of every frame of its first video stream, and `ffmpeg` to decode the one
frame shown at a source time (the last frame presented at or before it) as RGBA, scaled to fit.
FFmpeg is found in `CUEFRAME_FFMPEG_DIR`, beside the Studio executable, then on the PATH. Import
probes before copying, so a corrupt or picture-less file leaves nothing behind; mp4 or mov with
only sound imports as audio. The preview decodes the frame under the playhead off the UI thread,
one decode at a time, and skips requests that the playhead has already moved past; a gap or a
non-video clip drops the previous picture. During playback the playhead comes from one clock,
`mixer::Clock`, counting the frames the audio output has pulled from the start point with integer
arithmetic, so the picture follows the sound and resumes never accumulate drift. ← and → step to
the exact previous or next presentation time of the video under the playhead (`video::step`),
stopping at cuts; where no video shows they step a 30 fps grid computed from frame numbers.

**Composition.** `compose.rs` is the one answer to "what is the picture at time t": Video tracks
are read in order and the first clip covering t wins, a clip covering its start but not its end so
a cut belongs to the clip after it; a gap is black. `render` draws that shot into an output size,
fitting the picture inside without cropping (centered, even sizes) on black. The preview composes
at half the 1920 × 1080 canvas and an offline render composes at full size with the same code;
`frame_time` gives exact output frame times for fractional rates such as 30000/1001.

**Placement and speed.** A clip may carry a `speed` (0.25–4×) and a picture clip a `picture`
(schema 15): its centre's offset from the canvas centre in fractions of the canvas, a size
relative to fitting the canvas (0.1–4) and a crop as fractions of each edge (at most 0.9 per
axis). `Clip::source_at` and `timeline_at` are the one mapping between timeline and source time,
used by composition, the mixer (which reads the source faster or slower, interpolating, so pitch
follows speed), word timings, frame stepping, thumbnails, waveforms, splits, trims and ripples.
`clip_speed` keeps the source a clip plays, so its length changes; every linked clip takes the same
speed and keeps its distance from the addressed clip scaled the same way, so footage and its sound
stay together. It is refused whole when any clip would collide or run past a source of known
length; trims past a source's end are refused too. `compose::place` positions, scales and crops the
fitted picture before the camera move, so preview and export match at any size. In the editor the
selected picture clip gets handles over the preview (drag to move, drag the corner to scale, one
undo step per drag), and the clip inspector has Speed (0.5×–2× in one click, or a slider) and
Picture (size, position and crop sliders, Reset).

**Destination checks.** An MP4 filename with a different format selected opens a choice to use the selected format instead. Accepting checks both the new destination and any caption file for collisions before the worker starts. Canceling leaves both files alone.

**Video export.** On macOS the desktop tests the MP4 profile in a background worker by encoding and probing a disposable 200 ms movie. A successful probe enables H.264 VideoToolbox and AAC AudioToolbox with fast start. The selected format determines the encoder and muxer. Desktop exports also support WebM with VP9 video and Opus audio: royalty-free codecs with
BSD-licensed encoders, chosen so a commercial build can ship the encoder. Each output frame (30 fps
by default, exact for fractional rates) is composed by `compose::render` at the canvas size, reusing
the last picture while the shot is unchanged, and piped as RGBA to one `ffmpeg` process; the sound is
`mixer::mix_wav`, the same mix as live playback and WAV export. FFmpeg writes `<destination>.part`,
renamed over the destination only on success; a cancel, a composition error or an encoder failure
kills FFmpeg, removes the temporary files and leaves any earlier export as it was. A render can
cover one range (`Settings::range`): the first frame composes exactly at the range start and the
sound is mixed from the same instant. `preview_range` widens a range by context clamped to the
project's edges and renders a small draft into the project's disposable `cache/previews`, never
beside final exports; pass a draft's project to preview a proposal. Export picks the
format from the chosen extension (`.webm` video, `.wav` sound only). Each video frame is decoded
by its own FFmpeg call, so long exports of fast-changing footage are slow for now.

**Waveform cache.** `peaks.rs` keeps each audio asset's 10 ms peaks in the project's disposable
`cache/peaks/<asset>.peaks`: a versioned header naming the source's size and modification time,
then the peaks. Opening a project reads these first and draws waveforms at once while the sound
decodes; decoding writes or refreshes the entry atomically. A changed source, another format
version or a damaged file is ignored and rebuilt, and the media file itself is only ever read.

**Thumbnails.** `thumbs.rs` places one thumbnail slot every 80 timeline pixels on a video clip,
the first at the clip's source in-point (so trimming the start changes it, live while dragging).
Only slots inside the scrolled view are requested, so zooming or scrolling asks for new frames.
Pictures are 160 px wide, decoded one at a time off the UI thread, and cached by asset and frame
presentation time: a replaced source is a different asset and never shows a stale picture, and
pictures of assets the project no longer has are dropped. The cache holds at most 400 (about
23 MB), evicting the least recently shown; a frame that fails to decode is not retried.

**Footage sound.** A video with sound imports as two library assets: its first sound stream,
extracted by `ffmpeg` to a 48 kHz float WAV, and the video, whose `sound` names that audio asset
(schema 8). `Project::place_footage` puts the picture on the first Video track and, when there is
sound, the sound on a "Footage sound" music lane at the same time and source offset, linked to
the picture, so linked move, trim, split and delete keep them in sync. Silent footage gets only
the picture; no audio is invented. Either both clips land or neither does.

**Agents (MCP).** `mcp.rs` listens on `127.0.0.1` at a random port and writes the port, a fresh
random token and its PID to `mcp.json` in the user's config folder with owner-only permissions;
the file is removed on quit. A second Studio leaves a file alone while the Studio it names still
answers on its port (it says agents are connected elsewhere), replaces one whose Studio is gone, and
never removes another's file on quit. `cueframe mcp` (crates/cli/src/mcp.rs) is the stdio server an MCP
client starts: it reads that file, sends the token as its first line and, once accepted, pipes
newline-delimited JSON-RPC both ways. Studio answers `initialize`, `ping`, `tools/list` and
`tools/call` on the UI thread against the session, so agents and the editor share one project
and one revision. `connect` (optionally with the expected `project_id`) returns a handle bound
to that connection and the project opened in this session; a handle from another connection,
after a disconnect, or from before another project was opened is refused with a message to call
`connect` again. Responses carry IDs, titles and revisions, never tokens or file paths.

Read-only tools (`mcp/inspect.rs`): `get_project` (tracks with kind, mute, gain and speaker;
scenes; cast; length), `list_media` (ID, name, kind, length; no file names), `get_selection`
(playhead, selected clip, and the scene under the clip or else the playhead), `get_timeline`
(clips overlapping a range of at most 30 minutes, optionally on some tracks, at most 500 with
`truncated` set beyond that) and `get_scene` (a scene and the clips overlapping it). Each answer
carries its `revision`; passing `revision` pins the read and fails once the project moves on.
Unknown IDs name the tool that lists valid ones.

`get_camera` (Review) lists every picture clip's camera moves, live or in a draft, with
timeline times for zooming in, holding, returning and being back at full frame, the focus in canvas
fractions, zoom, dimming and motion. Agents add a move with the `camera_focus` command (timeline
start and end, so it can begin and end on a word from `get_captions`), which builds the same smooth
move the editor draws and is checked by core like `set_camera`; `get_frames` on the draft shows it.

**Dialogue for agents.** `get_cast` (Review, live or a `draft`) lists speakers with their voice's
name, script turns in order with plain text, markup, pause and current take (lane, clip, start,
end), and the library voices by ID, name and language only; reference samples and file paths
never leave the engine. Agents write the script with the `set_speaker`, `add_turn`, `edit_turn`,
`set_turn_gap` and `reorder_turn` commands; `set_speaker` with a voice the library does not have
is refused. `generate_turns` (Suggest for a draft, Edit for live work) starts a job that speaks the
chosen turns in script order through the voice engine; when it finishes, the UI thread stores each
take and places it with one `render_turn` command per line, into the draft or as an undoable live
edit. A first take starts after the latest earlier line; a retry replaces only its line's take,
and `timing: "ripple"` moves later lines by the change in length (`keep`, the default, leaves them).
Lines the engine fails report in `failed` without stopping the rest; a draft discarded or a project
closed while the job ran places nothing.

Editing tools (`mcp/edit.rs`) run as the agent through the session: `apply_edits` takes
`expected_revision` and an ordered list of the same JSON commands `Project::apply` reads, on live
work (Edit) or on a `draft` (Suggest), and answers with each step's created IDs. A stale revision
answers `{"conflict": true, "current_revision": …}` and a failing step `{"failed_step": i}`;
neither changes anything. `undo`, `redo`, `promote_draft`, `save_checkpoint` and
`restore_checkpoint` need Edit; `create_draft`, `discard_draft` need Suggest; `get_draft` and
`list_checkpoints` only read. The top bar shows each pending agent draft with Accept and
Discard; a draft forked before later live changes is marked outdated and cannot be accepted.

**Word timings.** `cueframe-core::align` maps the words of a passage's text (byte ranges; letters,
digits and combining marks, with inner apostrophes and hyphens) to times in its audio file, never
the timeline. `align` finds the cheapest edit between the text's words and the recogniser's timed
words, so repeated words keep their order; exact matches are `heard`, words heard differently keep
that time as `uncertain`, unheard words between two timed ones share the gap as `uncertain`, and
words with no timed neighbour on a side are `unavailable`. Times are forced forward. Alignments
live in `Project.alignments` by asset (schema 9) with a fingerprint of the audio bytes;
`Project::alignment(asset, fingerprint)` returns nothing once the audio no longer matches, and the
clip inspector says so. **Time words** in the clip inspector hears the audio (`speech.rs`), aligns
generated narration to its own script and recordings to what was heard (`words.rs`), and stores the
result as one undoable change; Stop ends it with an error and leaves earlier timings as they were.
Pauses are gaps of at least 250 ms between timed words.

**Hearing words on this computer.** `cueframe-stt` runs OpenAI's Whisper on candle in pure Rust
(no Python, no system libraries). The voice clip inspector’s Word timing → Install local recognition downloads
`openai/whisper-base` (290 MB) into Studio's data folder, each file as `.part` renamed only once
whole; until all four files are there, word timing and sample transcripts go to the voice engine
as before. Audio is decoded, mixed to mono and resampled to 16 kHz (Hann-windowed sinc), then read
in 30-second windows: greedy decoding, falling back to sampling at rising temperatures while the
text repeats itself (zlib compression ratio over 2.4) or the model is unsure (mean log-probability
under −1). Words are timed by dynamic time warping over the alignment heads' cross-attention,
standardised and median-filtered, as OpenAI's `word_timestamps` does, and a word that ends a clause
is cut to twice the median word length instead of running through the pause. A window's first word
would otherwise start at the window's start, silence included, so it starts 50 ms before the sound
does (the first 10 ms frame within 30 dB of the window's loudest) when that is later and still
inside the word. Languages written without spaces (Chinese, Japanese, Thai, Lao, Burmese,
Cantonese) give one word per character group, and their text runs together. A window that does not
reach the end gives back its last word, which the next window starts at. Windows the model is
sure hold no speech (no-speech probability over 0.8, or over 0.6 while unsure), and windows that
still repeat or stay unsure at every temperature, give no words: silence, tones and hiss otherwise
come back as "you", "bye" or digits. A dub's language is passed as the language token; otherwise
the language is detected from the first window. The model stays loaded between recordings.
candle and `cueframe-stt` are optimised in debug builds too, or `cargo x app` would take a minute
over a ten-second take.
`cargo x stt-check` checks it against `fixtures/speech` (see docs/Native-inference.md).

**What a clip says.** Clips never copy or rewrite words. `Project::spoken(clip)` (`spoken.rs`)
derives them from the take's source-relative alignment: a word belongs to the clip whose source
window holds its middle, and a performance cue to the clip that plays the moment the text before
it ends. Times map to the timeline through the clip's start and source offset and are clamped to
the clip, so a mid-word cut shows the word once, on the side with its middle. Trims, splits,
ripples, moves and undo need no extra bookkeeping, and older projects whose split halves still
carry the whole script say their own words as soon as the take is timed. Untimed takes return
nothing derived; the inspector then shows the whole script and says so.

**Story panel.** `story.rs` builds the panel left of the preview from the project alone: scenes
in order with their durations, and under each the speech lines (narration and recording clips)
whose start falls in it, with the speaker's name; lines outside every scene get their own group.
Timed clips list their own words (from `Project::spoken`); untimed ones show their script or media
name marked "Untimed" and still jump to the clip. Clicking a word or line selects that clip and
seeks; the word under the playhead is lit while playing; the selected clip's line is raised.
**Story** in the transport hides or shows the panel without touching the selection.

**Clip labels and colours.** A clip may carry a `label` (1–60 characters) and a `color` from
eight dark fills that keep white text readable (schema 12; older projects open with neither). The
clip inspector sets both through the shared `clip_label` command; the timeline shows the label in
place of the media name and the colour in place of the track's. Split halves and duplicated
scenes copy them with the clip.

**Command palette.** ⌘K (Ctrl+K elsewhere) opens a search over `palette::ACTIONS`, one table
of every editor action with its name, search words and shortcut. Key presses go through the same
table (`palette::bound`), so a shortcut shown in the palette is the shortcut that runs it. The
editor maps each action to the message its button sends, and `Studio::blocked` gives the one reason an
action can't run, which the list, the clip menu and the key all use. Icon tooltips take their shortcut
from the table too. With no query the list is grouped. ↑/↓ choose, Enter runs, Esc closes; Esc and ⌘K
are heard even while a text field has focus, other shortcuts are not, and since one-line fields ignore
↑/↓, those first ask whether a field has focus. `Studio::escape` closes one thing at a time. New
scene spans the selected clip, or runs from the playhead to the next scene or the project's end.

**Precise editing by keyboard.** `cueframe_core::marks` gives the places worth jumping to (start,
end, scene and clip edges, read from the project as it is, so undo moves them back) and
`trim_to`, which builds the trim moving one edge of a clip to the playhead and refuses one that
would leave less than the minimum clip length. The editor adds an In/Out range kept beside the
project (I, O, X clears), drawn across the timeline; ↑/↓ jump to the previous or next marker,
range marks included; Q and W trim the selected clip's start or end to the playhead; Lift marked
range applies the shared `lift_range` command. All are palette actions.

**One inspector.** The inspector shows only what the selection is about: a recording in progress,
the new-track chooser, a track being renamed, a clip (picked words and their sentence edits first,
then the clip's volume, fades, link, script and track), a scene picked by its title in the story
panel (rename, play, duplicate, remove the marker, move earlier or later) or, with nothing
selected, the inspector collapses. Selecting a
clip clears a scene selection and the other way round; Esc or a click on an empty lane clears
everything.

**Editing by transcript.** Picking a word in the story panel offers edits for its sentence and
line in the inspector. `Project::sentence_range` finds the sentence (words up to `.`, `!`, `?`, `…` or their CJK
forms) and cuts halfway through the silences around it, or at the clip's edges; it refuses when
any word in the sentence or beside a cut has only an estimated time, asking for a timeline
selection instead. **Delete** is a `ripple_delete` on every lane, **Delete, keep gap** the new
`lift_range`, and **Move line up/down** the new `move_range`, which moves a range on every lane
and refuses to cross a scene edge. Each is one shared command, so the words, sound and picture
change and undo together, and agents can send the same commands. **Preview** plays the range with
a second either side.

**Captions.** `cueframe-core::captions` groups every audible speech clip's words (see "What a
clip says") into cues: a new cue at a new speaker or take, after a sentence, after a 700 ms pause,
or before passing two lines of 42 characters or six seconds. Punctuation and symbols between words
stay with them. A person's wording is stored in `Project.caption_corrections` (schema 10) against a
key naming the words covered (take, text range, word count), so it survives edits elsewhere; a cut
or retake that changes those words leaves the correction stale, reported rather than shown on the
wrong words. `srt` and `vtt` write SubRip and WebVTT, rounding to the nearest millisecond; WebVTT
names speakers with voice spans and escapes `&`, `<` and `>`. Export offers both formats; agents
read cues with `get_captions` (Review), correct them with the `caption_text` command and write files
into `exports/` with `export_captions` (Edit). Reference output lives in `fixtures/captions/`.

**Burned-in captions.** `Project.caption_style` (schema 11; off by default) chooses whether
captions are drawn into the picture, a preset (Clean: white with a dark edge; Boxed: white on a
translucent box; Large: boxed and bigger) and top or bottom. `burn.rs` draws a cue with the
cosmic-text shaping and Fira Sans that iced already ships, sized from the frame's shorter side and
wrapped inside safe margins (10% each side, 7% from the edge). Preview, export and agents' frames
all call it with the cue `captions::cue_at` finds for that time (cues run from start to just before
end), so placement and cue boundaries match at every size and orientation. The project inspector
switches it on and picks the look with the shared `caption_style` command.

**Caption editor.** `captions.rs` takes the inspector's place while open. It edits one cue at a
time through `caption_text` and `caption_style`, and holds only the words being typed. The preview
draws them through the same `burn.rs` call as an export, even with burn-in off, and redraws when the
look changes. A cue says when a word in it has an estimated time; a fingerprint mismatch says the
audio changed. `Project::untimed_speech` names the takes that can't have captions yet. Reusing a
stale correction clears it and sets the new one in one batch.

**Edit check.** `Project::issues(missing)` reports, without changing anything: gaps of silence
and black (≥0.5 s), black under sound when the project has picture, missing media (an asset not
in the project, or one `store::missing_media` cannot find on disk), narration running past the
end of its scene, music starting or stopping mid-project with no fade, shots under 0.4 s and
captions faster than 20 characters a second or up for under 0.8 s. Each finding has a check,
severity, scene, time range, message and the measurement with its limit. Errors are what would
make export fail; warnings never block it. The project inspector's Edit check lists findings
with buttons to seek; Export lists the ones in the part being made and waits for errors to be fixed; MCP `check_edit`
returns the same findings with `export_blocked`.

**Sound analysis.** `cueframe-audio::analysis` measures finished frames offline: integrated
loudness (BS.1770 K-weighting, 400 ms blocks every 100 ms, −70 LUFS absolute and −10 LU relative
gates), sample peak, clipped stretches (samples at or above −0.01 dBFS, joined within 10 ms) and
pauses (10 ms windows under −50 dBFS RMS lasting at least 300 ms). Silence or nothing gives a valid
report with no loudness or peak. The editor's **Sound check** in the project inspector mixes the
whole timeline off the UI thread and lists the results with times that seek; agents run
`analyze_audio` (Review) as a job over a scene, range or everything, live or in a draft, for the
mix or one sound track, and get timeline times back. Neither touches playback.

**Agent rough-cut exercise.** `crates/app/src/mcp/exercise.rs` drives one MCP client through a
whole rough cut of `fixtures/video/rough-cut.mp4` (three one-second colour sections under a tone,
made with FFmpeg's test sources): inspect the project, timeline and frames; split the linked
picture and sound and reorder scenes in a draft; preview the draft; hit a stale-revision conflict
and retry; promote (refused under Suggest, one live step under Edit); export WebM; then one undo
restores the original. Frame hashes before and after show what the editor would draw. Run it with
`cargo test -p cueframe-studio rough_cut`; it is part of `cargo x check`.

**Picture observations.** `visual.rs` samples a range (every 250 ms by default, at most 600
samples), composes each sample at 64 × 36 through `compose.rs`, reuses the picture while the shot is
unchanged, and compares grey pixels. A stretch whose mean change stays under `still_below` (0.01)
for at least `min_static_us` (1 s) is a static observation, marked `still` when it is a still
picture, which may be an intentional hold. A step over `cut_above` (0.2) that is also at least twice
the change on either side is a cut, so busy footage is not mistaken for cuts. Confidence is how far
past its threshold the evidence is. Gaps break runs and never count as cuts. It only reports:
agents run it as the `analyze_video` job (Review) with those settings, off the playback loop.

**Looking at frames.** `mcp/look.rs` gives agents `get_frames` (up to 16 times, 16:9 up to
640 px wide) and `get_contact_sheet` (up to 24 cells of at most 320 px, six columns, each sampled
at the middle of its slice of a scene, a range or the whole timeline). Both compose through
`compose.rs`, exactly as preview and export do, and send PNGs (encoded by `ffmpeg`) as MCP image
content beside JSON listing each frame's time, shot and an FNV-1a hash of its pixels, so a client
can compare live and draft frames and find a change without decoding images. Both require the
revision the client read, live or the named draft's, and refuse any other. They run on the UI
thread, bounded by those limits.

**Jobs.** `jobs.rs` keeps agent jobs for the open project (the last 50), each with an ID, a kind,
progress in thousandths written by its worker, and a final state: done with a result, failed
with an error, or canceled. `export_audio` (Edit) starts one: the mix renders off the UI thread
to a hidden `exports/.<job>.wav.part` file, checking for cancel every block. Back on the UI
thread the file is renamed into `exports/` only if the job was not canceled, the same project is
still open and agents still have Edit; otherwise it is deleted, so canceled, failed or revoked
jobs never publish partial media. `get_job`, `list_jobs` and `cancel_job` (Suggest) work from any
connection. A start with the same `key` as a running or finished job returns that job instead of
rendering again, so a client that reconnects and retries does not duplicate work. Opening
another project cancels running jobs. The person's own export also writes `<file>.part` and
renames it when complete. `export_video` (Edit) does the same for a WebM of the live timeline.
`render_preview` needs only Review: it snapshots the live timeline or a named draft as asked and
renders up to 120 s (plus at most 10 s of clamped context) at 64–960 px wide, as WebM or WAV,
optionally hearing one isolated track, into `cache/previews/` — never `exports/`, so it publishes
nothing. `fetch_render` returns a finished job's file as base64 (up to 8 MiB) from those two
folders only. No job tool takes a destination; one passed anyway is refused. Running and
publishing live in `mcp/work.rs` (`Start::run`, `Agents::publish`), used by the app and its tests.

**Voice engine.** `engine.rs` uses an engine already answering on port 17493, or starts
`backend.server` from the venv with `--parent-pid`, so the engine exits if the app dies, and kills
it on quit.

**Volume automation and de-essing (schema 24).** Clips store ordered gain points in source
microseconds. Linear gain holds outside the first and last points. Split pieces share the curve
by value so trimming, moving and speed changes follow the audio. Drawing previews locally and
commits one Automation command on release. Old projects default to empty curves and retain
their fades. Editing the curve converts those fades to points. Fades and Automation replace
one another. The mixer evaluates the curve before voice processing and duck detection.
DeEss sets a voice track’s independent 0–1 amount. Zero bypasses processing. A stereo-linked
detector compares treble and total power and attenuates the high band before tone or presets.

**Parameter automation (schema 25).** Automation commands default to volume, which keeps its
original storage. Other curves are keyed by parameter and use the same source times and 0–1
levels. Pan, warmth, clarity and air have their neutral position at 0.5. Each stroke updates
one curve in one undo step. The mixer applies stereo balance to the clip and overrides voice
settings per sample before de-essing and tone processing. Presets bypass custom tone curves
without erasing them. Playback and export use the same mixer.

**Segment shape and preset tone (schema 26).** The outgoing bend on each point defaults
to zero for earlier projects. For normalized time t and bend b, interpolation uses
t(1+b) / (t(1+b) + (1−t)(1−b)). The canvas and mixer share this function. Cropping a
segment recalculates its bend for the visible interval. Custom and preset mixes retain
separate tone curves and knobs. Switching modes swaps only the four tone curves.
Loading a schema 25 preset parks its previously bypassed custom automation.

**Controls and bypass (schema 28).** `Parameter::control` is the one list of automated controls: the
saved name, unit, shown range and neutral level. The rack, point fields and MCP (`get_project`'s
`automation_controls`) read it. Curves belong to a named control, never to a device's position, so
moving or bypassing devices retargets nothing. `Clip.bypassed` names curves that are kept but not
played; tone bypasses swap with their bank. Drawing or resetting a curve clears its bypass.
`Track::heard_at` gives the level at a time and whether a clip or the track sets it. The rack's knobs
read it at the playhead, which follows the audio clock, so watching makes no edits.

## Desktop checks

`desk.rs` (tests only) runs the real Studio view through iced's software renderer at a chosen
window size, with no window, microphone, network or project files. It finds a control by its label,
or an icon button by its tooltip, and accepts it only when the window, panel or scrolled area
does not cut it off. Clicks, drags and keys are ordinary events, and messages go through
`Studio::update`. `desktop_tests.rs` covers the smallest supported window (900 × 650,
`layout::SMALLEST`), 1280 × 800 and 1440 × 900 in every `cargo x check`. `cargo x screens` compares
pictures. A missing renderer or font fails the checks.

## Timeline commands

Studio sends typed `Command` values to `Project::apply`. JSON callers deserialize the same
type with a snake-case `command` tag, track and clip UUIDs, and microsecond positions.
Split returns the right clip ID in `created`. Move, trim and delete return an empty list.
ClipGain, Fades, TrackGain, Mute and Tone validate adjustments in core. A slider gesture
holds one pre-drag snapshot until release. ReplaceClip checks the library asset, source range,
lane type and neighbors before committing the replacement at the original position.
AddTrack returns the new track ID. RenameTrack and ReorderTrack address a stable track ID,
with a zero-based destination index for reorder. Drag a header to reorder on release.
Double-click or use the platform rename shortcut to edit a name inline. Clicking an
audio header opens the mixer without moving the playhead. Lane labels
and clips scroll vertically together. The core rejects invalid edits before history or autosave.

`Project::apply_batch` runs an ordered list of commands as one change: it edits a copy and
keeps it only if every step succeeds, otherwise it returns the failing step's zero-based index
and leaves the project as it was. Split (`right`), AddTrack and AddTurn (`id`) accept an ID chosen
by the caller, so a later step in the same batch can address what an earlier step creates. A
chosen ID already in the project is refused. Applied through the app's edit path, a batch is one
undo step.

### Camera motion

`set_camera` replaces a picture clip’s ordered moves. Send an empty list to clear them.
Schema 13 adds `Clip.camera`, empty in older files. Each move uses source microseconds
(`start_us`, `arrive_us`, `leave_us`, `end_us`) so trims, splits and scene moves sample
the same path. Focus rectangles use normalized coordinates from the canvas top left.
Director caps the requested zoom (1–3×) to keep the focus inside 86% of the width and
62% of the height when possible. Linear, smooth and glide interpolate the affine
transform. Still jumps to the target for the whole interval. The shot cache includes
the transform even when the decoded frame stays the same. Preview, inspection and
export crop the scaled picture before caption burn-in.

**Drawing focus.** Schema 17 adds `dim` (0–0.8) to a move: everything outside the focus darkens
by that much, eased with the move, in output pixels from `Framing::dimmed`, so preview, export and
agents' frames all darken the same region at any size. In the clip inspector **Zoom to…** or
**Highlight…** arms the preview: drag a box (kept in canvas fractions) and a smooth move starts at
the playhead, eases in over 0.6 s, holds and returns to full frame after 3 s or at the clip's end
(zoom 2× with light dimming, or no zoom with stronger dimming). Each move is listed with Go and
Remove, and Reset clears them all. On the timeline each move is a ramp along the bottom of its
clip; dragging its left or right grip changes when it starts zooming in or is back to full frame
(`Move::spanning` keeps the ease times where they fit). Every change is one `set_camera` command,
so overlaps are refused and Undo restores the framing.

**Hidden areas.** A picture clip may carry `masks` (schema 19, up to 16): each an opaque box over
a source time range, with keys placing it in fractions of the source picture and moving it in a
straight line between them. Because both are source-relative, trims, splits, ripples, scene moves,
speed changes, placement, camera zooms, transitions and output size never move a box off what it
hides; through a transition each side keeps its own boxes.
`compose::Hidden` paints the boxes black on the decoded picture, rounding outward, before
placement, camera and caption burn-in, so preview, export, range previews, agents' frames and
contact sheets and picture analysis never see what is under them; timeline thumbnails, shared by
source frame, are covered by the clip's boxes as they are drawn. In the clip inspector **Hide…**
draws a box over the preview (mapped back to the picture with `compose::picture_point`) that hides
it for the whole clip, and **Move here…** adds a position at the playhead for one area. Agents use
the `redact` and `set_masks` commands and read them in `get_camera`.

**Fades.** A fade is the first or last segment of a clip’s volume curve, from silence to the next
point (`core/fade.rs`). Setting one changes only that edge: interior points keep their place and
shape, and a fade stops just before the next point. On an audio clip, hovering or selecting shows a
round grip in each upper corner for the length and a diamond for the bend. Option/Alt-drag anywhere
under the fade also bends it, and right-click straightens it. The grips start 15 px inside the clip,
clear of the trim edges, and a clip under 60 px wide shows none. The clip panel’s exact fields and
**Fade in to playhead** (`[`) and **Fade out from playhead** (`]`) always work. A drag commits once,
on release. Escape drops it and keeps the selection.

**Crossfades (schema 27).** The incoming sound clip stores a `join`: the clip it comes from, a length
of 0.01–4 s, `equal_power` (default) or `linear`, and a bend (`core/join.rs`). Clips still never
overlap. `Project::splices` centres each crossfade on its cut, like a transition, and each clip plays
on into the source it has beyond it, at most half of either clip. `Crossfade` refuses more than fits
and says how much does; later edits that leave less only shorten what plays. `MoveOver` is a clip
dropped partly over one neighbour: both are trimmed to the middle of the overlap and crossed over it.
Making a crossfade removes the fades at that cut, and a scene transition's sound fade skips it, so
sound fades once. Clip gain, drawn volume and pan apply to each side before they are added; voice
controls pass from one clip to the next with the sound. After every edit `settle_joins` keeps a
crossfade while its clips touch, hands it to the later half of a split or a copy, and otherwise drops
it. On the timeline the grips set the length, the diamond bends and right-click removes; `C` adds or
removes one at the selected clip's nearer joined edge.

**Automation tools.** In the points tool, a press changes the curve only on a point, a bend diamond
or within 8 px of the line. `insert_on_curve` adds a point without changing what is heard. Anywhere
else on the waveform seeks. Dragging follows the pointer relative to the point, at a tenth of its
travel with Shift. The pencil replaces what it passes over, in either direction. A press that
changes nothing picks the point for `points.rs`, which reads and writes the units shown. Each clip
remembers its last control. The clip menu (`clip_menu.rs`) lists registered palette actions, so
eligibility and shortcuts cannot differ. The editor keeps its tree shape as panels come and go:
removing a sibling above the timeline would break double-clicks.

**Several clips.** `MoveClips`, `DuplicateClips` and `DeleteClips` name clips once, add what is linked
to them, work out every destination on a draft and place them all or none. Copies get new IDs and
links, keep trims, labels, effects and automation, and drop the script line, which has one take.
In the editor `selected` is the only clip whose controls show; with two or more chosen it is empty
and `group` holds them, so single-clip actions are unavailable without each one checking.
Shift-click toggles, a rectangle (kept as times, so scrolling cannot move it) chooses, and
Option-drag copies. On an active automation curve Option still bends.

**Looping.** `looping.rs` decides what repeats: valid marks first, otherwise the clip that was
selected, by id, so selecting something else does not move it. `Mix::repeat` wraps at the exact
frame, inside a block when needed. Over the last 5 ms the dry sound crosses into what comes just
before the start, and the processing chains run on across the jump, so nothing is prepared or
allocated on the audio thread. `Clock::within` folds whole frames played into the stretch; picture,
captions and Story read that same time. Previews of one line play once, and exports build their own mix.

**Timeline view.** `timeline/scale.rs` holds the zoom, scroll and lane width in one `Scale`, and every
time-to-pixel conversion goes through it. The lanes canvas is only as wide as the window and draws
only what shows, so zoom and scroll change in the same frame and a long edit costs no more than a
short one. `view_scale` keeps the scroll inside the project as it is now. The widest zoom always
reaches the whole project. The ruler and snapping share `Scale::grid`, counted in 30 fps frames.
Edges and the playhead hold within 8 px and win over the grid, which holds within 4 px. Track
heights (`lanes.rs`) are a preference in `.lanes.json` beside the panel widths; headers, lanes and
hit tests all read them through `Timeline::lane_height`. In tests `store::root` is a temporary folder.

## Timeline model

Time is in microseconds (`u64`), so cuts can land between video frames and at sample accuracy.
A project holds typed tracks. Video clips go only on video tracks and audio clips only on narration,
music or recording tracks. Clips on a track are sorted and never overlap. Every edit either succeeds
whole or leaves the project unchanged. Trimming a clip's start moves its source in-point with it,
and cannot reach before the source. A track can name one effect chain.

Project and chain files carry a `schema_version`. A newer version is refused before decoding,
so it is never rewritten. Project schema 2 introduced links to reusable voices and stores the engine profile ID on generated clips.
Schema 1 opens with no inferred voice. The library previews a fresh line and renames a saved
profile by ID across projects. Replace and Relink change matching IDs in the open project as
one undoable edit, leaving the media and timing untouched. Missing voices are never silently
replaced with the first available profile.

Schema 3 adds project speakers and ordered dialogue turns. Each speaker has its own UUID,
name, default delivery and optional reusable profile ID. Turns reference speakers by UUID and
carry their own performances. Opening schema 1 or 2 groups existing performed narration by lane
and explicit profile link under anonymous numbered roles. It leaves unlinked voices unassigned
and never derives identity from filenames. Existing rendered clips stay on their original lanes.

Schema 4 links narration lanes to speaker IDs. Existing lanes with one unambiguous speaker
keep their clips and settings. Mixed legacy lanes stay unassigned. A first take uses an empty
unassigned narration lane or creates one. Later takes reuse the speaker’s lane. Replacement
retains clip ID, speaker, position and gain. A conflict leaves the old take in place.

Schema 5 adds scenes: named, non-overlapping half-open ranges (`start_us..end_us`) over the one
timeline, kept in start order. A position on a shared boundary belongs to the scene that starts
there. AddScene, RenameScene, ResizeScene, SplitScene and RemoveScene are core commands;
removing a scene drops only the marker and never touches clips or media. Older projects open
with no scenes.

Schema 6 adds clip links. Link gives two or more clips one link ID; Unlink clears it from the
whole group. Move shifts every linked clip by the same amount on its own lane (only the addressed
clip may change lanes), Trim moves the matching edges of each by the same amounts, Split cuts
every linked clip that spans the position and links the right halves, and Delete removes the
group. Each runs on a copy of the project, so a collision on any lane refuses it whole and
relative source offsets between picture and sound never drift. The clip inspector shows a link
and offers Unlink.

RippleDelete removes `start_us..end_us` from the named lanes (all lanes by default) and closes
the gap: clips inside go, clips crossing an edge keep their outside parts at the same source
offsets (pieces under 10 ms go with the range), and everything later moves earlier by the
range's length. Scene edges move the same way and scenes left under 10 ms are removed. Right
halves of split linked clips are linked to each other. A range that would move a linked clip
while its partner's lane is left out is refused. The session's Undo restores every lane and
scene, gaps included.

MoveScene and DuplicateScene carry a scene's content on every lane. **Split policy:** a clip
crossing the scene's edge is split at that edge; the part inside travels with the scene and the
outside parts stay, each at its own source offset. A move ripple-deletes the scene's range,
then opens a gap of the same length before the scene now at `index` (or after the last one) and
puts the content there, so internal timing is kept, scenes of unequal length simply trade
places, and everything outside the span between the old and new place does not move. Clips
lying wholly inside keep their IDs; split pieces get new ones. A duplicate inserts a copy with
new clip, link and scene IDs right after the original and pushes later work back by its length.

**Script editing.** Narration’s Script panel lists the ordered turns and their performance marks.
Choose a speaker or type a new role, then use Add turn or Cmd/Ctrl+Enter to save without synthesis.
Select a name to edit and reassign that turn. Switching speakers preserves the working words
and delivery marks. Reordering changes script order and leaves timeline clips in place.

## Effect chains

A chain is a list of up to 16 effects: `cleanup`, `equalizer` (up to 8 bands), `compressor`,
`limiter`, `utility`, `reverb` and `delay`. It runs on 32-bit float stereo frames. `Chain::process` keeps state across calls and is
safe on the audio thread. `Chain::render` processes a whole clip and removes the chain's latency.
`crates/audio/chains/voice-clean.json` is the built-in narration cleanup. Its structure follows
audio-platform's `plugins/chains`, but each slot holds its settings inline instead of a plug-in preset.

## Tone

People see four knobs per track: warmth, clarity, air (−1…1) and evenness (0…1). Projects
store only those values. `cueframe_audio::tone::voice_chain` turns them into the hidden chain:
80 Hz rumble cut, a low shelf for warmth, a mud cut and presence bell for clarity, a high shelf
for air, an RMS compressor whose threshold, ratio and make-up follow evenness, and a −1 dBFS
limiter. Each knob moves its band by about ±3 dB; the chain itself is never shown.

**Presets, on demand.** A sound track may instead carry `effects` (schema 14): a `Preset` (Clean,
Podcast, Broadcast, Music bed) and the order of its four stages (cleanup, EQ, compressor,
limiter), any of which can be left out. The **Preset** row selects a preset and **Chain order** opens the stages.
A preset requires at least one stage and forbids duplicates. Voice presets can run an
optional EQ and dynamics adjustment before their ordered stages. With neutral knobs and
no tone curves the mixer omits that adjustment. Both chains are built off the audio thread
and playback and WAV export share the same path.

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
- `PUT /narration/{id}/tone` (not used by the app, which applies tone live in its mixer) re-renders a finished narration's clean take with new knobs and
  replaces its previous tone version, so turning a knob never re-synthesizes or piles up files.
  Tone versions are marked with the effect type `cueframe_tone`.

The app generates takes without a tone: the Narration track's knobs shape them live.

## Voice

Voicebox runs TTS, cloning and transcription in its Python backend (MLX on Apple Silicon, PyTorch
elsewhere). The app starts it out of sight (see The app). The plan in [Roadmap](Roadmap.md) is to
move inference into Rust so voices work on iOS and Android and the Python runtime
and its GPL parts leave the shipped app.

The voice library is Voicebox's profiles: record, capture or upload a sample, transcribe it with
Whisper, then edit the transcript. **Fix with AI** (`POST /transcribe/correct`) asks the LLM to
correct misheard words and punctuation while keeping every spoken word, fillers included,
because the transcript must match the recording for cloning. Voicebox's own refinement prompt
removes fillers and is meant for dictation, not samples.

When `POST /transcribe` returns HTTP 202 for a model download, Studio polls
`/models/status` for that model for up to ten minutes and resubmits the original
audio once when ready. A failed download leaves the sample available for retry.

`POST /transcribe` sends plain-text requests to a hosted deployment when
`CUEFRAME_TRANSCRIBE_MODEL` names one (`services/hosted_transcribe.py`, on the LLM's endpoint and
key, prompted to keep fillers); otherwise, and for timed transcripts, it uses Whisper.

An LLM named in the environment (`CUEFRAME_LLM_*`, or `AZURE_OPENAI_*` with
`CUEFRAME_LLM_MODEL`) wins over the endpoint saved in the app's settings, so keys stay out of
the database. Endpoints must be HTTPS (or localhost).

## Mobile touch prototype

The SwiftUI and Android views in `crates/mobile` hold original and draft text
in memory. The hosts only open a document and export a copy through system
pickers. The Rust static library loads both versions with `Project::from_json`,
filters clips by scene, applies linked trims through `Command::Trim` and reports
`changes::summarize`. Only the C ABI borrows the host's UTF-8 buffer. Each host
copies and frees the reply. Errors carry no document and leave the previous
draft in place. Media stays on desktop. See the mobile README for verification.

## Desktop navigation and review

See the [sample captures and verification notes](Design/README.md) for the exercised paths.

Voices uses its own page with the same in-memory flow. Navigation stops preview playback and hides project shortcuts without rebuilding the session.

Audition probes supported emotions through narration compilation without generating audio. Request IDs guard responses and playback requires decodable audio.

The voice library keys presets by engine identifier and preview requests by UUID. Only an explicit choice returns a profile to the narration picker.

Sample review keeps the waveform mounted during transcription. Recognition flags five or more identical trailing words without changing the text. Moving a handle invalidates pending recognition and retains the last corrected words for reference.

The audition stores one editable line and an optional conversation prompt. Editing moves current audio to the previous take and disables saving until a matching render succeeds.

Session::open resets agent permissions to the default before announcing the new project.

The editor allocates inspector width only during selection, review or recording. Settings uses a separate workspace and the existing project command handlers.

Story reuses cached thumbnails and renders timed words as links. The preview clamps its frame lookup to the last in-range microsecond without changing the timeline or export duration.

### Drawer layout

The narration drawer stacks its script and take below 720 logical pixels of panel width. The voice picker shares a row only with Browse. Headless Iced pointer tests exercise drawer actions with the engine offline.

Timeline selection commits on release so mounting the inspector cannot interrupt the gesture. Clip::split_blocker supplies the core and UI boundary rule. A paused seek invalidates the pending frame, and stale results cannot clear a newer decode.

**Delivery.** `delivery.rs` is the export workspace; `plan.rs` is what it makes. A `Plan` copies the project and every choice (`Choices`: format, part, size, rate, mix, captions) when the save picker opens, so later edits, retries and a switched project can't change it, and the summary, the sound, the picture and the captions come from the same values. Agents' `export_audio` and `export_video` build the same plan from `Choices::usual`. Caption files are cut to the part and timed from its start; a plan without captions refuses to write one. Edit check errors inside the part, unread media and a missing encoder stop an export before the picker. Monitor solo stays local to playback.

One export runs at a time, on a blocking thread with `jobs::Progress`. It outlives a project switch, and its line then names the project it came from. Every file goes to `.part` and is renamed when whole. `trouble` sorts a failure into encoder, place, full disk or other, which decides the ways forward offered.

Narration invalidates its request UUID on cancellation. A late queue receipt cancels only its own job. Polls never overlap and WAV validation precedes preview and placement. Results arriving on another page stay available without interrupting playback.

Shared button states live in style.rs. The timeline measures title runs with the renderer paragraph API before adding an ellipsis. Desktop tests protect focus borders, disabled actions and the transport anchor at minimum width.

Story, Media, Narration and inspector widths persist locally in .panels.json outside project history. The upper workspace clamps stored dimensions to available space. The audio strip, transport and timeline are independent of the drawers.

One-line and script authoring share the narration draft. Single takes resolve a speaker from the selected voice, while Script enables role overrides. Placement previews occupied lanes and keeps the original clip identity on replacement.

**Activity.** `activity.rs` schedules nothing and keeps no job states: `activity_rows` reads the script queue, the take, word timing, imports, the export and `jobs.rs` each time it draws, so a row cannot outlive its work, and a finished row is shown only while its clip or file exists. `<project>/.unfinished-<cut>.json` holds the IDs of lines not yet placed and the name of a running export, never words; it is read when the cut opens, lines that did reach the timeline are dropped, and the rest are listed as interrupted. Results carry what asked for them (a request ID, or `session.opened()`), so one that comes late after a switch or a retry is ignored. Switching cancels the engine's current generation. A request the engine does not answer (60 s at most) fails its line and restarts the engine once for the rest.

**Missing media.** `relink.rs` finds and puts back files, `missing.rs` is its state and view. Library files are named by asset, so putting one back under its old name mends every cut and checkpoint with no edit and no undo step. `<project>/media.json` maps each library file to its size, time and fingerprint, learned in the background after a load or import; it is a cache and safe to delete. A folder search (bounded, links not followed) relinks only the same bytes; same-named files wait for a yes. `Need::put_back` reads the whole stand-in and compares its kind and length with the recorded one and the furthest point any cut or checkpoint plays, copies it beside the library, checks the copy, then renames it. A missing linked sound is extracted again from its video; one that exists is kept. Only that asset's peaks, pictures and timings are read again.

The Media browser uses shared PCM, cached peaks and bounded poster decoding. Preview has its own cursor. Picker and file-drop imports share a background path with per-file results keyed by session opening. Timeline drops resolve a lane and time, then place linked footage in a single session edit.

**Device settings (schema 29).** `core/devices.rs` holds each preset's EQ, compressor and limiter settings,
their ranges, and `Effects.devices`: the devices a track has settings of its own for. An absent
device plays the preset's, so unedited projects sound as before. The fifth device, utility (width,
then balance, then gain), is off until it is set. Order of level and pan, each applied once: clip
gain, fades and pan; de-esser and the tone knobs; the rack in its order; track level. The tone knobs
are a separate stage and never rewrite a device.

`tone::preset_chain` turns the settings into the chain that playback, export and the EQ graph
(`tone::response`) share. While playing, `live.rs` sends a `Tuning` (every device's settings, by
value) to the running mix over a bounded channel; `Chain::tune` moves there over a few milliseconds
with filters, envelopes and delays intact and nothing allocated. Changing which devices run, or
their order, needs a new chain, so playback restarts at the playhead on release.

**Noise and breaths (schema 31).** `Track.voice_cleanup` holds two strengths and a bypass.
`cueframe_audio::restore` listens through a whole recording once. It takes the room's spectrum from
the quietest steady moments, keeps what a smoothed spectral gate (1024 points, every 256, widened a
step each way so a word's attack passes) would take out, and marks breaths: unvoiced, without a
hiss, 0.12 to 1.2 s, well under the voice and with quiet on both sides. `Pcm::restoration` caches
the result beside the decoded sound, so a replaced recording is listened to again. The audio thread
only subtracts a share of the kept noise and turns the marked stretches down, at the source frame,
before clip gain, fades, pan, de-esser, tone and rack. Any start, seek, speed, preview or render
therefore hears the same. The editor works it out off the main thread and plays the recording as it
is until then; a render waits for it. Ducking still follows the original recording. Saved chains
leave these strengths out, since they belong to a recording. The comparison lowers the original by
the power the noise had within the speech. Limits: one noise profile for each recording, no
separation of voices or music, and `crates/dsp`'s own transform, so no model or dependency.

**Reverb and delay (schema 30).** `Stage::Reverb` and `Stage::Delay` wrap `dsp::reverb` and
`dsp::echo`. They are off until added and go in before the limiter. `core/devices.rs` holds their
ranges and usual settings; feedback is at most 0.9. Their buffers are allocated with the chain, off
the audio thread. Every play, seek, bypass, project switch and render builds a new `Mix`, so nothing
rings from before; a loop keeps the same chain, so a tail runs on over the seam. The lane's chain
runs on silence between clips, which carries a tail over a clip's edge. `TrackMix::fade_tail` ends
it over 20 ms where the mix ends, for preview and export alike, and the length never changes.

**Saved chains.** `core/chains.rs` has `SavedChain`: a version, a name, the rack's `Effects` and, from
a voice track, the active tone and de-esser amount. Level, ducking, curves, media and speakers stay
out. `store.rs` keeps each in `<projects folder>/chains/<id>.json`, refuses a name already in use and
lists a file it can't read with the reason. The version is checked before the devices, so a newer
chain is refused rather than half read; raise `chains::VERSION` when a device or setting is added.
Trying one (`chains.rs` in the app) plays `Project::with_chain`, a copy, so canceling has nothing to
restore. `Command::ApplyChain` copies the settings into the project in one step and never links back
to the file. It leaves clip curves as they are, and a chain with voice knobs only fits voice tracks.

Preset order and bypass are independent. Absent bypass lists preserve older projects. Rack edits preflight a chain before the session command. Monitor comparison omits the selected track’s de-esser, tone and preset while retaining level and ducking. Offline delivery always uses stored settings.

Live playback attaches one preallocated stereo peak tap per audible lane and one before the master clamp. The mixer posts per-block maxima through relaxed atomics. The UI drains them at 20 Hz and clears the display when playback ends. Offline renders omit the taps.

Replacement candidates live in .takes/<cut> as request records referencing a single project WAV and a snapshot of the target clip. A/B renders a temporary project through the timeline mixer. Commit validates the snapshot through the core retake operation and writes one session edit. Unplaced takes never enter delivery.

Story phrases use timeline positions from the source alignment after trim and speed. Pause edits split the lane inside a verified gap and skip or insert silence while retaining source time for the remaining words. Fitted retakes use the same replacement path for preview and commit, rescale visible automation into the new recording and reject speeds outside 0.90–1.10×.
