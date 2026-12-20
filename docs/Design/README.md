# Cueframe interface

**Hybrid is the approved direction.** Use Story for everyday editing, Canvas for focused sample selection and Studio’s inspector only when something needs adjusting. The screens below use sample data. The [roadmap](../Roadmap.md) owns scope. See [the application status](../../README.md) for implemented behavior.

## Desktop build · sample project

These are captures of the Rust desktop app with After Dark and synthetic demo narration. Open any image at full size. The names are sample profiles from separate runs.

[![After Dark with timed Story text and a single timeline](desktop-editor.png)](desktop-editor.png)

| Task | Sample screen | What to try |
| --- | --- | --- |
| Find a line | [Track inspector](desktop-track.png) | Click a word in The quiet dock. Select Ryan to adjust the track at the same playhead position. |
| Hear a voice | [Library](desktop-library.png) · [Playback](desktop-playback.png) | Choose Voices and play a row. Stop ends playback. Use the row menu for management. |
| Select audio | [Trim](desktop-trim.png) | Choose New voice, import a clip, drag a handle and loop the selection. |
| Check the words | [Corrected transcript](desktop-transcript.png) | Transcribe the selection. Edit the words to match the recording and name the voice. |
| Compare takes | [Preview](desktop-preview.png) · [Previous take playing](desktop-compare.png) | Listen to the test line, change pitch and regenerate. Compare the two takes before saving. |
| Assign | [Library](desktop-library.png) | In Narration, browse for a voice and choose Use voice. Return to Editor. |

[Before the Story pass](desktop-before.png) shows the earlier editor with the same sample project.

### Verification · December 18, 2026

An isolated macOS test build drove desktop messages with a copy of After Dark, a fresh Voicebox database and two synthetic Ryan lines. Screenshots came from the app window. Tests used cached local models.

- Checked 1280 × 800 and 1440 × 900. Seeking to a timed word, opening the track inspector and visiting Voices preserved position and track selection on return.
- Imported WAV, trimmed, transcribed with Whisper, edited text, generated a preview, changed pitch, regenerated, played the prior take, saved and picked the profile in Narration. Four generation requests matched the initial preview, regeneration, library play and a second candidate. Stopping a pending library preview suppressed late playback.
- Confirmed discard after the second preview. The engine deleted the audition, the project JSON matched byte for byte and restarting listed only the saved profile.
- Started once with a missing engine path, verified failure and restarted the engine with its installed path. Escape returned from Settings. Library playback reached Stop. Switched to Editor during recognition and returned to the same trimmed sample and editable transcript.
- Whisper appended repeated words on one run. Corrected sample text is shown above. A regression check covers the warning and preserves the words. Tests simulate offline recognition, retry, duplicate requests and interrupted model downloads.
- Coverage excludes a fresh machine download, physical network loss, microphone input, subjective audio quality, native window capture, full keyboard traversal and other operating systems.

## Design concepts

Open [prototype.html](prototype.html) locally in a desktop browser. No install or server is needed. Start in Hybrid. Choose Edit, New voice or Dialogue. The review bar and workflow switcher are for comparison. They do not prescribe permanent app navigation.

### Hybrid concept

[![Story editor with speaker lanes](hybrid-editor.svg)](hybrid-editor.svg)

| Focused trimming | Selected speaker |
| --- | --- |
| [![Voice sample](hybrid-voice.svg)](hybrid-voice.svg) | [![Conversation mix](hybrid-dialogue.svg)](hybrid-dialogue.svg) |

- Select a scene to seek with the picture visible. Select a speaker name or voice clip to open the inspector. Selecting the speaker alone keeps the playhead still.
- In Dialogue, selecting a turn brings its clip into focus and temporarily replaces the side preview with that speaker’s mix. Close or Escape restores the preview. Mute remains independent.
- New voice uses a focused waveform. Keep the same selection through transcript correction and audition. Return to the same project and position afterward.
- Ship one workspace. The A/B/C comparison controls belong only to this prototype. These screens guide the layout. Each issue defines the behavior to implement.

## Earlier studies

| Study | Edit | New voice | Dialogue |
| --- | --- | --- | --- |
| A · Studio | [![Studio editor](studio-editor.svg)](studio-editor.svg) | [![Studio sample](studio-voice.svg)](studio-voice.svg) | [![Studio conversation](studio-dialogue.svg)](studio-dialogue.svg) |
| B · Canvas | [![Canvas editor](canvas-editor.svg)](canvas-editor.svg) | [![Canvas sample](canvas-voice.svg)](canvas-voice.svg) | [![Canvas conversation](canvas-dialogue.svg)](canvas-dialogue.svg) |
| C · Story | [![Story editor](story-editor.svg)](story-editor.svg) | [![Story sample](story-voice.svg)](story-voice.svg) | [![Story conversation](story-dialogue.svg)](story-dialogue.svg) |

## Compare the same task

1. Select the second scene and locate Theo. Drag the divider in Studio or Story, scrub the ruler and switch layouts. Does the current sentence stay easy to find?
2. In New voice, isolate a clean phrase using both handles. Review the transcript, correct a word, audition a custom line and inspect the Keep action. Decide whether seeing the other speaker helps.
3. In Dialogue, select the last turn, mute Maya and change Theo's level in Studio. Compare the effort of locating a turn in Canvas against the cost of hiding the mixer.

Studio keeps precise controls visible but narrows the picture. Canvas reduces competing panels at the cost of extra selection steps. Story keeps words and picture together but needs a temporary inspector for detailed adjustments. The approved hybrid combines these treatments in one workspace.

The prototype runs visual playback only. Its waveform, sample transcript, conversation and review note are illustrative. It has no voice engine, media access, agent session or persistence. The tone knobs show placement only. The dialogue reference shows a selected turn. To reproduce a view, open the HTML with a fragment such as `#Story-Dialogue`.

## Design system

Use the existing iced theme in [style.rs](../../crates/app/src/style.rs) as the implementation baseline. Keep the mockups out of shipped assets.

| Element | Starting treatment |
| --- | --- |
| Surfaces | Background #121517, panel #191D20, raised #21262A. Separate areas with spacing or a single #2A3034 line. |
| Actions | Reserve teal for primary action, focus and the active range. Keep destructive actions distinct and labeled. |
| Type | System sans. 14–16 px controls, 17–20 px speech, 24–32 px headings. Use tabular time values. |
| Layout | 8 px spacing rhythm, 24 px panel gutters, 36 px actions, 8 px control radii. Collapse secondary panels before shrinking the canvas. |
| Speakers | Stable name, initials and color across transcript, lane and inspector. A high-contrast outline indicates selection. Color alone never identifies a speaker. |
| Interaction | One timeline, one inspector, direct manipulation and reversible commands. Offer keyboard equivalents and visible focus. Keep the palette contextual. Avoid a permanent agent panel. |

## Editor

Follow the [hybrid editor](hybrid-editor.svg) for layout and the [speaker inspector](hybrid-dialogue.svg) for selection behavior. Keep selection and playhead distinct. Selecting a word seeks, playback follows the current word without stealing keyboard focus, and an empty selection dismisses detailed controls. The same clip remains selected across panel changes. Missing media should offer relinking. A project without clips starts with import or record. Keep unavailable controls out of the default transport.

In the prototype, Space starts visual playback when the workspace has focus. Cmd or Ctrl K opens the example palette. Escape dismisses a dialog. The production palette should dispatch the same validated commands as menus and MCP.

## Voice

Start with recording or import. Show the entire waveform, a bright selection and its duration. Keep source audio immutable. Loop just the selection and allow keyboard nudging. Report a short, silent or clipped selection near the waveform. Use exactly the selected samples for replay, transcription and cloning.

Keep typed corrections when a request fails. Changing the audio range makes earlier results stale. Show the stale text for recovery, and never let a late response replace newer edits. Preserve fillers. Preview optional AI corrections before applying them.

Audition a custom sentence, retry only a failed take and compare with the source or another speaker. Keep the candidate private until Keep voice. Back preserves the work. Discard cleans up provisional assets. A missing model should offer download size and progress without blocking the rest of the project.

## Dialogue

A project speaker is a role with a reusable voice assignment. Two roles may share a voice. Select a turn to locate its clip and reveal the speaker inspector. Distinguish a lane-wide mix change from a line-specific delivery edit. Keep names visible when vertically scrolling and allow intentional overlaps on different lanes. A timing conflict offers keep timing or ripple, with the affected range shown before commit.

Show pending, generating, failed and ready status per turn. Keep playable takes until their replacements succeed. A failed or missing profile should leave existing sound available. Do not regenerate unaffected dialogue.

## Release walkthrough, 2026-12-20

After Dark rebuilt with made-up footage and music and real Ryan takes, driven through the editor's own controls: [the script just spoken at 1280 × 800](walkthrough-laptop.png) and [the delivered cut at 1920 × 1080](walkthrough-desktop.png).

## How it's said, 2026-12-20

[The delivery and pronunciation panel](../../crates/app/screens/how-its-said.png) with a voice that can't take written direction, from the app's reviewed screens. It takes the editor's place in Narration while open.

## Earlier references

The [original concept prompts](concept-prompts.md) and accompanying PNGs remain historical visual references. Prefer the linked issue's acceptance criteria when it differs from a study.
