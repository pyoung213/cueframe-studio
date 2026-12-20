use super::{Agents, ToolError, inspect::uuid};
use crate::{
    engine,
    jobs::Progress,
    mixer::Audio,
    session::{Access, Actor, Session},
    store,
};
use cueframe_core::{
    ClipAt, Command, Direction, Performance, Project, TurnTiming, retake::Sentence,
};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

pub fn tools(handle: &Value) -> Vec<Value> {
    let mut read = handle.clone();
    read["properties"]["draft"] = json!({"type":"string"});
    let mut write = read.clone();
    for name in ["start_us", "end_us"] {
        read["properties"][name] = json!({"type":"integer","minimum":0});
    }
    read["properties"]["scene"] = json!({"type":"string"});
    write["properties"]["word_id"] = json!({"type":"string"});
    write["properties"]["expected_revision"] = json!({"type":"integer"});
    write["properties"]["timing"] = json!({"enum":["keep","ripple"]});
    write["properties"]["performance"] = json!({"type":"object","description":"A replacement sentence with parts, for example [{kind: text, text: Hello, style: {pitch_semitones: 2}}]."});
    write["required"] = json!([
        "handle",
        "draft",
        "word_id",
        "expected_revision",
        "timing",
        "performance"
    ]);
    vec![
        json!({"name":"get_timed_words","description":"Read timed words within a scene or start_us..end_us. Read the draft before a retake. Word IDs expire on edits. Limit 1000 words.","inputSchema":read}),
        json!({"name":"retake_sentence","description":"Generate a replacement for the sentence containing word_id with the original saved voice. Draft only. Keep later clips fixed or ripple the same lane. Poll get_job for unsupported marks and preview range, then render_preview on the draft.","inputSchema":write}),
    ]
}

fn word_id(scope: Uuid, revision: u64, clip: Uuid, index: usize) -> String {
    format!("{scope}/{revision}/{clip}/{index}")
}

pub(super) fn words(args: &Value, session: &Session) -> Result<Value, ToolError> {
    let (scope, revision, project) = if args["draft"].is_null() {
        (session.project().id, session.revision(), session.project())
    } else {
        let id = uuid(args, "draft")?;
        let draft = session
            .draft(id)
            .ok_or_else(|| ToolError("No such draft.".into()))?;
        (id, draft.revision, &draft.project)
    };
    let (start, end) = if args["scene"].is_null() {
        (
            args["start_us"].as_u64().unwrap_or(0),
            args["end_us"].as_u64().unwrap_or(project.duration_us()),
        )
    } else {
        let scene = project
            .scene(uuid(args, "scene")?)
            .map_err(|e| ToolError(e.to_string()))?;
        (scene.start_us, scene.end_us)
    };
    if end <= start {
        return Err(ToolError("Choose a nonempty range.".into()));
    }
    let mut words = Vec::new();
    for lane in &project.tracks {
        for clip in &lane.clips {
            if clip.end_us() <= start || clip.start_us >= end {
                continue;
            }
            let Some(spoken) = project.spoken(clip) else {
                continue;
            };
            for (index, word) in spoken.words.iter().enumerate() {
                if word.end_us <= start || word.start_us >= end {
                    continue;
                }
                if words.len() >= 1000 {
                    return Err(ToolError(
                        "Choose a smaller range (up to 1000 words).".into(),
                    ));
                }
                words.push(json!({"word_id":word_id(scope,revision,clip.id,index),"text":&spoken.text[word.start..word.end],
                    "track":lane.id,"clip":clip.id,"start_us":word.start_us,"end_us":word.end_us,"heard":word.heard,"speaker":clip.speaker_id}));
            }
        }
    }
    words.sort_by_key(|word| word["start_us"].as_u64());
    Ok(json!({"revision":revision,"words":words}))
}

#[derive(Debug)]
pub struct Request {
    pub job: Uuid,
    draft: Uuid,
    revision: u64,
    selection: Sentence,
    performance: Performance,
    direction: Direction,
    voice: String,
    timing: TurnTiming,
    progress: Arc<Progress>,
}

#[derive(Debug, Clone)]
pub struct RenderedSentence {
    draft: Uuid,
    revision: u64,
    selection: Sentence,
    performance: Performance,
    direction: Direction,
    voice: String,
    timing: TurnTiming,
    audio: Vec<u8>,
    unsupported: Vec<String>,
}

impl Request {
    pub async fn render(self) -> Result<Box<RenderedSentence>, String> {
        let profile = engine::profiles()
            .await?
            .into_iter()
            .find(|p| p.id == self.voice)
            .ok_or("Relink the missing voice before retrying.")?;
        if self.progress.canceled() {
            return Err("Canceled.".into());
        }
        self.progress.set(0.1);
        let (audio, unsupported) =
            crate::audition::render(profile, self.direction.sent(&self.performance))
                .await
                .map_err(|error| match error {
                    engine::GenerateError::Failed(error) => error,
                    engine::GenerateError::Missing(model) => {
                        format!("Download {} in Narration first.", model.display_name)
                    }
                })?;
        Ok(Box::new(RenderedSentence {
            draft: self.draft,
            revision: self.revision,
            selection: self.selection,
            performance: self.performance,
            direction: self.direction,
            voice: self.voice,
            timing: self.timing,
            audio,
            unsupported,
        }))
    }
}

fn target(
    project: &Project,
    scope: Uuid,
    revision: u64,
    id: &str,
) -> Result<(Sentence, String), ToolError> {
    let stale = || ToolError("Stale word ID. Read get_timed_words on this draft again.".into());
    let mut parts = id.rsplit('/');
    let index = parts
        .next()
        .and_then(|i| i.parse().ok())
        .ok_or_else(stale)?;
    let clip_id = parts
        .next()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(stale)?;
    if word_id(scope, revision, clip_id, index) != id {
        return Err(stale());
    }
    for lane in &project.tracks {
        if let Some(clip) = lane.clips.iter().find(|c| c.id == clip_id) {
            let selection = project
                .sentence(
                    ClipAt {
                        track: lane.id,
                        clip: clip.id,
                    },
                    index,
                )
                .map_err(|e| ToolError(e.to_string()))?;
            let voice = clip
                .voice_id
                .clone()
                .ok_or_else(|| ToolError("Assign a voice first.".into()))?;
            return Ok((selection, voice));
        }
    }
    Err(stale())
}

impl Agents {
    pub(super) fn retake(&mut self, args: &Value, session: &Session) -> Result<Value, ToolError> {
        session
            .allow(Actor::Agent, Access::Suggest)
            .map_err(|e| ToolError(e.to_string()))?;
        let draft = uuid(args, "draft")?;
        let current = session
            .draft(draft)
            .ok_or_else(|| ToolError("No such draft.".into()))?;
        let revision = current.revision;
        if args["expected_revision"].as_u64() != Some(revision) {
            return Err(ToolError("Draft changed. Read the words again.".into()));
        }
        let (selection, voice) = target(
            &current.project,
            draft,
            revision,
            args["word_id"].as_str().unwrap_or_default(),
        )?;
        let performance: Performance = serde_json::from_value(args["performance"].clone())
            .map_err(|e| ToolError(e.to_string()))?;
        performance
            .validate()
            .map_err(|e| ToolError(e.to_string()))?;
        let timing = match args["timing"].as_str() {
            Some("keep") => TurnTiming::Keep,
            Some("ripple") => TurnTiming::Ripple,
            _ => return Err(ToolError("Choose keep or ripple.".into())),
        };
        let speaker = current
            .project
            .tracks
            .iter()
            .flat_map(|lane| &lane.clips)
            .find(|clip| clip.id == selection.at.clip)
            .and_then(|clip| clip.speaker_id);
        let direction = current.project.direction(&performance, speaker);
        let (job, _) = self
            .jobs
            .start("retake_sentence", None, session.project().id);
        self.retakes.push(Request {
            job: job.id,
            draft,
            revision,
            selection,
            direction,
            performance,
            voice,
            timing,
            progress: job.progress.clone(),
        });
        Ok(job.json())
    }

    pub fn take_retakes(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.retakes)
    }

    pub fn publish_sentence(
        &mut self,
        id: Uuid,
        result: Result<Box<RenderedSentence>, String>,
        session: &mut Session,
        audio: &mut Audio,
    ) {
        let Some(job) = self.jobs.get(id) else { return };
        let outcome=result.and_then(|take|{
            if job.progress.canceled() || job.project!=session.project().id{return Err("Canceled.".into());}
            let (asset,pcm)=store::add_wav(session.dir(),"Sentence",&take.audio)?;
            let path=store::media_path(session.dir(),&asset);
            let media=asset.id;
            let start=take.selection.start_us;
            let end=start+pcm.duration_us();
            let command=Command::RenderSentence{selection:Box::new(take.selection),asset:Box::new(asset),script:take.performance,direction:take.direction,voice:take.voice,timing:take.timing};
            session.edit_draft(Actor::Agent,take.draft,Some(take.revision),vec![command]).map_err(|e|{let _=std::fs::remove_file(path);e.to_string()})?;
            audio.insert(media,Arc::new(pcm));
            Ok(json!({"draft":take.draft,"draft_revision":take.revision+1,"start_us":start,"end_us":end,"unsupported":take.unsupported}))
        });
        self.jobs.finish(id, outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Recording;
    use cueframe_core::{
        Clip, Media,
        align::{Alignment, Heard, align},
    };

    fn timed_session() -> Session {
        let dir = std::env::temp_dir().join(format!("cueframe-retake-{}", Uuid::new_v4()));
        let mut project = Project::new("Session");
        let wav = Recording {
            samples: vec![0.2; 24000],
            rate: 24000,
        }
        .wav_bytes()
        .unwrap();
        let (asset, _) = store::add_wav(&dir, "Source", &wav).unwrap();
        let id = asset.id;
        project.add_asset(asset).unwrap();
        let mut clip = Clip::new(id, 0, 0, 1_000_000);
        clip.voice_id = Some("profile".into());
        clip.performance = Some(Performance::from_text("Hello."));
        project
            .insert_clip(project.tracks[1].id, Media::Audio, clip)
            .unwrap();
        let words = align(
            "Hello.",
            &[Heard {
                word: "Hello".into(),
                start_us: 0,
                end_us: 900_000,
            }],
        );
        project
            .set_alignment(
                id,
                Alignment {
                    text: "Hello.".into(),
                    words,
                    fingerprint: "sample".into(),
                },
            )
            .unwrap();
        Session::new(dir, project)
    }

    #[test]
    fn retake_is_scoped_to_a_draft_and_the_preview_reads_its_real_wav() {
        let mut session = timed_session();
        let before = session.project().clone();
        let draft = session.fork_draft(Actor::Agent).unwrap();
        let mut agents = Agents::default();
        let mut audio = Audio::new();
        let read = words(
            &json!({"draft":draft,"start_us":0,"end_us":500_000}),
            &session,
        )
        .unwrap();
        let mut args = json!({"draft":draft,"expected_revision":1,"word_id":read["words"][0]["word_id"],"timing":"keep","performance":Performance::from_text("Hi.")});
        session.set_access(Access::Review);
        assert!(agents.retake(&args, &session).is_err());
        session.set_access(Access::Suggest);
        agents.retake(&args, &session).unwrap();
        let request = agents.take_retakes().pop().unwrap();
        let result = RenderedSentence {
            draft,
            revision: 1,
            selection: request.selection,
            performance: request.performance,
            direction: request.direction,
            voice: request.voice,
            timing: request.timing,
            audio: Recording {
                samples: vec![0.1; 12000],
                rate: 24000,
            }
            .wav_bytes()
            .unwrap(),
            unsupported: vec!["laugh".into()],
        };
        agents.publish_sentence(request.job, Ok(Box::new(result)), &mut session, &mut audio);
        assert_eq!(
            agents.jobs.get(request.job).unwrap().json()["result"]["unsupported"][0],
            "laugh"
        );
        assert_eq!(session.project(), &before);
        assert_eq!(session.draft(draft).unwrap().project.duration_us(), 500_000);
        args["expected_revision"] = json!(2);
        assert!(agents.retake(&args, &session).is_err());
        let preview = json!({"draft":draft,"format":"wav","start_us":0,"end_us":500_000});
        agents
            .job_tool(
                "render_preview",
                &preview,
                &session,
                &super::super::View::default(),
            )
            .unwrap()
            .unwrap();
        let start = agents.take_starts().pop().unwrap();
        let path = start.staging.clone();
        start
            .run(
                session.project(),
                session.dir(),
                &std::collections::HashMap::new(),
                &audio,
            )
            .unwrap();
        let decoded = crate::media::decode(&path).unwrap();
        assert_eq!(decoded.duration_us(), 500_000);
        assert!(decoded.peaks.iter().any(|peak| *peak > 0.001));
        std::fs::remove_dir_all(session.dir()).unwrap();
    }
}
