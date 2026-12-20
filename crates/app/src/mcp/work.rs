//! Job tools: start an export or a preview, check on it, fetch what it made, list jobs and cancel
//! one. Jobs belong to the open project, not to a connection, so a client that reconnects can pick
//! up where it left off. Files only ever go to the project's exports folder (final exports, which
//! need Edit) or its preview cache; no tool takes a destination.

use super::{Agents, ToolError, inspect::uuid};
use crate::jobs::Progress;
use crate::session::{Access, Actor, Session};
use crate::store;
use cueframe_core::{Micros, Project, TrackKind, TurnTiming};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

/// Work the UI thread should start after answering.
pub struct Start {
    pub job: Uuid,
    pub progress: Arc<Progress>,
    /// Where the worker writes: a hidden staging file for exports, the preview itself otherwise.
    pub staging: PathBuf,
    pub work: Work,
}

impl Start {
    /// Does the work, off the UI thread. `live` is the timeline as the job starts.
    pub fn run(
        self,
        live: &Project,
        dir: &std::path::Path,
        videos: &std::collections::HashMap<Uuid, Arc<crate::video::VideoInfo>>,
        audio: &crate::mixer::Audio,
    ) -> Result<Output, String> {
        let file = match self.work {
            Work::Analyze(project, range, solo) => {
                let frames =
                    crate::mixer::mix_frames(&project, audio, solo, range, &self.progress)?;
                let report = cueframe_audio::analysis::analyze(&frames, crate::media::RATE);
                return Ok(Output::Report(report_json(&report, range.0)));
            }
            Work::Look(project, range, settings) => {
                let found = crate::visual::analyze(
                    &project,
                    dir,
                    videos,
                    range,
                    &settings,
                    &self.progress,
                )?;
                return Ok(Output::Report(json!({
                    "start_us": range.0, "end_us": range.1, "observations": found,
                })));
            }
            Work::Suggest(project) => {
                let found = crate::cuts::suggest(&project, dir, videos, audio, &self.progress)?;
                let removed: Micros = found.iter().map(|s| s.end_us - s.start_us).sum();
                return Ok(Output::Report(json!({
                    "suggestions": found,
                    "removed_us": removed,
                    "commands": Project::cut_commands(&found),
                })));
            }
            Work::Speak {
                revision,
                draft,
                timing,
                lines,
            } => {
                return Ok(Output::Takes {
                    revision,
                    draft,
                    timing,
                    takes: speak(lines, &self.progress),
                });
            }
            Work::Audio | Work::Video => {
                let mut choices = crate::plan::Choices::usual(live);
                choices.format = if matches!(self.work, Work::Audio) {
                    crate::plan::Format::Sound
                } else {
                    crate::plan::Format::Video
                };
                if live.caption_style.burn_in {
                    choices.captions = crate::plan::Captions::Burned;
                }
                crate::plan::Plan::new(live, dir, (videos, audio), choices, None)
                    .write(&self.staging, &self.progress)
            }
            Work::Preview(project, preview) => crate::render::preview_range(
                &project,
                dir,
                (videos, audio),
                &preview,
                &self.staging,
                &self.progress,
            ),
        };
        file.map(|()| Output::File(self.staging))
    }
}

/// What a finished job made.
#[derive(Clone, Debug)]
pub enum Output {
    File(PathBuf),
    Report(Value),
    /// Spoken lines as WAV, or why each failed, for the UI thread to place.
    Takes {
        revision: u64,
        draft: Option<Uuid>,
        timing: TurnTiming,
        takes: Vec<(Uuid, Spoken)>,
    },
}

/// A line's WAV and what its voice could not perform, or why it failed.
pub type Spoken = Result<(Vec<u8>, Vec<String>), String>;

/// One script line to speak with the voice its speaker has.
pub struct Line {
    pub turn: Uuid,
    pub voice: crate::engine::Profile,
    /// The line as the engine gets it, with the project's direction.
    pub performance: cueframe_core::Performance,
}

/// Speaks each line in script order through the voice engine, stopping early when canceled.
fn speak(lines: Vec<Line>, progress: &Progress) -> Vec<(Uuid, Spoken)> {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        let reason = "The voice engine is not running in this process.";
        return lines
            .into_iter()
            .map(|line| (line.turn, Err(reason.to_owned())))
            .collect();
    };
    let count = lines.len().max(1) as f64;
    let mut takes = Vec::new();
    for (done, line) in lines.into_iter().enumerate() {
        if progress.canceled() {
            break;
        }
        let spoken = runtime.block_on(async {
            let left_out =
                crate::engine::unsupported(line.voice.clone(), line.performance.clone()).await?;
            let id = crate::engine::generate(line.voice, line.performance)
                .await
                .map_err(|error| match error {
                    crate::engine::GenerateError::Failed(reason) => reason,
                    crate::engine::GenerateError::Missing(_) => {
                        "The speech model is not downloaded yet; generate a line in Studio first."
                            .to_owned()
                    }
                })?;
            Ok((crate::engine::wait_audio(id).await?, left_out))
        });
        takes.push((line.turn, spoken));
        progress.set((done + 1) as f64 / count);
    }
    takes
}

/// Puts spoken lines on their speakers' lanes, live or in a draft, each as its own
/// `render_turn` edit, and reports what was placed and what failed. Returns the decoded sound
/// of every placed take for the mixer.
fn place_takes(
    session: &mut Session,
    draft: Option<Uuid>,
    timing: TurnTiming,
    takes: Vec<(Uuid, Spoken)>,
) -> (Value, Vec<(Uuid, Arc<crate::media::Pcm>)>) {
    let (mut placed, mut failed, mut decoded) = (Vec::new(), Vec::new(), Vec::new());
    for (turn, spoken) in takes {
        let stored = spoken.and_then(|(bytes, left_out)| {
            Ok((store::add_wav(session.dir(), "Dialogue", &bytes)?, left_out))
        });
        let ((asset, pcm), left_out) = match stored {
            Ok(stored) => stored,
            Err(reason) => {
                failed.push(json!({ "turn": turn, "reason": reason }));
                continue;
            }
        };
        let file = store::media_path(session.dir(), &asset);
        let id = asset.id;
        let command = cueframe_core::Command::RenderTurn {
            turn,
            asset,
            start_us: None,
            timing,
        };
        let applied = match draft {
            Some(draft) => session.edit_draft(Actor::Agent, draft, None, vec![command]),
            None => session.apply_batch(Actor::Agent, None, vec![command]),
        };
        let project = draft.map_or(Some(session.project()), |d| {
            session.draft(d).map(|d| &d.project)
        });
        match (applied, project.and_then(|p| p.turn_clip(turn))) {
            (Ok(_), Some((track, clip))) => {
                placed.push(json!({
                    "turn": turn, "track": track, "clip": clip.id,
                    "start_us": clip.start_us, "end_us": clip.end_us(),
                    "unsupported": left_out,
                }));
                decoded.push((id, Arc::new(pcm)));
            }
            (result, _) => {
                let _ = std::fs::remove_file(file);
                let reason = result
                    .err()
                    .map_or("The take was not placed.".into(), |e| e.to_string());
                failed.push(json!({ "turn": turn, "reason": reason }));
            }
        }
    }
    let revision = match draft {
        Some(d) => session.draft(d).map(|d| d.revision),
        None => Some(session.revision()),
    };
    (
        json!({ "placed": placed, "failed": failed, "draft": draft, "revision": revision }),
        decoded,
    )
}

/// A sound report with times on the timeline rather than from the start of the range.
pub fn report_json(report: &cueframe_audio::analysis::Report, from_us: Micros) -> Value {
    let shift = |spans: &[cueframe_audio::analysis::Span]| -> Vec<Value> {
        spans
            .iter()
            .map(|s| json!({ "start_us": s.start_us + from_us, "end_us": s.end_us + from_us }))
            .collect()
    };
    json!({
        "start_us": from_us,
        "end_us": from_us + report.duration_us,
        "integrated_lufs": report.integrated_lufs,
        "peak_dbfs": report.peak_dbfs,
        "clipping": shift(&report.clipping),
        "pauses": shift(&report.pauses),
    })
}

pub enum Work {
    /// The live mix as WAV, published to exports.
    Audio,
    /// The live timeline as `WebM`, published to exports.
    Video,
    /// A range of the live timeline or of a draft, as of when it was asked for.
    Preview(Box<Project>, crate::render::Preview),
    /// Sound measurements of a range of the live timeline or a draft, one track or the mix.
    Analyze(Box<Project>, (Micros, Micros), Option<Uuid>),
    /// Picture observations over a range of the live timeline or a draft.
    Look(Box<Project>, (Micros, Micros), crate::visual::Settings),
    /// Cuts worth making in the live timeline or a draft.
    Suggest(Box<Project>),
    /// Script lines to speak and place, live or in a draft.
    Speak {
        revision: u64,
        draft: Option<Uuid>,
        timing: TurnTiming,
        lines: Vec<Line>,
    },
}

/// The most a client can fetch in one answer.
const FETCH_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_CONTEXT_US: Micros = 10_000_000;
const MAX_PREVIEW_US: Micros = 120_000_000;

pub fn tools(handle: &Value) -> Vec<Value> {
    let with = |properties: Value, required: &[&str]| {
        let mut schema = handle.clone();
        for (key, value) in properties.as_object().into_iter().flatten() {
            schema["properties"][key] = value.clone();
        }
        let mut needed = vec![json!("handle")];
        needed.extend(required.iter().map(|r| json!(r)));
        schema["required"] = json!(needed);
        schema
    };
    let job = json!({ "job": { "type": "string" } });
    vec![
        json!({ "name": "export_audio",
            "description": "Render the live mix to a WAV in the project's exports folder as a job. Needs Edit. Pass a key you choose: starting again with the same key returns the same job instead of rendering twice.",
            "inputSchema": with(json!({ "key": { "type": "string", "maxLength": 100 } }), &[]) }),
        json!({ "name": "export_video",
            "description": "Render the live timeline to a WebM (VP9 video, Opus sound) in the project's exports folder as a job. Needs Edit. Destinations can't be chosen. Pass a key you choose to make starting twice return the same job.",
            "inputSchema": with(json!({ "key": { "type": "string", "maxLength": 100 } }), &[]) }),
        json!({ "name": "generate_turns",
            "description": "Speak script lines with their speakers' voices and place each take on its speaker's lane, as a job: in a draft (Suggest is enough) or live (needs Edit). turns lists turn IDs from get_cast; a line that already has a take gets the new one in its place, so passing one turn retries that line. A first take goes right after the latest earlier line. timing keep (the default) leaves later lines where they are; ripple moves them by the change in length. Needs the voice engine and an assigned library voice for every speaker. The project's pronunciations and delivery apply (get_cast lists them). get_job reports each placed take (turn, track, clip, start_us, end_us, and unsupported: what its voice could not perform) and each failure with its reason.",
            "inputSchema": with(json!({
                "turns": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 50 },
                "draft": { "type": "string" },
                "timing": { "type": "string", "enum": ["keep", "ripple"] }
            }), &["turns"]) }),
        json!({ "name": "render_preview",
            "description": "Render a short, low-resolution preview of a range as a job, from the live timeline or a draft, into the project's preview cache (never exports). Review is enough. format is video (WebM) or wav; track isolates one audio track's sound; context_us (at most 10 s) is added on both sides and clamped to the project; width is 64–960 pixels; the range may be at most 120 s.",
            "inputSchema": with(json!({
                "start_us": { "type": "integer", "minimum": 0 },
                "end_us": { "type": "integer", "minimum": 0 },
                "context_us": { "type": "integer", "minimum": 0 },
                "draft": { "type": "string" },
                "track": { "type": "string" },
                "format": { "type": "string", "enum": ["video", "wav"] },
                "width": { "type": "integer", "minimum": 64, "maximum": 960 }
            }), &["start_us", "end_us"]) }),
        json!({ "name": "analyze_audio",
            "description": "Measure the sound of the mix or one track over a scene, a range or the whole timeline, live or in a draft, as a job: integrated loudness (LUFS), sample peak (dBFS), clipped stretches and pauses of at least 300 ms, with timeline times. Review is enough.",
            "inputSchema": with(json!({
                "scene": { "type": "string" },
                "start_us": { "type": "integer", "minimum": 0 },
                "end_us": { "type": "integer", "minimum": 0 },
                "draft": { "type": "string" },
                "track": { "type": "string" }
            }), &[]) }),
        json!({ "name": "analyze_video",
            "description": "Find stretches where the picture does not change (loading screens, holds) and abrupt changes (cuts) over a scene, a range or the whole timeline, live or in a draft, as a job. Each observation has times, a 0–1 confidence and whether it is a still picture, which may be an intentional hold. Gaps are skipped. Nothing is changed. Review is enough. Sensitivity: interval_us between samples (at least 50 ms), still_below and cut_above as mean change from 0 to 1, min_static_us.",
            "inputSchema": with(json!({
                "scene": { "type": "string" },
                "start_us": { "type": "integer", "minimum": 0 },
                "end_us": { "type": "integer", "minimum": 0 },
                "draft": { "type": "string" },
                "interval_us": { "type": "integer", "minimum": 50000 },
                "still_below": { "type": "number", "minimum": 0, "maximum": 1 },
                "cut_above": { "type": "number", "minimum": 0, "maximum": 1 },
                "min_static_us": { "type": "integer", "minimum": 0 }
            }), &[]) }),
        json!({ "name": "suggest_cuts",
            "description": "Find long silent pauses and loading screens worth cutting in the live timeline or a draft, as a job. Each suggestion has its range, reason (pause or loading), the silent stretch it sits in and a description; cuts keep 0.25 s padding, spare spoken words, deliberate stills and moments where the picture changes. The result's commands ripple-delete every suggestion as one batch, latest first: send the ones you want to apply_edits in a draft for the person to accept. Nothing is changed. Review is enough.",
            "inputSchema": with(json!({ "draft": { "type": "string" } }), &[]) }),
        json!({ "name": "export_captions",
            "description": "Write the live timeline's captions as SubRip (srt) or WebVTT (vtt) into the project's exports folder. Needs Edit. Destinations can't be chosen.",
            "inputSchema": with(json!({ "format": { "type": "string", "enum": ["srt", "vtt"] } }), &["format"]) }),
        json!({ "name": "fetch_render",
            "description": "The file a finished export or preview job made, base64-encoded with its type and size. Up to 8 MiB; render a smaller preview for longer ranges.",
            "inputSchema": with(job.clone(), &["job"]) }),
        json!({ "name": "get_job", "description": "A job's state (running, done, failed, canceled), progress from 0 to 1, and its result or error.",
            "inputSchema": with(job.clone(), &["job"]) }),
        json!({ "name": "list_jobs", "description": "Jobs started for the open project, finished ones included.",
            "inputSchema": with(json!({}), &[]) }),
        json!({ "name": "cancel_job", "description": "Stop a running job. Nothing it was making is kept. Needs Suggest.",
            "inputSchema": with(job, &["job"]) }),
    ]
}

impl Agents {
    /// Runs a job tool, or returns `None` when `name` is not one.
    pub(super) fn job_tool(
        &mut self,
        name: &str,
        arguments: &Value,
        session: &Session,
        view: &super::View,
    ) -> Option<Result<Value, ToolError>> {
        let project = session.project().id;
        if matches!(name, "export_audio" | "export_video" | "render_preview")
            && ["path", "destination", "output", "file", "folder"]
                .iter()
                .any(|key| arguments.get(*key).is_some())
        {
            return Some(Err(ToolError(
                "Exports go to the project's exports folder and previews to its cache; a destination can't be chosen.".into(),
            )));
        }
        Some(match name {
            "export_audio" | "export_video" => (|| {
                session
                    .allow(Actor::Agent, Access::Edit)
                    .map_err(|e| ToolError(e.to_string()))?;
                let key = arguments["key"]
                    .as_str()
                    .map(|k| k.chars().take(100).collect());
                let (kind, extension, work) = if name == "export_video" {
                    ("export_video", "webm", Work::Video)
                } else {
                    ("export_audio", "wav", Work::Audio)
                };
                let (job, new) = self.jobs.start(kind, key, project);
                let answer = job.json();
                if new {
                    let staging = store::exports_dir(session.dir())
                        .join(format!(".{}.{extension}.part", job.id.simple()));
                    self.starts.push(Start {
                        job: job.id,
                        progress: job.progress.clone(),
                        staging,
                        work,
                    });
                }
                Ok(answer)
            })(),
            "render_preview" => self.render_preview(arguments, session),
            "generate_turns" => self.generate_turns(arguments, session, &view.voices),
            "export_captions" => export_captions(arguments, session),
            "analyze_audio" => self.analyze_audio(arguments, session),
            "analyze_video" => self.analyze_video(arguments, session),
            "suggest_cuts" => (|| {
                session
                    .allow(Actor::Agent, Access::Review)
                    .map_err(|e| ToolError(e.to_string()))?;
                let snapshot = snapshot(arguments, session)?;
                let (job, _) = self.jobs.start("suggest_cuts", None, session.project().id);
                let answer = job.json();
                self.starts.push(Start {
                    job: job.id,
                    progress: job.progress.clone(),
                    staging: PathBuf::new(),
                    work: Work::Suggest(Box::new(snapshot)),
                });
                Ok(answer)
            })(),
            "fetch_render" => uuid(arguments, "job").and_then(|id| fetch(&self.jobs, id, session)),
            "get_job" => uuid(arguments, "job").and_then(|id| {
                self.jobs
                    .get(id)
                    .filter(|job| job.project == project)
                    .map(crate::jobs::Job::json)
                    .ok_or_else(|| {
                        ToolError(format!("No job {id}. list_jobs shows this project's jobs."))
                    })
            }),
            "list_jobs" => Ok(json!({ "jobs": self.jobs.list(project) })),
            "cancel_job" => (|| {
                session
                    .allow(Actor::Agent, Access::Suggest)
                    .map_err(|e| ToolError(e.to_string()))?;
                let id = uuid(arguments, "job")?;
                self.jobs
                    .cancel(id)
                    .filter(|job| job.project == project)
                    .map(crate::jobs::Job::json)
                    .ok_or_else(|| {
                        ToolError(format!("No job {id}. list_jobs shows this project's jobs."))
                    })
            })(),
            _ => return None,
        })
    }

    fn analyze_audio(&mut self, arguments: &Value, session: &Session) -> Result<Value, ToolError> {
        session
            .allow(Actor::Agent, Access::Review)
            .map_err(|e| ToolError(e.to_string()))?;
        let snapshot = snapshot(arguments, session)?;
        let (start, end) = range_of(arguments, &snapshot)?;
        let solo = sound_track(arguments, &snapshot)?;
        let (job, _) = self.jobs.start("analyze_audio", None, session.project().id);
        let answer = job.json();
        self.starts.push(Start {
            job: job.id,
            progress: job.progress.clone(),
            staging: PathBuf::new(),
            work: Work::Analyze(Box::new(snapshot), (start, end), solo),
        });
        Ok(answer)
    }

    fn analyze_video(&mut self, arguments: &Value, session: &Session) -> Result<Value, ToolError> {
        session
            .allow(Actor::Agent, Access::Review)
            .map_err(|e| ToolError(e.to_string()))?;
        let snapshot = snapshot(arguments, session)?;
        let range = range_of(arguments, &snapshot)?;
        let mut settings = crate::visual::Settings::default();
        if let Some(interval) = arguments["interval_us"].as_u64() {
            settings.interval_us = interval.max(50_000);
        }
        let fraction = |key: &str| arguments[key].as_f64().map(|v| v.clamp(0.0, 1.0) as f32);
        settings.still_below = fraction("still_below").unwrap_or(settings.still_below);
        settings.cut_above = fraction("cut_above").unwrap_or(settings.cut_above);
        settings.min_static_us = arguments["min_static_us"]
            .as_u64()
            .unwrap_or(settings.min_static_us);
        let (job, _) = self.jobs.start("analyze_video", None, session.project().id);
        let answer = job.json();
        self.starts.push(Start {
            job: job.id,
            progress: job.progress.clone(),
            staging: PathBuf::new(),
            work: Work::Look(Box::new(snapshot), range, settings),
        });
        Ok(answer)
    }

    /// Queues script lines to speak; the UI thread runs the job and places what comes back.
    fn generate_turns(
        &mut self,
        arguments: &Value,
        session: &Session,
        voices: &[crate::engine::Profile],
    ) -> Result<Value, ToolError> {
        let draft = match arguments["draft"].as_str() {
            Some(_) => Some(uuid(arguments, "draft")?),
            None => None,
        };
        session
            .allow(
                Actor::Agent,
                if draft.is_some() {
                    Access::Suggest
                } else {
                    Access::Edit
                },
            )
            .map_err(|e| ToolError(e.to_string()))?;
        let target = super::inspect::shown(arguments, session)?;
        let timing = match arguments["timing"].as_str() {
            None | Some("keep") => TurnTiming::Keep,
            Some("ripple") => TurnTiming::Ripple,
            Some(other) => {
                return Err(ToolError(format!("timing is keep or ripple, not {other}.")));
            }
        };
        let asked: Vec<Uuid> = arguments["turns"]
            .as_array()
            .filter(|list| (1..=50).contains(&list.len()))
            .ok_or_else(|| ToolError("Pass turns as 1 to 50 turn IDs.".into()))?
            .iter()
            .map(|id| {
                id.as_str()
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .ok_or_else(|| ToolError(format!("{id} is not a turn ID.")))
            })
            .collect::<Result<_, _>>()?;
        let mut lines = Vec::new();
        // Script order, each line once.
        for turn in target.turns.iter().filter(|t| asked.contains(&t.id)) {
            if turn.is_untranslated() {
                return Err(ToolError(format!(
                    "Turn {} still has its original words; translate it with edit_turn first. Its original take stays until then.",
                    turn.id
                )));
            }
            let speaker = target
                .cast
                .iter()
                .find(|s| s.id == turn.speaker_id)
                .ok_or_else(|| ToolError(format!("Turn {} has no speaker.", turn.id)))?;
            let voice = speaker
                .voice_id
                .as_ref()
                .ok_or_else(|| ToolError(format!("Assign a voice to {} first.", speaker.name)))?;
            let voice = voices.iter().find(|v| &v.id == voice).ok_or_else(|| {
                ToolError(format!(
                    "{}'s voice is not in the voice library, or the voice engine is not ready.",
                    speaker.name
                ))
            })?;
            lines.push(Line {
                turn: turn.id,
                voice: voice.clone(),
                performance: target
                    .direction(&turn.performance, Some(turn.speaker_id))
                    .sent(&turn.performance),
            });
        }
        if let Some(missing) = asked
            .iter()
            .find(|id| !target.turns.iter().any(|t| t.id == **id))
        {
            return Err(ToolError(format!(
                "No turn {missing}. get_cast lists the turns."
            )));
        }
        let (job, _) = self
            .jobs
            .start("generate_turns", None, session.project().id);
        let answer = job.json();
        self.starts.push(Start {
            job: job.id,
            progress: job.progress.clone(),
            staging: PathBuf::new(),
            work: Work::Speak {
                revision: draft
                    .and_then(|id| session.draft(id))
                    .map_or_else(|| session.revision(), |d| d.revision),
                draft,
                timing,
                lines,
            },
        });
        Ok(answer)
    }

    fn render_preview(&mut self, arguments: &Value, session: &Session) -> Result<Value, ToolError> {
        session
            .allow(Actor::Agent, Access::Review)
            .map_err(|e| ToolError(e.to_string()))?;
        let number = |key: &str| arguments[key].as_u64();
        let (Some(start), Some(end)) = (number("start_us"), number("end_us")) else {
            return Err(ToolError("Give start_us and end_us.".into()));
        };
        if end <= start || end - start > MAX_PREVIEW_US {
            return Err(ToolError(
                "end_us must come after start_us, at most 120 s later.".into(),
            ));
        }
        let context_us = number("context_us").unwrap_or(0).min(MAX_CONTEXT_US);
        let width = (number("width").unwrap_or(480).clamp(64, 960) as u32) & !1;
        let snapshot = snapshot(arguments, session)?;
        let canvas = snapshot.aspect.canvas();
        let height = ((width * canvas.1 / canvas.0) & !1).max(2);
        let solo = sound_track(arguments, &snapshot)?;
        let picture = arguments["format"].as_str() != Some("wav");
        let (job, _) = self
            .jobs
            .start("render_preview", None, session.project().id);
        let answer = job.json();
        let file = format!(
            "{}.{}",
            job.id.simple(),
            if picture { "webm" } else { "wav" }
        );
        self.starts.push(Start {
            job: job.id,
            progress: job.progress.clone(),
            staging: crate::render::previews_dir(session.dir()).join(file),
            work: Work::Preview(
                Box::new(snapshot),
                crate::render::Preview {
                    range: (start, end),
                    context_us,
                    size: (width, height),
                    solo,
                    picture,
                },
            ),
        });
        Ok(answer)
    }

    /// Publishes a finished job's file, unless it was canceled, agents lost Edit access or
    /// another project was opened meanwhile; otherwise its staging file is removed. Previews stay
    /// in the preview cache and need no Edit access.
    /// Finishes a job with what it made. Spoken lines are placed here, on the UI thread; their
    /// decoded sound comes back for the mixer.
    pub fn publish(
        &mut self,
        id: Uuid,
        rendered: Result<Output, String>,
        session: &mut Session,
    ) -> Vec<(Uuid, Arc<crate::media::Pcm>)> {
        let Some(job) = self.jobs.get(id) else {
            return Vec::new();
        };
        let current = job.project == session.project().id;
        let rendered = match rendered {
            Ok(Output::Report(report)) => {
                self.jobs.finish(id, Ok(report));
                return Vec::new();
            }
            Ok(Output::Takes {
                revision,
                draft,
                timing,
                takes,
            }) => {
                if job.progress.canceled() || !current {
                    self.jobs
                        .finish(id, Err("Canceled; no takes were placed.".into()));
                    return Vec::new();
                }
                let current_revision = match draft {
                    Some(id) => session.draft(id).map(|d| d.revision),
                    None => Some(session.revision()),
                };
                if current_revision != Some(revision) {
                    self.jobs.finish(id,Err("The script or timeline changed during generation. Read it again and retry.".into()));
                    return Vec::new();
                }
                let (report, decoded) = place_takes(session, draft, timing, takes);
                self.jobs.finish(id, Ok(report));
                return decoded;
            }
            Ok(Output::File(path)) => Ok(path),
            Err(error) => Err(error),
        };
        if job.kind == "render_preview" {
            let outcome = rendered.and_then(|path| {
                if job.progress.canceled() || !current {
                    let _ = std::fs::remove_file(&path);
                    return Err("Canceled.".to_owned());
                }
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                Ok(json!({ "file": format!("cache/previews/{name}") }))
            });
            self.jobs.finish(id, outcome);
            return Vec::new();
        }
        let extension = if job.kind == "export_video" {
            "webm"
        } else {
            "wav"
        };
        let outcome = rendered.and_then(|staging| {
            let checked = if job.progress.canceled() {
                Err("Canceled.".to_owned())
            } else if !current {
                Err("Another project was opened before the job finished.".to_owned())
            } else {
                session
                    .allow(Actor::Agent, Access::Edit)
                    .map_err(|e| e.to_string())
            };
            let name = format!(
                "{}-{}.{extension}",
                session.project().title.replace(['/', '\\', ':'], "-"),
                &id.simple().to_string()[..8]
            );
            let published = checked.and_then(|()| {
                std::fs::rename(&staging, store::exports_dir(session.dir()).join(&name))
                    .map_err(|e| format!("Could not save the export: {e}"))
            });
            if published.is_err() {
                let _ = std::fs::remove_file(&staging);
            }
            published.map(|()| json!({ "file": format!("exports/{name}") }))
        });
        self.jobs.finish(id, outcome);
        Vec::new()
    }

    /// Jobs answered tools asked for, for the UI thread to start.
    pub fn take_starts(&mut self) -> Vec<Start> {
        std::mem::take(&mut self.starts)
    }

    pub fn jobs(&self) -> &crate::jobs::Jobs {
        &self.jobs
    }

    pub fn jobs_mut(&mut self) -> &mut crate::jobs::Jobs {
        &mut self.jobs
    }
}

/// Writes the live captions into exports/, through a staging file.
fn export_captions(arguments: &Value, session: &Session) -> Result<Value, ToolError> {
    session
        .allow(Actor::Agent, Access::Edit)
        .map_err(|e| ToolError(e.to_string()))?;
    let (cues, _) = session.project().captions();
    let (extension, body) = match arguments["format"].as_str() {
        Some("srt") => ("srt", cueframe_core::captions::srt(&cues)),
        Some("vtt") => ("vtt", cueframe_core::captions::vtt(&cues)),
        _ => return Err(ToolError("Pass format srt or vtt.".into())),
    };
    if cues.is_empty() {
        return Err(ToolError(
            "There are no captions yet: time the words of the narration or recordings first."
                .into(),
        ));
    }
    let name = format!(
        "{}-captions-{}.{extension}",
        session.project().title.replace(['/', '\\', ':'], "-"),
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let dir = store::exports_dir(session.dir());
    let staging = dir.join(format!(".{name}.part"));
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&staging, body))
        .and_then(|()| std::fs::rename(&staging, dir.join(&name)))
        .map_err(|e| {
            let _ = std::fs::remove_file(&staging);
            ToolError(format!("Could not save the captions: {e}"))
        })?;
    Ok(json!({ "file": format!("exports/{name}"), "cues": cues.len() }))
}

/// The live project, or the draft the arguments name, as it is now.
fn snapshot(arguments: &Value, session: &Session) -> Result<Project, ToolError> {
    match arguments["draft"].as_str() {
        Some(_) => {
            let id = uuid(arguments, "draft")?;
            session
                .draft(id)
                .map(|draft| draft.project.clone())
                .ok_or_else(|| ToolError(format!("No draft {id}.")))
        }
        None => Ok(session.project().clone()),
    }
}

/// The scene, range or whole timeline the arguments name, clamped to the project.
fn range_of(arguments: &Value, project: &Project) -> Result<(Micros, Micros), ToolError> {
    let (start, end) = if arguments["scene"].is_string() {
        let id = uuid(arguments, "scene")?;
        let scene = project
            .scene(id)
            .map_err(|_| ToolError(format!("No scene {id}.")))?;
        (scene.start_us, scene.end_us)
    } else {
        let end = project.duration_us();
        (
            arguments["start_us"].as_u64().unwrap_or(0).min(end),
            arguments["end_us"].as_u64().unwrap_or(end).min(end),
        )
    };
    if end <= start {
        return Err(ToolError(
            "There is nothing to look at in that range.".into(),
        ));
    }
    Ok((start, end))
}

/// The sound track the arguments isolate, if any.
fn sound_track(arguments: &Value, project: &Project) -> Result<Option<Uuid>, ToolError> {
    if arguments["track"].as_str().is_none() {
        return Ok(None);
    }
    let id = uuid(arguments, "track")?;
    let track = project
        .track(id)
        .map_err(|_| ToolError(format!("No track {id}.")))?;
    if track.kind == TrackKind::Video {
        return Err(ToolError("Choose a sound track, not a Video track.".into()));
    }
    Ok(Some(id))
}

/// Reads the file a finished job made, from inside the project only.
fn fetch(jobs: &crate::jobs::Jobs, id: Uuid, session: &Session) -> Result<Value, ToolError> {
    let job = jobs
        .get(id)
        .filter(|job| job.project == session.project().id)
        .ok_or_else(|| ToolError(format!("No job {id}. list_jobs shows this project's jobs.")))?;
    let answer = job.json();
    if let Some(error) = answer["error"].as_str() {
        return Err(ToolError(format!("That job failed: {error}")));
    }
    let file = answer["result"]["file"]
        .as_str()
        .filter(|file| {
            (file.starts_with("exports/") || file.starts_with("cache/previews/"))
                && !file.contains("..")
        })
        .ok_or_else(|| ToolError("That job has no finished file.".into()))?;
    let path = session.dir().join(file);
    let size = std::fs::metadata(&path)
        .map_err(|_| ToolError("That file is gone.".into()))?
        .len();
    if size > FETCH_LIMIT {
        return Err(ToolError(format!(
            "{file} is {size} bytes, over the 8 MiB limit. Render a shorter or smaller preview."
        )));
    }
    let bytes = std::fs::read(&path).map_err(|e| ToolError(e.to_string()))?;
    let mime = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("webm"))
    {
        "video/webm"
    } else {
        "audio/wav"
    };
    Ok(json!({ "file": file, "mime": mime, "size": size, "base64": base64(&bytes) }))
}

/// Standard base64 with padding.
pub(super) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }
}
