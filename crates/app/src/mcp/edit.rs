//! Tools that change things: ordered command batches on live work or a draft, undo and redo,
//! drafts and checkpoints. Each goes through the session as the agent, so the person's access
//! level, revision checks and one-undo-step-per-batch apply exactly as they do in the editor.

use super::ToolError;
use super::inspect::uuid;
use crate::session::{Access, Actor, Decision, Session, SessionError, Status};
use crate::store;
use cueframe_core::Command;
use serde_json::{Value, json};

const COMMANDS: &str = "Each command is an object with a \"command\" name and its fields; IDs are strings and times are microseconds. Clips: split {track, clip, at_us, right?}, trim {track, clip, start_us, end_us}, move {track, clip, to, start_us}, delete {track, clip}, move_clips {clips: [{track, clip, to}], by_us} (moves several by one signed time, each to a lane of its kind; linked clips follow once; all or none), duplicate_clips {clips: [{track, clip, to}], by_us, ids?} (the same but leaves the originals; ids names the copies, listed clips first, then linked ones), delete_clips {clips: [{track, clip}]}, crossfade {track, clip, crossfade?: {duration_us (10000–4000000), shape?: equal_power|linear, bend? (-0.96–0.96)}} (into a sound clip from the one it touches, centred on the cut; nothing moves; each plays on into its spare source, so it is refused with the longest that fits; absent removes it; goes away when the clips part), move_over {track, clip, to, start_us, shape?} (moves a sound clip partly over one neighbour and crosses them over the overlap), clip_label {track, clip, label?, color?: red|orange|yellow|green|teal|blue|purple|pink} (absent clears; split halves and scene copies keep it), clip_speed {track, clip, speed} (0.25–4; linked clips follow, the clip keeps its source so its length changes; refused if it would collide or pass the source end), clip_picture {track, clip, picture: {x, y, scale, crop: {left, top, right, bottom}}} (picture clips; x and y offset the centre by fractions of the canvas, −1…1; scale 0.1–4; crop fractions of each edge, at most 0.9 per axis), link {clips:[{track, clip}]}, unlink {track, clip}, camera_focus {track, clip, focus: {x, y, width, height}, zoom, dim?, start_us, end_us} (picture clips; focus in canvas fractions from the upper left; zoom 1–3, 1 only highlights; dim 0–0.8 darkens outside the focus; eases in from start_us, holds and is back to full frame at end_us, at least 0.3 s inside the clip; refused if it overlaps another move), set_camera {track, clip, moves} (replaces a clip's moves as get_camera lists them but in source time; [] clears them), redact {track, clip, area: {x, y, width, height}, start_us, end_us} (hides an area, in fractions of the source picture, behind an opaque box in every frame, export and preview; up to 16 per clip), set_masks {track, clip, masks: [{start_us, end_us, keys: [{at_us, area}]}]} (source time; replaces them, [] shows everything), ripple_delete {start_us, end_us, tracks?}, lift_range {start_us, end_us} (removes and leaves the gap), move_range {start_us, end_us, to_us} (moves a range on every lane; refused if it crosses a scene edge). Captions: caption_text {key, text?} (key from get_captions; no text clears the correction), caption_style {style: {burn_in, preset: clean|boxed|large, position: bottom|top}}, apply_brand {style: {name, captions: {burn_in, preset, position}, brand: {font?, background: [r, g, b], motion: linear|smooth|glide|still}}} (caption treatment, caption font, canvas colour and easing for new camera moves in one step; a font that is not installed falls back when drawn). Mix: clip_gain {track, clip, gain_db}, fades {track, clip, fade_in_us, fade_out_us}, automation {track, clip, parameter?: volume|pan|de_ess|warmth|clarity|air|evenness, points: [{source_us, level, bend?}]} (ascending source time, normalized 0–1, [] resets one parameter, default volume replaces fades, pan and bipolar tone center at 0.5, bend shapes the next segment from -0.96 to 0.96, zero linear, tone available on voice tracks), automation_bypass {track, clip, parameter, bypassed} (keeps the curve but plays the track's own setting; drawing the curve again turns it back on; get_project lists each track's automation_controls with their units and neutral level), de_ess {track, amount} (voice tracks, 0–1), voice_cleanup {track, cleanup: {noise?, breaths?, bypassed?}} (voice tracks, strengths 0–1 of taking steady room noise and lone breaths out of the recordings, before everything else; bypassed plays them as recorded), track_gain {track, gain_db}, mute {track, muted}, ducking {track, duck_db?} (music only: dip by -3 to -30 dB while unmuted narration or recordings are audible; absent turns it off), track_effects {track, effects?: {preset: clean|podcast|broadcast|music_bed, order: [cleanup|equalizer|compressor|limiter|utility|reverb|delay], bypassed?: [...], devices?: {equalizer?: {bands: [{shape: low_cut|low_shelf|bell|notch|high_shelf|high_cut, frequency_hz (20–20000), gain_db? (±24), q? (0.1–18), stages? (1–4, cuts only)}] (up to 8), output_db?}, compressor?: {threshold_db (−60–0), ratio (1–20), knee_db (0–24), attack_ms (0.1–200), release_ms (5–2000), makeup_db (0–24)}, limiter?: {ceiling_db (−24–0), input_db (±24), release_ms (1–2000)}, utility?: {gain_db (±24), pan (−1–1), width (0 mono–2)}, reverb?: {decay_s (0.1–10), damping_hz (500–20000), mix (0–1)}, delay?: {time_ms (20–2000), feedback (0–0.9), damping_hz (500–20000), mix (0–1), ping_pong?}}}} (absent returns to custom tone; a device left out of devices plays the preset's settings), apply_chain {track, chain: {version: 2, name, effects?, voice?: {tone, de_ess}}} (a whole sound at once, effects as in track_effects; voice only on voice tracks; clips keep their curves). Tracks: add_track {kind, name, id?}, rename_track {track, name}, reorder_track {track, index}. Scenes: add_scene {name, start_us, end_us, id?}, rename_scene {scene, name}, resize_scene {scene, start_us, end_us}, split_scene {scene, at_us, right?}, remove_scene {scene}, move_scene {scene, index}, duplicate_scene {scene, id?}, fit_scene {scene} (speeds the scene's footage and linked sound up to 1.5× or down to 0.75× so it ends 0.5 s after its last narration, trimming the footage's end if 1.5× is not enough; refused if narration crosses the scene edge or footage is too short; get_scene shows the plan as fit), scene_transition {scene, transition?: {kind: dissolve|fade_black, duration_us (100000–2000000), audio}} (entering the scene, centred on its start; absent is a cut; short scenes shorten it; audio fades sound that ends or starts there). Cast and script: set_speaker {speaker: {id, name, voice_id, delivery: {emotion: neutral|happy|sad|angry|excited|calm|surprised|sarcastic|whisper, pitch_semitones}}} (adds or replaces a role in this project; voice_id must be one get_cast lists, and the voice library itself is never changed), add_turn {speaker_id, performance: {parts: [{kind: text, text, style: {emotion, pitch_semitones}} | {kind: cue, cue: breath|pause (with ms)|laugh|chuckle|sigh|cough|gasp|clear_throat}], delivery?}, id?}, edit_turn {turn, speaker_id, performance}, set_pronunciations {pronunciations: [{word, say, match_case?}]} (replaces the list; whole words only; the script and captions keep their spelling), set_delivery {delivery: {instruction?, emotion?, pitch_semitones?}} (the project's; a speaker's own delivery, then a performance's delivery of the same shape, takes its place; instruction reaches only voices that follow written direction; takes already made keep their sound until regenerated), set_turn_gap {turn, gap_us} (silence before the line's take; negative overlaps the previous line; later lines follow), reorder_turn {turn, index}; generate_turns renders lines into takes. Shape: reframe {aspect: landscape|portrait|square} (full-frame pictures fill the new shape around their camera focus targets and camera moves follow; picture in picture keeps its place; a clip whose targets no longer fit is reported by check_edit as framing until its picture or camera changes; Studio fills in picture sizes). Pass your own new UUID as right or id to refer to what a step creates in later steps.";

pub fn tools(handle: &Value) -> Vec<Value> {
    let schema = |properties: Value, required: &[&str]| {
        let mut schema = handle.clone();
        for (key, value) in properties.as_object().into_iter().flatten() {
            schema["properties"][key] = value.clone();
        }
        let mut needed = vec![json!("handle")];
        needed.extend(required.iter().map(|r| json!(r)));
        schema["required"] = json!(needed);
        schema
    };
    let draft = json!({ "type": "string", "description": "A draft ID from create_draft." });
    vec![
        json!({ "name": "apply_edits",
            "description": format!("Apply commands in order as one change and one undo step, or none of them. Without draft this edits live work and needs Edit access; with draft it edits that draft and needs Suggest. expected_revision must be the revision you last read (the draft's revision for a draft); if the project moved on you get a conflict and nothing changes. {COMMANDS}"),
            "inputSchema": schema(json!({
                "expected_revision": { "type": "integer" },
                "draft": draft,
                "commands": { "type": "array", "items": { "type": "object" }, "minItems": 1 }
            }), &["expected_revision", "commands"]) }),
        json!({ "name": "undo", "description": "Undo the last live change, the person's or an agent's. Needs Edit.",
            "inputSchema": schema(json!({}), &[]) }),
        json!({ "name": "redo", "description": "Redo the last undone live change. Needs Edit.",
            "inputSchema": schema(json!({}), &[]) }),
        json!({"name":"make_highlight","description":"Shorten an existing draft to at most target_us. Generate any revised turns first. Supply scene IDs in priority order and optionally priority_turns that must survive. Fits whole scenes, preserving chronology. Returns actual_us or a constraint without editing.",
            "inputSchema":schema(json!({"draft":draft,"expected_revision":{"type":"integer"},"target_us":{"type":"integer"},"scenes":{"type":"array","items":{"type":"string"}},"priority_turns":{"type":"array","items":{"type":"string"}}}),&["draft","expected_revision","target_us","scenes"])}),
        json!({ "name": "create_draft", "description": "Copy live work into a draft to propose changes the person reviews. Needs Suggest.",
            "inputSchema": schema(json!({}), &[]) }),
        json!({ "name": "get_draft", "description": "A draft's revision, the live revision it was forked from, whether promoting it is still possible, and what it changes: by scene, each change with its kind (added, removed, moved, trimmed, changed), ids, timeline range, duration delta and a description, plus the total duration delta.",
            "inputSchema": schema(json!({ "draft": draft }), &["draft"]) }),
        json!({ "name": "discard_draft", "description": "Drop a draft. Needs Suggest.",
            "inputSchema": schema(json!({ "draft": draft }), &["draft"]) }),
        json!({ "name": "promote_draft", "description": "Accept a whole draft: saves a \"Before agent draft\" checkpoint, then makes the draft live as one undo step, only if live work has not changed since it was forked or reconciled. Needs Edit.",
            "inputSchema": schema(json!({ "draft": draft }), &["draft"]) }),
        json!({ "name": "decide_proposal", "description": "Decide one proposal (one apply_edits batch) in a draft. accept applies it and any open proposal it depends_on to live work as one undo step (needs Edit and a current draft; reconcile first if live work moved on). reject drops it and anything built on it from the draft; revise sends it back with a note for the agent. reject and revise need Suggest.",
            "inputSchema": schema(json!({ "draft": draft, "proposal": { "type": "string" },
                "decision": { "type": "string", "enum": ["accept", "reject", "revise"] },
                "note": { "type": "string" } }), &["draft", "proposal", "decision"]) }),
        json!({ "name": "reconcile_draft", "description": "Replay a draft's open proposals on current live work after it moved on. Proposals that no longer apply are marked revise with the reason. Needs Suggest.",
            "inputSchema": schema(json!({ "draft": draft }), &["draft"]) }),
        json!({ "name": "list_checkpoints", "description": "Named checkpoints saved for this project, newest first.",
            "inputSchema": schema(json!({}), &[]) }),
        json!({ "name": "save_checkpoint", "description": "Save the live project as a named checkpoint. Needs Edit.",
            "inputSchema": schema(json!({ "name": { "type": "string" } }), &["name"]) }),
        json!({ "name": "restore_checkpoint", "description": "Replace live work with a checkpoint as one undo step. Needs Edit.",
            "inputSchema": schema(json!({ "checkpoint": { "type": "string" } }), &["checkpoint"]) }),
    ]
}

fn session_error(error: SessionError) -> ToolError {
    ToolError(match error {
        SessionError::Stale { expected, current } => json!({
            "conflict": true,
            "expected_revision": expected,
            "current_revision": current,
            "message": "The project changed since you read it. Nothing was applied; read it again and retry.",
        })
        .to_string(),
        SessionError::Batch(failed) => json!({
            "failed_step": failed.index,
            "message": failed.error.to_string(),
            "applied": false,
        })
        .to_string(),
        other => other.to_string(),
    })
}

fn commands(arguments: &Value, view: &super::View) -> Result<Vec<Command>, ToolError> {
    let list = arguments["commands"]
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| ToolError("Pass commands as a non-empty array.".into()))?;
    list.iter()
        .enumerate()
        .map(|(index, command)| {
            serde_json::from_value(command.clone())
                .map(|command| crate::compose::with_sources(command, &view.videos))
                .map_err(|e| ToolError(format!("Step {index} is not a command Studio knows: {e}")))
                .and_then(|command| assignable(index, command, &view.voices))
        })
        .collect()
}

/// A speaker may only be given a voice the library has; agents never add to or change it.
fn assignable(
    index: usize,
    command: Command,
    voices: &[crate::engine::Profile],
) -> Result<Command, ToolError> {
    if matches!(command, Command::RenderTurn { .. }) {
        return Err(ToolError(format!(
            "Step {index}: use generate_turns to create dialogue media."
        )));
    }
    if let Command::Dub { .. } = &command {
        return Err(ToolError(format!(
            "Step {index}: a dub is made as a new cut. Ask the person to use Make dub under Language in the project panel and open it; then translate its lines with edit_turn."
        )));
    }
    if let Command::SetSpeaker { speaker } = &command
        && let Some(voice) = &speaker.voice_id
        && !voices.iter().any(|v| &v.id == voice)
    {
        return Err(ToolError(format!(
            "Step {index}: voice {voice} is not in the voice library. get_cast lists the voices that can be assigned."
        )));
    }
    Ok(command)
}

/// Accept, reject or send back one proposal in a draft.
fn decide(arguments: &Value, session: &mut Session) -> Result<Value, ToolError> {
    let id = uuid(arguments, "draft")?;
    let proposal = uuid(arguments, "proposal")?;
    let decision = match arguments["decision"].as_str() {
        Some("accept") => Decision::Accept,
        Some("reject") => Decision::Reject,
        Some("revise") => Decision::Revise(
            arguments["note"]
                .as_str()
                .unwrap_or("Please revise this.")
                .to_owned(),
        ),
        _ => return Err(ToolError("decision is accept, reject or revise.".into())),
    };
    session
        .decide(Actor::Agent, id, proposal, decision)
        .map_err(session_error)?;
    let revision = session.draft(id).map(|d| d.revision);
    Ok(json!({ "decided": proposal, "draft_revision": revision }))
}

fn highlight(arguments: &Value, session: &mut Session) -> Result<Value, ToolError> {
    let draft = uuid(arguments, "draft")?;
    let revision = arguments["expected_revision"]
        .as_u64()
        .ok_or_else(|| ToolError("Pass the draft revision.".into()))?;
    let target = arguments["target_us"]
        .as_u64()
        .ok_or_else(|| ToolError("Pass target_us.".into()))?;
    let ids = |field: &str| {
        serde_json::from_value::<Vec<uuid::Uuid>>(arguments[field].clone())
            .map_err(|_| ToolError(format!("Pass {field} as a list of IDs.")))
    };
    let scenes = ids("scenes")?;
    let turns = if arguments.get("priority_turns").is_some() {
        ids("priority_turns")?
    } else {
        Vec::new()
    };
    let current = session
        .draft(draft)
        .ok_or_else(|| session_error(SessionError::NoDraft(draft)))?;
    if revision != current.revision {
        return Err(session_error(SessionError::Stale {
            expected: revision,
            current: current.revision,
        }));
    }
    let source = current.project.duration_us();
    let edits = current
        .project
        .highlight_edits(target, &scenes, &turns)
        .map_err(|e| ToolError(e.to_string()))?;
    session
        .edit_draft(Actor::Agent, draft, Some(revision), edits)
        .map_err(session_error)?;
    let updated = session
        .draft(draft)
        .ok_or_else(|| session_error(SessionError::NoDraft(draft)))?;
    let actual = updated.project.duration_us();
    let kept: Vec<_> = updated.project.scenes.iter().map(|s| s.id).collect();
    Ok(
        json!({"draft":draft,"draft_revision":updated.revision,"source_us":source,"target_us":target,"actual_us":actual,"kept_scenes":kept,"remaining_us":target.saturating_sub(actual)}),
    )
}

/// Runs an editing tool, or returns `None` when `name` is not one.
pub fn call(
    name: &str,
    arguments: &Value,
    session: &mut Session,
    view: &super::View,
) -> Option<Result<Value, ToolError>> {
    let agent = Actor::Agent;
    let result = match name {
        "make_highlight" => highlight(arguments, session),
        "apply_edits" => (|| {
            let expected = arguments["expected_revision"]
                .as_u64()
                .ok_or_else(|| ToolError("Pass expected_revision.".into()))?;
            let steps = commands(arguments, view)?;
            let results = if arguments.get("draft").is_some_and(|d| !d.is_null()) {
                let draft = uuid(arguments, "draft")?;
                let results = session
                    .edit_draft(agent, draft, Some(expected), steps)
                    .map_err(session_error)?;
                let found = session.draft(draft);
                let revision = found.map(|d| d.revision);
                let proposal = found.and_then(|d| d.proposals.last()).map(|p| p.id);
                return Ok(
                    json!({ "results": results, "draft_revision": revision, "proposal": proposal }),
                );
            } else {
                session
                    .apply_batch(agent, Some(expected), steps)
                    .map_err(session_error)?
            };
            Ok(json!({ "results": results }))
        })(),
        "undo" | "redo" => {
            let stepped = if name == "undo" {
                session.undo(agent)
            } else {
                session.redo(agent)
            };
            stepped
                .map(|changed| json!({ "changed": changed }))
                .map_err(session_error)
        }
        "create_draft" => session
            .fork_draft(agent)
            .map(|draft| json!({ "draft": draft, "draft_revision": 1 }))
            .map_err(session_error),
        "get_draft" => uuid(arguments, "draft").and_then(|id| {
            let draft = session
                .draft(id)
                .ok_or_else(|| session_error(SessionError::NoDraft(id)))?;
            Ok(json!({
                "draft": id,
                "draft_revision": draft.revision,
                "forked_from_revision": draft.base,
                "can_promote": draft.base == session.revision(),
                "changes": draft.changes(),
                "proposals": draft.proposals.iter().map(|p| json!({
                    "proposal": p.id,
                    "status": p.status.name(),
                    "note": match &p.status { Status::Revise(note) => Some(note), _ => None },
                    "depends_on": p.depends_on,
                    "changes": p.changes,
                })).collect::<Vec<_>>(),
            }))
        }),
        "discard_draft" => uuid(arguments, "draft").and_then(|id| {
            session
                .discard_draft(agent, id)
                .map(|found| json!({ "discarded": found }))
                .map_err(session_error)
        }),
        "promote_draft" => uuid(arguments, "draft").and_then(|id| {
            let checkpoint = store::accept_draft(session, agent, id)?;
            Ok(json!({ "promoted": true, "checkpoint": checkpoint }))
        }),
        "decide_proposal" => decide(arguments, session),
        "reconcile_draft" => uuid(arguments, "draft").and_then(|id| {
            session.reconcile(agent, id).map_err(session_error)?;
            let draft = session.draft(id).map(|d| d.revision);
            Ok(json!({ "reconciled": id, "draft_revision": draft }))
        }),
        "list_checkpoints" => Ok(json!({ "checkpoints": store::checkpoints(session.dir()) })),
        "save_checkpoint" => (|| {
            session.allow(agent, Access::Edit).map_err(session_error)?;
            let name = arguments["name"].as_str().unwrap_or_default();
            let saved = store::save_checkpoint(session.dir(), name, session.project())?;
            Ok(json!({ "checkpoint": saved }))
        })(),
        "restore_checkpoint" => (|| {
            session.allow(agent, Access::Edit).map_err(session_error)?;
            let id = uuid(arguments, "checkpoint")?;
            let project = store::load_checkpoint(session.dir(), id, session.project())?;
            session.restore(agent, project).map_err(session_error)?;
            Ok(json!({ "restored": id }))
        })(),
        _ => return None,
    };
    Some(result.map(|mut answer| {
        answer["revision"] = json!(session.revision());
        answer
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Clip, Media, Project};
    use uuid::Uuid;

    const S: u64 = 1_000_000;

    fn project() -> (Project, Uuid, Uuid, [Uuid; 2]) {
        let mut project = Project::new("Agent edits");
        let track = project.tracks[1].id;
        let clip = project
            .insert_clip(track, Media::Audio, Clip::new(Uuid::new_v4(), 0, 0, 8 * S))
            .unwrap();
        let mut scenes = [Uuid::nil(); 2];
        for (i, (start, end)) in [(0, 4 * S), (4 * S, 8 * S)].into_iter().enumerate() {
            scenes[i] = project
                .apply(Command::AddScene {
                    name: format!("Scene {i}"),
                    start_us: start,
                    end_us: end,
                    id: None,
                })
                .unwrap()
                .created[0];
        }
        (project, track, clip, scenes)
    }

    #[test]
    fn a_split_trim_gain_and_scene_reorder_is_one_undo_step() {
        let (project, track, clip, [first, _]) = project();
        let mut session = Session::in_memory(project.clone());
        session.set_access(Access::Edit);
        let right = Uuid::new_v4();
        let edits = json!({
            "expected_revision": session.revision(),
            "commands": [
                { "command": "split", "track": track, "clip": clip, "at_us": 4 * S, "right": right },
                { "command": "trim", "track": track, "clip": right, "start_us": 4 * S, "end_us": 7 * S },
                { "command": "clip_gain", "track": track, "clip": right, "gain_db": -6.0 },
                { "command": "move_scene", "scene": first, "index": 1 }
            ]
        });
        let answer = call(
            "apply_edits",
            &edits,
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(answer["results"][0]["created"][0], json!(right));
        assert_eq!(session.project().scenes[1].id, first);
        call(
            "undo",
            &json!({}),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(session.project(), &project);
    }

    #[test]
    fn a_stale_batch_conflicts_and_changes_neither_draft_nor_live_work() {
        let (project, track, _, _) = project();
        let mut session = Session::in_memory(project.clone());
        let draft = call(
            "create_draft",
            &json!({}),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap()["draft"]
            .clone();
        let mute = json!([{ "command": "mute", "track": track, "muted": true }]);
        let stale_draft = json!({ "draft": draft, "expected_revision": 7, "commands": mute });
        let Err(ToolError(conflict)) = call(
            "apply_edits",
            &stale_draft,
            &mut session,
            &super::super::View::default(),
        )
        .unwrap() else {
            panic!("a stale draft batch must conflict");
        };
        assert!(conflict.contains("\"conflict\":true"), "{conflict}");
        let draft_id = Uuid::parse_str(draft.as_str().unwrap()).unwrap();
        assert_eq!(session.draft(draft_id).unwrap().project, project);

        // Suggest cannot touch live work at all, stale or not.
        let live = json!({ "expected_revision": session.revision(), "commands": mute });
        assert!(
            call(
                "apply_edits",
                &live,
                &mut session,
                &super::super::View::default()
            )
            .unwrap()
            .is_err()
        );
        session.set_access(Access::Edit);
        let stale_live = json!({ "expected_revision": 0, "commands": mute });
        assert!(
            call(
                "apply_edits",
                &stale_live,
                &mut session,
                &super::super::View::default()
            )
            .unwrap()
            .is_err()
        );
        assert_eq!(session.project(), &project);
    }

    #[test]
    fn an_agent_accepts_one_proposal_and_sends_another_back() {
        let (project, track, clip, [first, _]) = project();
        let mut session = Session::in_memory(project);
        session.set_access(Access::Edit);
        let draft = call(
            "create_draft",
            &json!({}),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap()["draft"]
            .clone();
        let propose = |commands: Value, session: &mut Session| {
            let revision = session
                .draft(Uuid::parse_str(draft.as_str().unwrap()).unwrap())
                .unwrap()
                .revision;
            let batch =
                json!({ "draft": draft, "expected_revision": revision, "commands": commands });
            call(
                "apply_edits",
                &batch,
                session,
                &super::super::View::default(),
            )
            .unwrap()
            .unwrap()["proposal"]
                .clone()
        };
        let gain = propose(
            json!([{ "command": "clip_gain", "track": track, "clip": clip, "gain_db": -4.0 }]),
            &mut session,
        );
        let rename = propose(
            json!([{ "command": "rename_scene", "scene": first, "name": "Opening" }]),
            &mut session,
        );
        let decide = |proposal: &Value, decision: &str| json!({ "draft": draft, "proposal": proposal, "decision": decision, "note": "Shorter name" });
        call(
            "decide_proposal",
            &decide(&rename, "accept"),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap();
        call(
            "decide_proposal",
            &decide(&gain, "revise"),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(session.project().scenes[0].name, "Opening");
        assert!(session.project().tracks[1].clips[0].gain_db.abs() < f32::EPSILON);
        let read = call(
            "get_draft",
            &json!({ "draft": draft }),
            &mut session,
            &super::super::View::default(),
        )
        .unwrap()
        .unwrap();
        let statuses: Vec<(&str, Value)> = read["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["status"].as_str().unwrap(), p["note"].clone()))
            .collect();
        assert_eq!(
            statuses,
            vec![("revise", json!("Shorter name")), ("accepted", Value::Null)]
        );
        assert_eq!(
            read["can_promote"],
            json!(true),
            "accepting kept the draft current"
        );
    }
}

#[test]
fn callers_cannot_register_a_file_as_a_generated_take() {
    let input = json!({"commands":[{"command":"render_turn","turn":uuid::Uuid::new_v4(),"timing":"keep","asset":{"id":uuid::Uuid::new_v4(),"name":"Take","file":"take.wav","kind":"audio","duration_us":100_000}}]});
    assert!(
        commands(&input, &super::View::default())
            .unwrap_err()
            .0
            .contains("generate_turns")
    );
}
