//! Read-only tools: the project, its media, what the person has selected, scenes and bounded
//! timeline ranges. Every answer carries the revision it describes; passing `revision` pins a
//! read to it and fails if the project has moved on. File paths never leave Studio.

use super::ToolError;
use crate::session::Session;
use cueframe_core::{Clip, ClipAt, Micros, Project, Scene, Track};
use serde_json::{Value, json};
use uuid::Uuid;

/// The longest range one timeline read covers, and the most clips it returns.
const MAX_RANGE_US: Micros = 30 * 60 * 1_000_000;
const MAX_CLIPS: usize = 500;

/// What the person is looking at in the editor.
#[derive(Default)]
pub struct View {
    pub selected: Option<ClipAt>,
    pub playhead_us: Micros,
    /// Frame times of the project's videos, as read so far.
    pub videos: std::collections::HashMap<Uuid, std::sync::Arc<crate::video::VideoInfo>>,
    /// The voice library as the engine last listed it; empty until it answers.
    pub voices: Vec<crate::engine::Profile>,
}

/// The project a tool reads: a draft when `draft` is given, otherwise live work.
pub fn shown<'a>(arguments: &Value, session: &'a Session) -> Result<&'a Project, ToolError> {
    match arguments["draft"].as_str() {
        Some(_) => {
            let id = uuid(arguments, "draft")?;
            Ok(&session
                .draft(id)
                .ok_or_else(|| ToolError(format!("No draft {id}.")))?
                .project)
        }
        None => Ok(session.project()),
    }
}

pub fn tools(handle: &Value) -> Vec<Value> {
    let with = |extra: Value, required: &[&str]| {
        let mut schema = handle.clone();
        for (key, value) in extra.as_object().into_iter().flatten() {
            schema["properties"][key] = value.clone();
        }
        let mut needed = vec![json!("handle")];
        needed.extend(required.iter().map(|r| json!(r)));
        schema["required"] = json!(needed);
        schema
    };
    let revision = json!({ "revision": { "type": "integer", "description": "Fail unless the project is still at this revision." } });
    let range = json!({
        "revision": revision["revision"],
        "start_us": { "type": "integer", "minimum": 0 },
        "end_us": { "type": "integer", "minimum": 0, "description": "At most 30 minutes after start_us." },
        "tracks": { "type": "array", "items": { "type": "string" }, "description": "Only these track IDs." }
    });
    vec![
        json!({ "name": "get_project",
            "description": "Tracks (ID, kind, name, mute, gain, speaker), scenes, cast and length of the open project. Times are microseconds.",
            "inputSchema": with(revision.clone(), &[]) }),
        json!({ "name": "list_media",
            "description": "The project's media library: ID, name, kind and length of each file.",
            "inputSchema": with(revision.clone(), &[]) }),
        json!({ "name": "get_selection",
            "description": "The playhead, the selected clip if any, and the scene under it (or under the playhead).",
            "inputSchema": with(revision.clone(), &[]) }),
        json!({ "name": "get_timeline",
            "description": "Clips overlapping start_us..end_us, up to 500, on all or some tracks.",
            "inputSchema": with(range.clone(), &["start_us", "end_us"]) }),
        json!({ "name": "get_scene",
            "description": "One scene and the clips overlapping it on every track.",
            "inputSchema": with(json!({ "scene": { "type": "string" }, "revision": revision["revision"] }), &["scene"]) }),
        json!({ "name": "get_captions",
            "description": "Caption cues grouped from timed words: times, speaker, lines (\\n between them), whether a person corrected the wording, whether some word times are estimated, and a key naming the words covered. Correct a cue with apply_edits caption_text {key, text}. Corrections whose words were cut or retaken are listed as stale. Pass format srt or vtt to also get the file text.",
            "inputSchema": with(json!({ "format": { "type": "string", "enum": ["srt", "vtt"] }, "revision": revision["revision"] }), &[]) }),
        json!({ "name": "get_camera",
            "description": "Camera moves on every picture clip, live or in a draft: for each move its timeline start_us (starts zooming in), arrive_us (holding), leave_us (starts returning) and end_us (back to full frame), the focus rectangle in canvas fractions from the upper left, zoom (1 = highlight only), dim (darkening outside the focus) and motion. Add one with apply_edits camera_focus, replace or clear a clip's moves with set_camera. Also lists hidden areas (fractions of the source picture, with timeline times) added with redact or set_masks.",
            "inputSchema": with(json!({ "revision": revision["revision"], "draft": { "type": "string" } }), &[]) }),
        json!({ "name": "get_capture_events",
            "description": "Pointer positions and clicks recorded with window captures, for picture clips overlapping start_us..end_us: each event's kind (cursor or click), timeline at_us, source (fractions of the recorded frame from the upper left) and canvas (fractions of the canvas, null where a crop or the canvas edge hides it). Trims, speed and picture placement are applied. At most limit events (default and cap 2000), with more: true when some were left out. unavailable names signals a recording lacks (keys are never recorded); without_events lists picture clips in range that have no recorded events.",
            "inputSchema": with(json!({ "revision": revision["revision"], "start_us": range["start_us"], "end_us": range["end_us"], "limit": { "type": "integer", "minimum": 1, "maximum": 2000 } }), &["start_us", "end_us"]) }),
        json!({ "name": "suggest_camera",
            "description": "Suggested camera_focus commands for a picture clip from its recording's clicks: clicks close in time and place merged into one target, each move starting early enough to arrive by the first click and holding through the narration phrase spoken over it; no overlap with each other or existing moves. Nothing is applied: pass them to apply_edits (in a draft for review). A clip with no recorded clicks gets none and a reason, never invented targets.",
            "inputSchema": with(json!({ "track": { "type": "string" }, "clip": { "type": "string" }, "revision": revision["revision"] }), &["track", "clip"]) }),
        json!({ "name": "get_cast",
            "description": "The cast and script, live or in a draft: speakers (ID, name, assigned voice and its name, delivery), turns in script order (ID, speaker, text, the gap before it and its rendered take on the timeline, if any; outdated means a pronunciation or delivery changed since), the project's pronunciations and delivery, and the voices in the library that can be assigned (ID, name, language; never their samples). Edit with apply_edits set_speaker, add_turn, edit_turn, set_turn_gap and reorder_turn; render lines with generate_turns. In a dubbed cut, dub gives the language and what is left (untranslated lines, speakers without a voice for it), and each turn has original_text and translated; a line is translated once edit_turn changes its words, and only then can it be generated.",
            "inputSchema": with(json!({ "revision": revision["revision"], "draft": { "type": "string" } }), &[]) }),
        json!({ "name": "check_edit",
            "description": "Check the live edit for problems: gaps of silence or black, missing media, narration running past its scene, music cut with no fade, shots that flash past and captions too fast to read. Each finding has check, severity (error: export would fail; warning: worth a look), scene, start_us, end_us, a message and the measurement with its limit. Nothing is changed or fixed. Pass draft to check a draft instead of live work.",
            "inputSchema": with(json!({ "revision": revision["revision"], "draft": { "type": "string" } }), &[]) }),
    ]
}

/// Runs an inspection tool, or returns `None` when `name` is not one.
pub fn call(
    name: &str,
    arguments: &Value,
    session: &Session,
    view: &View,
) -> Option<Result<Value, ToolError>> {
    let run = || -> Result<Value, ToolError> {
        pin(arguments, session)?;
        let project = session.project();
        let mut answer = match name {
            "get_project" => project_json(project),
            "list_media" => json!({ "media": project.assets.iter().map(|a| json!({
                "id": a.id, "name": a.name, "kind": a.kind, "duration_us": a.duration_us,
            })).collect::<Vec<_>>() }),
            "get_selection" => selection(project, view),
            "get_timeline" => {
                let start = micros(arguments, "start_us")?;
                let end = micros(arguments, "end_us")?;
                let tracks = track_filter(project, arguments)?;
                timeline(project, start, end, tracks.as_deref())?
            }
            "check_edit" => {
                let findings = crate::store::check_edit(session.dir(), shown(arguments, session)?);
                let errors = findings
                    .iter()
                    .filter(|f| f.severity == cueframe_core::issues::Severity::Error)
                    .count();
                json!({
                    "errors": errors,
                    "warnings": findings.len() - errors,
                    "export_blocked": errors > 0,
                    "findings": findings,
                })
            }
            "get_capture_events" => capture_events(project, session.dir(), arguments)?,
            "suggest_camera" => suggest_camera(project, session.dir(), arguments)?,
            "get_camera" => camera_json(shown(arguments, session)?),
            "get_cast" => cast_json(shown(arguments, session)?, &view.voices),
            "get_captions" => {
                let (cues, stale) = project.captions();
                let mut answer = json!({ "cues": cues, "stale_corrections": stale });
                match arguments["format"].as_str() {
                    Some("srt") => answer["text"] = json!(cueframe_core::captions::srt(&cues)),
                    Some("vtt") => answer["text"] = json!(cueframe_core::captions::vtt(&cues)),
                    Some(other) => {
                        return Err(ToolError(format!(
                            "No caption format {other}; use srt or vtt."
                        )));
                    }
                    None => {}
                }
                answer
            }
            "get_scene" => {
                let id = uuid(arguments, "scene")?;
                let scene = project.scene(id).map_err(|_| {
                    ToolError(format!("No scene {id}. get_project lists the scene IDs."))
                })?;
                let mut answer = timeline(project, scene.start_us, scene.end_us, None)?;
                answer["scene"] = scene_json(scene);
                answer["fit"] = match project.plan_fit(id) {
                    Ok(plan) => json!(plan),
                    Err(why) => json!({ "refused": why.to_string() }),
                };
                answer
            }
            _ => unreachable!("only inspection tools reach here"),
        };
        answer["revision"] = json!(session.revision());
        Ok(answer)
    };
    matches!(
        name,
        "get_project"
            | "list_media"
            | "get_selection"
            | "get_timeline"
            | "get_scene"
            | "get_captions"
            | "get_camera"
            | "get_capture_events"
            | "suggest_camera"
            | "get_cast"
            | "check_edit"
    )
    .then(run)
}

fn pin(arguments: &Value, session: &Session) -> Result<(), ToolError> {
    match arguments.get("revision").and_then(Value::as_u64) {
        Some(asked) if asked != session.revision() => Err(ToolError(format!(
            "The project is at revision {} now, not {asked}. Read it again.",
            session.revision()
        ))),
        _ => Ok(()),
    }
}

pub(super) fn uuid(arguments: &Value, key: &str) -> Result<Uuid, ToolError> {
    arguments[key]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| ToolError(format!("Pass {key} as an ID string.")))
}

fn micros(arguments: &Value, key: &str) -> Result<Micros, ToolError> {
    arguments[key]
        .as_u64()
        .ok_or_else(|| ToolError(format!("Pass {key} in microseconds.")))
}

fn track_filter(project: &Project, arguments: &Value) -> Result<Option<Vec<Uuid>>, ToolError> {
    let Some(ids) = arguments.get("tracks").and_then(Value::as_array) else {
        return Ok(None);
    };
    ids.iter()
        .map(|id| {
            let id = id
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| ToolError("Track IDs are strings.".into()))?;
            project.track(id).map_err(|_| {
                ToolError(format!("No track {id}. get_project lists the track IDs."))
            })?;
            Ok(id)
        })
        .collect::<Result<_, _>>()
        .map(Some)
}

/// Speakers, turns and assignable voices. Voices are named only: their samples stay in the
/// engine's library and are never listed.
fn cast_json(project: &Project, voices: &[crate::engine::Profile]) -> Value {
    let voice_name = |id: &Option<String>| {
        id.as_ref()
            .and_then(|id| voices.iter().find(|v| &v.id == id))
            .map(|v| v.name.clone())
    };
    let speakers: Vec<Value> = project
        .cast
        .iter()
        .map(|s| {
            json!({
                "id": s.id, "name": s.name, "voice_id": s.voice_id,
                "voice_name": voice_name(&s.voice_id), "delivery": s.delivery,
            })
        })
        .collect();
    let turns: Vec<Value> = project
        .turns
        .iter()
        .map(|turn| {
            let take = project.turn_clip(turn.id).map(|(track, clip)| {
                json!({
                    "track": track, "clip": clip.id, "start_us": clip.start_us, "end_us": clip.end_us(),
                    "outdated": project.outdated(clip),
                })
            });
            let mut line = json!({
                "id": turn.id, "speaker_id": turn.speaker_id, "text": turn.performance.plain_text(),
                "performance": turn.performance, "gap_us": project.turn_gap(turn.id), "take": take,
            });
            if let Some(original) = &turn.original {
                line["original_text"] = json!(original.plain_text());
                line["translated"] = json!(!turn.is_untranslated());
            }
            line
        })
        .collect();
    let library: Vec<Value> = voices
        .iter()
        .map(|v| json!({ "id": v.id, "name": v.name, "language": v.language }))
        .collect();
    let mut answer = json!({
        "speakers": speakers, "turns": turns, "voices": library,
        "pronunciations": project.pronunciations, "delivery": project.delivery,
    });
    if let Some(language) = &project.dub {
        let known: Vec<(&str, &str)> = voices
            .iter()
            .map(|v| (v.id.as_str(), v.language.as_str()))
            .collect();
        answer["dub"] = json!({ "language": language, "gaps": project.dub_gaps(&known) });
    }
    answer
}

fn project_json(project: &Project) -> Value {
    json!({
        "id": project.id,
        "title": project.title,
        "duration_us": project.duration_us(),
        "aspect": project.aspect,
        "canvas": project.aspect.canvas(),
        "dub": project.dub,
        "tracks": project.tracks.iter().map(track_json).collect::<Vec<_>>(),
        "scenes": project.scenes.iter().map(scene_json).collect::<Vec<_>>(),
        "cast": project.cast.iter().map(|s| json!({ "id": s.id, "name": s.name })).collect::<Vec<_>>(),
        "turns": project.turns.len(),
    })
}

fn track_json(track: &Track) -> Value {
    json!({
        "id": track.id, "name": track.name, "kind": track.kind, "muted": track.muted,
        "gain_db": track.gain_db, "de_ess":track.de_ess, "voice_cleanup":track.voice_cleanup, "tone":track.active_tone(), "effects":track.effects, "speaker_id": track.speaker_id, "clips": track.clips.len(),
        "automation_controls": track.parameters().iter().map(|parameter| {
            let mut control = json!(parameter.control());
            control["level"] = json!(track.baseline(*parameter));
            control
        }).collect::<Vec<_>>(),
    })
}

fn scene_json(scene: &Scene) -> Value {
    json!({ "id": scene.id, "name": scene.name, "start_us": scene.start_us, "end_us": scene.end_us })
}

fn clip_json(project: &Project, track: &Track, clip: &Clip) -> Value {
    json!({
        "id": clip.id,
        "track": track.id,
        "asset_id": clip.asset_id,
        "asset_name": project.asset(clip.asset_id).map(|a| a.name.as_str()),
        "start_us": clip.start_us,
        "end_us": clip.end_us(),
        "source_in_us": clip.source_in_us,
        "speed": clip.speed,
        "picture": (!clip.picture.is_default()).then_some(clip.picture),
        "gain_db": clip.gain_db,
        "automation":clip.automation, "curves":clip.curves, "automation_bypassed": clip.bypassed,
        "crossfade_in": clip.join,
        "fade_in_us": clip.fade_in_us,
        "fade_out_us": clip.fade_out_us,
        "link": clip.link,
        "speaker_id": clip.speaker_id,
        "words": clip.performance.as_ref().map(|p| p.plain_text().chars().take(500).collect::<String>()),
    })
}

fn camera_json(project: &Project) -> Value {
    let clips: Vec<Value> = project
        .tracks
        .iter()
        .filter(|t| t.kind == cueframe_core::TrackKind::Video)
        .flat_map(|track| track.clips.iter().map(move |clip| (track, clip)))
        .filter(|(_, clip)| !clip.camera.is_empty() || !clip.masks.is_empty())
        .map(|(track, clip)| {
            let at = |source| clip.timeline_at(source).min(clip.end_us());
            json!({
                "track": track.id,
                "clip": clip.id,
                "start_us": clip.start_us,
                "end_us": clip.end_us(),
                "moves": clip.camera.iter().map(|item| json!({
                    "start_us": at(item.start_us),
                    "arrive_us": at(item.arrive_us),
                    "leave_us": at(item.leave_us),
                    "end_us": at(item.end_us),
                    "focus": item.focus,
                    "zoom": item.zoom,
                    "dim": item.dim,
                    "motion": item.motion,
                })).collect::<Vec<_>>(),
                "hidden": clip.masks.iter().map(|mask| json!({
                    "start_us": at(mask.start_us),
                    "end_us": at(mask.end_us),
                    "keys": mask.keys.iter().map(|key| json!({
                        "at_us": at(key.at_us), "area": key.area,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "clips": clips })
}

fn selection(project: &Project, view: &View) -> Value {
    let selected = view.selected.and_then(|at| {
        let track = project.track(at.track).ok()?;
        Some((track, track.clips.iter().find(|c| c.id == at.clip)?))
    });
    let anchor = selected.map_or(view.playhead_us, |(_, clip)| clip.start_us);
    json!({
        "playhead_us": view.playhead_us,
        "clip": selected.map(|(track, clip)| clip_json(project, track, clip)),
        "scene": project.scene_at(anchor).map(scene_json),
    })
}

/// Camera moves suggested from a picture clip's recorded clicks, unapplied, or why there are none.
fn suggest_camera(
    project: &Project,
    dir: &std::path::Path,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let (track, clip) = (uuid(arguments, "track")?, uuid(arguments, "clip")?);
    let asset = project
        .track(track)
        .ok()
        .and_then(|t| t.clips.iter().find(|c| c.id == clip))
        .and_then(|c| project.asset(c.asset_id))
        .ok_or_else(|| ToolError(format!("No clip {clip} on track {track}.")))?;
    Ok(
        match crate::store::capture_events(dir, asset).map_err(ToolError)? {
            None => {
                json!({ "suggestions": [], "reason": "This clip was not captured with click data; add camera_focus by hand." })
            }
            Some(events) => {
                let found = project
                    .suggest_camera(track, clip, &events)
                    .map_err(|e| ToolError(e.to_string()))?;
                let reason = found.is_empty().then_some("No clicks show in this clip.");
                json!({ "suggestions": found, "reason": reason })
            }
        },
    )
}

/// Recorded pointer and click events under picture clips in a range, mapped onto the timeline
/// and canvas.
fn capture_events(
    project: &Project,
    dir: &std::path::Path,
    arguments: &Value,
) -> Result<Value, ToolError> {
    let (start, end) = (
        arguments["start_us"].as_u64().unwrap_or(0),
        arguments["end_us"].as_u64().unwrap_or(0),
    );
    if end <= start || end - start > MAX_RANGE_US {
        return Err(ToolError(
            "Ask for a range that ends after it starts and spans at most 30 minutes.".into(),
        ));
    }
    let cap = cueframe_core::capture::MAX_EVENTS;
    let mut left = arguments["limit"]
        .as_u64()
        .map_or(cap, |l| usize::try_from(l).unwrap_or(cap).clamp(1, cap));
    let canvas = project.aspect.canvas();
    let (mut clips, mut without, mut more) = (Vec::new(), Vec::new(), false);
    let pictures = project
        .tracks
        .iter()
        .filter(|t| t.kind == cueframe_core::TrackKind::Video)
        .flat_map(|t| t.clips.iter().map(move |c| (t.id, c)))
        .filter(|(_, c)| c.start_us < end && c.end_us() > start);
    for (track, clip) in pictures {
        let events = match project.asset(clip.asset_id) {
            Some(asset) => crate::store::capture_events(dir, asset).map_err(ToolError)?,
            None => None,
        };
        let Some(events) = events else {
            without.push(json!({ "track": track, "clip": clip.id }));
            continue;
        };
        if left == 0 {
            more = true;
            continue;
        }
        let (found, cut) = events.on_timeline(clip, canvas, start, end, left);
        left -= found.len();
        more |= cut;
        clips.push(json!({
            "track": track,
            "clip": clip.id,
            "unavailable": events.unavailable,
            "events": found,
        }));
    }
    Ok(json!({ "clips": clips, "without_events": without, "more": more }))
}

fn timeline(
    project: &Project,
    start: Micros,
    end: Micros,
    tracks: Option<&[Uuid]>,
) -> Result<Value, ToolError> {
    if end <= start || end - start > MAX_RANGE_US {
        return Err(ToolError(
            "Ask for a range that ends after it starts and spans at most 30 minutes.".into(),
        ));
    }
    let mut clips = Vec::new();
    let mut truncated = false;
    for track in &project.tracks {
        if tracks.is_some_and(|only| !only.contains(&track.id)) {
            continue;
        }
        for clip in track
            .clips
            .iter()
            .filter(|c| c.start_us < end && c.end_us() > start)
        {
            if clips.len() == MAX_CLIPS {
                truncated = true;
                break;
            }
            clips.push(clip_json(project, track, clip));
        }
    }
    Ok(json!({ "start_us": start, "end_us": end, "clips": clips, "truncated": truncated }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Command, Media};

    const S: Micros = 1_000_000;

    #[test]
    fn an_agent_resolves_the_selected_scene_and_its_clips_at_one_revision() {
        let mut project = Project::new("Inspect");
        let narration = project.tracks[1].id;
        let clip = project
            .insert_clip(
                narration,
                Media::Audio,
                Clip::new(Uuid::new_v4(), S, 0, 2 * S),
            )
            .unwrap();
        let scene = project
            .apply(Command::AddScene {
                name: "Intro".into(),
                start_us: 0,
                end_us: 5 * S,
                id: None,
            })
            .unwrap()
            .created[0];
        let mut session = Session::in_memory(project);
        let view = View {
            selected: Some(ClipAt {
                track: narration,
                clip,
            }),
            ..View::default()
        };
        let revision = session.revision();
        let pinned = json!({ "revision": revision });
        let selected = call("get_selection", &pinned, &session, &view)
            .unwrap()
            .ok()
            .unwrap();
        assert_eq!(selected["scene"]["id"], json!(scene));
        let args = json!({ "scene": scene, "revision": revision });
        let clips = call("get_scene", &args, &session, &view)
            .unwrap()
            .ok()
            .unwrap();
        assert_eq!(clips["clips"][0]["id"], json!(clip));
        assert_eq!(clips["revision"], json!(revision));

        session
            .apply(
                None,
                Command::Mute {
                    track: narration,
                    muted: true,
                },
            )
            .ok();
        assert!(call("get_scene", &args, &session, &view).unwrap().is_err());
    }

    #[test]
    fn unknown_ids_explain_themselves_and_paths_stay_private() {
        let mut project = Project::new("Private");
        project
            .add_asset(cueframe_core::Asset {
                id: Uuid::new_v4(),
                name: "Intro".into(),
                kind: cueframe_core::AssetKind::Audio,
                file: "secret-name.wav".into(),
                duration_us: Some(S),
                sound: None,
            })
            .unwrap();
        let session = Session::in_memory(project);
        let view = View::default();
        let missing = json!({ "scene": Uuid::nil() });
        let Err(ToolError(message)) = call("get_scene", &missing, &session, &view).unwrap() else {
            panic!("an unknown scene must fail");
        };
        assert!(message.contains("get_project"), "{message}");
        let media = call("list_media", &json!({}), &session, &view)
            .unwrap()
            .ok()
            .unwrap();
        assert!(!media.to_string().contains("secret-name"));
        let huge = json!({ "start_us": 0, "end_us": 4 * 60 * 60 * S });
        assert!(
            call("get_timeline", &huge, &session, &view)
                .unwrap()
                .is_err()
        );
    }
}
