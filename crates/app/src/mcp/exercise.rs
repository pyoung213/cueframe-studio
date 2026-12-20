//! The agent rough-cut exercise: one client works a small recording end to end through the same
//! MCP messages an outside agent sends. The recording is `fixtures/video/rough-cut.mp4`, made
//! with `FFmpeg` test sources (one second each of red, green and blue under a 440 Hz tone), so
//! it is ours to ship. Run it alone with `cargo test -p cueframe-studio rough_cut`.

use super::*;
use crate::session::Access;
use cueframe_core::Project;
use std::sync::Arc;

const S: u64 = 1_000_000;

struct Client {
    agents: Agents,
    session: Session,
    view: View,
    handle: Value,
    dir: std::path::PathBuf,
    audio: crate::mixer::Audio,
}

impl Client {
    /// Sends one tool call and returns its structured answer, or the error text when it failed.
    fn tool(&mut self, name: &str, extra: Value) -> Result<Value, String> {
        let mut arguments = json!({ "handle": self.handle });
        for (key, value) in extra.as_object().into_iter().flatten() {
            arguments[key] = value.clone();
        }
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": name, "arguments": arguments } });
        let answer = self
            .agents
            .respond(1, &message, &mut self.session, &self.view)
            .unwrap()["result"]
            .clone();
        if answer["isError"] == json!(true) {
            Err(answer["content"][0]["text"]
                .as_str()
                .unwrap_or("")
                .to_owned())
        } else {
            Ok(answer["structuredContent"].clone())
        }
    }

    fn ok(&mut self, name: &str, extra: Value) -> Value {
        self.tool(name, extra)
            .unwrap_or_else(|e| panic!("{name} failed: {e}"))
    }

    /// Runs queued jobs the way the editor does, then reads the job back, done or failed.
    fn settle(&mut self, job: &Value) -> Value {
        for start in self.agents.take_starts() {
            let id = start.job;
            // The voice engine is a separate process; stand in for it with tones whose length
            // follows the line, so a retry with other words gives a take of another length.
            if let work::Work::Speak {
                revision,
                draft,
                timing,
                lines,
            } = start.work
            {
                let takes = lines
                    .iter()
                    .map(|line| {
                        (
                            line.turn,
                            Ok((tone_wav(line.performance.plain_text().len()), vec![])),
                        )
                    })
                    .collect();
                let done = Ok(work::Output::Takes {
                    revision,
                    draft,
                    timing,
                    takes,
                });
                let spoken = self.agents.publish(id, done, &mut self.session);
                self.audio.extend(spoken);
                continue;
            }
            let done = start.run(
                self.session.project(),
                &self.dir,
                &self.view.videos,
                &self.audio,
            );
            let spoken = self.agents.publish(id, done, &mut self.session);
            self.audio.extend(spoken);
        }
        self.ok("get_job", json!({ "job": job }))
    }

    fn finish(&mut self, job: &Value) -> Value {
        let done = self.settle(job);
        assert_eq!(done["state"], "done", "{done}");
        done
    }

    /// The colour hash of the live frame at each time.
    fn hashes(&mut self, times: &[u64]) -> Vec<String> {
        let revision = self.session.revision();
        let frames = self.ok(
            "get_frames",
            json!({ "revision": revision, "times_us": times, "width": 64 }),
        );
        frames["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["hash"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// A 440 Hz tone as WAV bytes, a tenth of a second per character.
fn tone_wav(characters: usize) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: crate::media::RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    let samples = characters as u32 * crate::media::RATE / 10;
    for n in 0..samples {
        let phase = n as f32 * 440.0 * std::f32::consts::TAU / crate::media::RATE as f32;
        writer.write_sample((phase.sin() * 8000.0) as i16).unwrap();
    }
    writer.finalize().unwrap();
    bytes.into_inner()
}

/// A project with `fixtures/video/rough-cut.mp4` placed as linked picture and sound, and a
/// connected client.
fn rough_cut() -> Client {
    with_fixture("rough-cut.mp4")
}

/// A project with one fixture from `fixtures/video` placed at the start, and a connected client.
fn with_fixture(name: &str) -> Client {
    let dir = std::env::temp_dir().join(format!("cueframe-exercise-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/video")
        .join(name);
    let mut project = Project::new("Rough cut");
    let mut audio = crate::mixer::Audio::new();
    let mut videos = HashMap::new();
    let mut picture = None;
    for (asset, pcm) in crate::store::import(&dir, &fixture).unwrap() {
        if asset.kind == cueframe_core::AssetKind::Video {
            picture = Some(asset.id);
            videos.insert(
                asset.id,
                Arc::new(crate::video::probe(&dir.join("media").join(&asset.file)).unwrap()),
            );
        }
        if let Some(pcm) = pcm {
            audio.insert(asset.id, Arc::new(pcm));
        }
        project.add_asset(asset).unwrap();
    }
    project.place_footage(picture.unwrap(), 0).unwrap();
    let mut client = Client {
        agents: Agents::default(),
        session: Session::new(dir.clone(), project),
        view: View {
            videos,
            ..View::default()
        },
        handle: Value::Null,
        dir: dir.clone(),
        audio,
    };
    client.handle = client.ok("connect", json!({}))["handle"].clone();
    client
}

#[test]
#[allow(clippy::too_many_lines)]
fn an_agent_makes_a_rough_cut_end_to_end_with_one_step_undo() {
    let mut client = rough_cut();
    let dir = client.dir.clone();

    // Inspect: the project, the timeline and what the frames look like.
    let project = client.ok("get_project", json!({}));
    assert_eq!(project["duration_us"], json!(3 * S));
    let tracks = project["tracks"].as_array().unwrap();
    let video_track = tracks.iter().find(|t| t["kind"] == "video").unwrap()["id"].clone();
    let timeline = client.ok("get_timeline", json!({ "start_us": 0, "end_us": 3 * S }));
    let clips = timeline["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2, "picture and its linked sound");
    let clip = clips.iter().find(|c| c["track"] == video_track).unwrap()["id"].clone();
    let [red, green, blue]: [String; 3] = client
        .hashes(&[S / 2, 3 * S / 2, 5 * S / 2])
        .try_into()
        .unwrap();
    assert!(red != green && green != blue);

    // Split into three scenes and reorder them in a draft the person reviews.
    let created = client.ok("create_draft", json!({}));
    let (draft, first) = (created["draft"].clone(), created["draft_revision"].clone());
    let (middle, last) = (Uuid::new_v4(), Uuid::new_v4());
    let (intro, main, outro) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let edits = json!([
        { "command": "split", "track": video_track, "clip": clip, "at_us": S, "right": middle },
        { "command": "split", "track": video_track, "clip": middle, "at_us": 2 * S, "right": last },
        { "command": "add_scene", "name": "Red", "start_us": 0, "end_us": S, "id": intro },
        { "command": "add_scene", "name": "Green", "start_us": S, "end_us": 2 * S, "id": main },
        { "command": "add_scene", "name": "Blue", "start_us": 2 * S, "end_us": 3 * S, "id": outro },
        { "command": "move_scene", "scene": main, "index": 0 },
    ]);
    let live_before = client.session.revision();
    let applied = client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": first, "commands": edits }),
    );
    let draft_revision = applied["draft_revision"].as_u64().unwrap();
    assert_eq!(
        client.session.revision(),
        live_before,
        "a draft leaves live work alone"
    );

    // Preview the reordered draft: a real WebM of its first two seconds.
    let preview = client.ok(
        "render_preview",
        json!({ "draft": draft, "start_us": 0, "end_us": 2 * S, "width": 64 }),
    );
    client.finish(&preview["job"]);
    let fetched = client.ok("fetch_render", json!({ "job": preview["job"] }));
    assert!(fetched["base64"].as_str().unwrap().starts_with("GkXfo"));

    // Revise: a stale batch conflicts and changes nothing; the right revision goes through.
    let rename = json!([{ "command": "rename_scene", "scene": main, "name": "Green first" }]);
    let stale = client.tool(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": draft_revision - 1, "commands": rename }),
    );
    assert!(stale.is_err(), "a stale revision must conflict");
    let drafted = client.ok("get_draft", json!({ "draft": draft }));
    assert_eq!(
        drafted["draft_revision"],
        json!(draft_revision),
        "{drafted}"
    );
    // The draft says what it changes, by scene: split footage keeps its media, nothing removed.
    let kinds: Vec<&str> = drafted["changes"]["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|s| s["changes"].as_array().unwrap())
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"trimmed"), "{drafted}");
    assert!(!kinds.contains(&"removed"), "{drafted}");
    assert_eq!(drafted["changes"]["scenes"].as_array().unwrap().len(), 3);
    client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": draft_revision, "commands": rename }),
    );

    // Accept: promoting needs Edit and becomes one live change the editor redraws from.
    client.session.set_access(Access::Suggest);
    assert!(
        client
            .tool("promote_draft", json!({ "draft": draft }))
            .is_err()
    );
    client.session.set_access(Access::Edit);
    client.ok("promote_draft", json!({ "draft": draft }));
    assert_eq!(client.session.revision(), live_before + 1, "one live step");
    let names: Vec<_> = client
        .session
        .project()
        .scenes
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(names, ["Green first", "Red", "Blue"]);
    assert_eq!(
        client.hashes(&[S / 2, 3 * S / 2, 5 * S / 2]),
        [green.clone(), red.clone(), blue.clone()]
    );
    let sound_clips = client
        .session
        .project()
        .tracks
        .iter()
        .find(|t| t.name == cueframe_core::FOOTAGE_SOUND)
        .unwrap()
        .clips
        .len();
    assert_eq!(
        sound_clips, 3,
        "the linked sound was split and moved with the picture"
    );

    // Export the accepted cut.
    let export = client.ok("export_video", json!({ "key": "rough-cut" }));
    let done = client.finish(&export["job"]);
    let file = done["result"]["file"].as_str().unwrap().to_owned();
    let exported = crate::video::probe(&dir.join(&file)).unwrap();
    assert!(
        exported.duration_us.abs_diff(3 * S) < 100_000,
        "{exported:?}"
    );

    // One undo puts the whole accepted change back, and a stale live edit is refused.
    let stale_live = client.tool(
        "apply_edits",
        json!({ "expected_revision": live_before, "commands": rename }),
    );
    assert!(stale_live.is_err());
    client.ok("undo", json!({}));
    assert_eq!(client.session.project().scenes, vec![]);
    assert_eq!(
        client.hashes(&[S / 2, 3 * S / 2, 5 * S / 2]),
        [red, green, blue]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// The workflow in docs/Agent-workflow.md: inspect, propose, check, revise, render, present.
#[test]
#[allow(clippy::too_many_lines)]
fn an_agent_checks_its_own_draft_revises_it_and_presents_it() {
    let mut client = rough_cut();
    let found = |answer: &Value, key: &str| answer[key].as_array().unwrap().clone();

    // Inspect sound and picture: a steady tone, and cuts where red turns green and green blue.
    let job = client.ok("analyze_audio", json!({}))["job"].clone();
    let sound = client.finish(&job)["result"].clone();
    assert!(sound["integrated_lufs"].as_f64().is_some(), "{sound}");
    assert_eq!(found(&sound, "pauses"), Vec::<Value>::new());
    let job = client.ok("analyze_video", json!({}))["job"].clone();
    let picture = client.finish(&job)["result"].clone();
    let cuts: Vec<u64> = found(&picture, "observations")
        .iter()
        .filter(|o| o["kind"] == "cut")
        .map(|o| o["end_us"].as_u64().unwrap())
        .collect();
    assert_eq!(cuts.len(), 2, "{picture}");

    // Propose: lift the green second. The check finds the hole it leaves.
    let draft = client.ok("create_draft", json!({}));
    let id = draft["draft"].clone();
    let lift = json!([{ "command": "lift_range", "start_us": S, "end_us": 2 * S }]);
    let applied = client.ok(
        "apply_edits",
        json!({ "draft": id, "expected_revision": draft["draft_revision"], "commands": lift }),
    );
    let first = applied["proposal"].clone();
    let checked = client.ok("check_edit", json!({ "draft": id }));
    let gaps: Vec<&Value> = checked["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "gap")
        .collect();
    assert_eq!(gaps.len(), 1, "{checked}");
    assert_eq!(gaps[0]["start_us"], json!(S));
    assert_eq!(
        checked["export_blocked"],
        json!(false),
        "a gap is a warning"
    );

    // Revise: drop the lift and close the gap with a ripple instead.
    client.ok(
        "decide_proposal",
        json!({ "draft": id, "proposal": first, "decision": "reject" }),
    );
    let revision = client.ok("get_draft", json!({ "draft": id }))["draft_revision"].clone();
    let ripple = json!([{ "command": "ripple_delete", "start_us": S, "end_us": 2 * S }]);
    let applied = client.ok(
        "apply_edits",
        json!({ "draft": id, "expected_revision": revision, "commands": ripple }),
    );
    let second = applied["proposal"].clone();
    let checked = client.ok("check_edit", json!({ "draft": id }));
    assert_eq!(checked["findings"], json!([]), "{checked}");

    // Render the result and look at it: red then blue, two seconds, the file is real.
    let job = client.ok(
        "render_preview",
        json!({ "draft": id, "start_us": 0, "end_us": 2 * S, "width": 64 }),
    )["job"]
        .clone();
    client.finish(&job);
    let fetched = client.ok("fetch_render", json!({ "job": job }));
    assert!(fetched["base64"].as_str().unwrap().starts_with("GkXfo"));
    let job = client.ok("analyze_video", json!({ "draft": id }))["job"].clone();
    let picture = client.finish(&job)["result"].clone();
    assert_eq!(
        picture["end_us"],
        json!(2 * S),
        "the cut is a second shorter"
    );

    // Present: the draft waits for the person with its summary; live work is untouched.
    let presented = client.ok("get_draft", json!({ "draft": id }));
    assert_eq!(presented["can_promote"], json!(true));
    assert_eq!(presented["changes"]["duration_delta_us"], json!(-1_000_000));
    let statuses: Vec<Value> = found(&presented, "proposals")
        .iter()
        .map(|p| json!([p["proposal"], p["status"]]))
        .collect();
    assert_eq!(
        statuses,
        vec![json!([first, "rejected"]), json!([second, "pending"])]
    );
    assert_eq!(client.session.project().duration_us(), 3 * S);

    // A failed check keeps the draft to inspect and never claims a render.
    let media = client.dir.join("media");
    for entry in std::fs::read_dir(&media).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "mp4") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let checked = client.ok("check_edit", json!({ "draft": id }));
    assert_eq!(checked["export_blocked"], json!(true), "{checked}");
    let job = client.ok(
        "render_preview",
        json!({ "draft": id, "start_us": 0, "end_us": 2 * S, "width": 64 }),
    )["job"]
        .clone();
    let failed = client.settle(&job);
    assert_eq!(failed["state"], "failed", "{failed}");
    assert!(client.tool("fetch_render", json!({ "job": job })).is_err());
    assert_eq!(
        client.ok("get_draft", json!({ "draft": id }))["draft"],
        id,
        "the draft is still there to inspect"
    );
    std::fs::remove_dir_all(&client.dir).unwrap();
}

/// Writes the rough-cut fixture as a project Studio opens next, for running
/// `scripts/agent_workflow.py` against a real Studio (see docs/Agent-workflow.md):
/// `CUEFRAME_PROJECTS=<folder> cargo test -p cueframe-studio demo_project -- --ignored`.
#[test]
#[ignore = "writes a project for the manual agent workflow"]
fn demo_project() {
    assert!(
        std::env::var_os("CUEFRAME_PROJECTS").is_some(),
        "set CUEFRAME_PROJECTS to the folder Studio will open"
    );
    let (dir, mut project) = crate::store::create("Agent demo").unwrap();
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/rough-cut.mp4");
    let mut picture = None;
    for (asset, _) in crate::store::import(&dir, &fixture).unwrap() {
        if asset.kind == cueframe_core::AssetKind::Video {
            picture = Some(asset.id);
        }
        project.add_asset(asset).unwrap();
    }
    project.place_footage(picture.unwrap(), 0).unwrap();
    crate::store::save(&dir, &project).unwrap();
    println!("{}", dir.display());
}

/// Suggested cuts over a silent screen recording: busy cells, a 2.5 s grey loading screen, then
/// colour bars. Only the loading screen is suggested; accepting it is one undoable edit.
#[test]
fn an_agent_suggests_cutting_a_loading_screen_and_the_cut_undoes_in_one_step() {
    let mut client = with_fixture("static-and-cut.mp4");
    assert_eq!(client.session.project().duration_us(), 5 * S);
    let job = client.ok("suggest_cuts", json!({}))["job"].clone();
    let found = client.finish(&job)["result"].clone();
    let suggestions = found["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 1, "{found}");
    let cut = &suggestions[0];
    assert_eq!(cut["reason"], "loading");
    // Inside the grey 1.5–4 s, padded away from the busy cells and the bars.
    let (start, end) = (
        cut["start_us"].as_u64().unwrap(),
        cut["end_us"].as_u64().unwrap(),
    );
    assert!((3 * S / 2 + 150_000..=2 * S).contains(&start), "{cut}");
    assert!((7 * S / 2..=4 * S - 150_000).contains(&end), "{cut}");
    assert_eq!(found["removed_us"], json!(end - start));
    assert_eq!(
        client.session.project().duration_us(),
        5 * S,
        "suggesting changes nothing"
    );

    // The person accepts the agent's draft of it: live loses exactly that much, undo restores.
    let draft = client.ok("create_draft", json!({}));
    client.ok(
        "apply_edits",
        json!({ "draft": draft["draft"], "expected_revision": draft["draft_revision"],
                "commands": found["commands"] }),
    );
    let id: Uuid = draft["draft"].as_str().unwrap().parse().unwrap();
    let person = crate::session::Actor::Person;
    client.session.promote_draft(person, id).unwrap();
    assert_eq!(
        client.session.project().duration_us(),
        5 * S - (end - start)
    );
    assert_eq!(client.session.undo(person), Ok(true));
    assert_eq!(client.session.project().duration_us(), 5 * S);
    std::fs::remove_dir_all(&client.dir).unwrap();
}

#[test]
fn recorded_clicks_follow_trims_and_say_what_is_missing() {
    let mut client = rough_cut();
    let project = client.session.project().clone();
    let video = project
        .tracks
        .iter()
        .find(|t| t.kind == cueframe_core::TrackKind::Video)
        .unwrap();
    let (track, clip) = (video.id, video.clips[0].id);
    let asset = project.asset(video.clips[0].asset_id).unwrap().clone();
    let range = json!({ "start_us": 0, "end_us": 3 * S });

    // A clip without events says so rather than inventing any.
    let none = client.ok("get_capture_events", range.clone());
    let nothing = client.ok("suggest_camera", json!({ "track": track, "clip": clip }));
    assert_eq!(nothing["suggestions"], json!([]));
    assert!(nothing["reason"].as_str().unwrap().contains("by hand"));
    assert_eq!(none["clips"], json!([]));
    assert_eq!(none["without_events"][0]["clip"], json!(clip));

    let events = std::env::temp_dir().join(format!("events-{}.json", Uuid::new_v4()));
    std::fs::write(
        &events,
        json!({
            "version": 1, "frame": [320, 180], "unavailable": ["keys"],
            "cursor": [{ "t_us": 500_000, "x": 0.5, "y": 0.5 }],
            "clicks": [{ "t_us": 2_000_000, "x": 0.25, "y": 0.75 }],
        })
        .to_string(),
    )
    .unwrap();
    crate::store::attach_events(&client.dir, &asset, &events).unwrap();
    std::fs::remove_file(events).unwrap();

    // The person trims the first second off: the click at source 2 s now plays at 1 s.
    let trim = cueframe_core::Command::RippleDelete {
        start_us: 0,
        end_us: S,
        tracks: None,
    };
    client
        .session
        .apply_batch(crate::session::Actor::Person, None, vec![trim])
        .unwrap();
    let found = client.ok("get_capture_events", range);
    let listed = &found["clips"][0];
    assert_eq!(listed["unavailable"], json!(["keys"]));
    let only = listed["events"].as_array().unwrap();
    assert_eq!(only.len(), 1, "the cursor sample was trimmed away");
    assert_eq!(only[0]["kind"], "click");
    assert_eq!(only[0]["at_us"], json!(S));
    assert_eq!(only[0]["source"], json!([0.25, 0.75]));
    assert_eq!(found["more"], false);
    assert_eq!(listed["track"], json!(track));

    let backwards = client.tool("get_capture_events", json!({ "start_us": S, "end_us": 0 }));
    assert!(backwards.is_err());

    // The click becomes a suggested move the agent can apply; it is not applied by asking.
    let asked = client.ok(
        "suggest_camera",
        json!({ "track": track, "clip": listed["clip"] }),
    );
    let suggestions = asked["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0]["command"]["command"], "camera_focus");
    assert_eq!(suggestions[0]["clicks"], 1);
    assert!(
        client
            .session
            .project()
            .tracks
            .iter()
            .all(|t| t.clips.iter().all(|c| c.camera.is_empty()))
    );
}

fn cast_revision(client: &mut Client, draft: &Value) -> u64 {
    let id = draft.as_str().and_then(|id| Uuid::parse_str(id).ok());
    client.session.draft(id.unwrap()).unwrap().revision
}

#[test]
#[allow(clippy::too_many_lines)]
fn an_agent_builds_a_two_speaker_exchange_in_a_draft_and_retries_one_line() {
    use cueframe_core::{Command, Performance, Speaker};
    let mut client = rough_cut();
    let voice = |id: &str, name: &str| crate::engine::Profile {
        id: id.to_owned(),
        name: name.to_owned(),
        language: "en".to_owned(),
        preset_voice_id: None,
        voice_type: "cloned".to_owned(),
    };
    client.view.voices = vec![voice("v-ana", "Ana"), voice("v-ben", "Ben")];

    let created = client.ok("create_draft", json!({}));
    let (draft, first) = (created["draft"].clone(), created["draft_revision"].clone());
    let (ana, ben) = (
        Speaker::new("Ana".into(), Some("v-ana".into())),
        Speaker::new("Ben".into(), Some("v-ben".into())),
    );
    let (hello, reply) = (Uuid::new_v4(), Uuid::new_v4());
    let line = |speaker: &Speaker, text: &str, id| Command::AddTurn {
        speaker_id: speaker.id,
        performance: Performance::from_text(text),
        id: Some(id),
    };

    // A voice the library does not have is refused before anything changes.
    let mut stranger = ana.clone();
    stranger.voice_id = Some("v-nobody".into());
    let refused = client.tool(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": first,
            "commands": [Command::SetSpeaker { speaker: stranger }] }),
    );
    assert!(refused.unwrap_err().contains("voice"));

    let edits = json!([
        Command::SetSpeaker {
            speaker: ana.clone()
        },
        Command::SetSpeaker {
            speaker: ben.clone()
        },
        line(&ana, "Hello there.", hello),
        line(&ben, "Hi!", reply),
    ]);
    let applied = client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": first, "commands": edits }),
    );
    assert!(applied["draft_revision"].as_u64().is_some());

    // The cast shows the script and the voices by name, never their samples.
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(cast["turns"].as_array().unwrap().len(), 2);
    assert_eq!(cast["turns"][0]["text"], "Hello there.");
    assert_eq!(cast["speakers"][1]["voice_name"], "Ben");
    let text = cast.to_string();
    assert!(!text.contains("sample") && !text.contains("path"), "{text}");

    // Speak both lines into the draft: each on its speaker's lane, the reply after the hello.
    let live_before = client.session.revision();
    let job = client.ok(
        "generate_turns",
        json!({ "draft": draft, "turns": [hello, reply] }),
    )["job"]
        .clone();
    let done = client.finish(&job)["result"].clone();
    assert_eq!(done["placed"].as_array().unwrap().len(), 2, "{done}");
    assert_eq!(
        client.session.revision(),
        live_before,
        "live work is untouched"
    );
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    let take = |cast: &Value, n: usize| cast["turns"][n]["take"].clone();
    let (first_take, reply_take) = (take(&cast, 0), take(&cast, 1));
    assert_eq!(first_take["start_us"], 0);
    assert_eq!(first_take["end_us"], json!(12 * S / 10));
    assert_eq!(reply_take["start_us"], first_take["end_us"]);
    assert_ne!(first_take["track"], reply_take["track"]);

    let pending =
        client.ok("generate_turns", json!({"draft":draft,"turns":[hello]}))["job"].clone();
    // Retry the hello with other words: only its take changes, the reply keeps its place.
    let edit = Command::EditTurn {
        turn: hello,
        speaker_id: ana.id,
        performance: Performance::from_text("Hey."),
    };
    client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": done["revision"], "commands": [edit] }),
    );
    assert_eq!(client.settle(&pending)["state"], "failed");
    assert_eq!(
        take(&client.ok("get_cast", json!({"draft":draft})), 0),
        first_take
    );
    let job = client.ok(
        "generate_turns",
        json!({ "draft": draft, "turns": [hello] }),
    )["job"]
        .clone();
    client.finish(&job);
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(take(&cast, 0)["start_us"], 0);
    assert_eq!(take(&cast, 0)["end_us"], json!(4 * S / 10));
    assert_eq!(take(&cast, 1), reply_take);
    assert_eq!(client.session.revision(), live_before);

    // A delivery and a pronunciation mark the takes they would change, until they are remade.
    let revision = cast_revision(&mut client, &draft);
    client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": revision, "commands": [
            { "command": "set_pronunciations", "pronunciations": [{ "word": "hey", "say": "hay there" }] },
        ] }),
    );
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(cast["pronunciations"][0]["say"], "hay there");
    let outdated = |cast: &Value| [0, 1].map(|n| cast["turns"][n]["take"]["outdated"].clone());
    assert_eq!(outdated(&cast), [true, false]);
    let job = client.ok(
        "generate_turns",
        json!({ "draft": draft, "turns": [hello] }),
    )["job"]
        .clone();
    client.finish(&job);
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(outdated(&cast), [false, false]);
    assert_eq!(cast["turns"][0]["text"], "Hey.");
    assert_eq!(
        take(&cast, 0)["end_us"],
        json!(S),
        "the engine read “hay there.”"
    );

    // Preview the exchange as sound.
    let preview = client.ok(
        "render_preview",
        json!({ "draft": draft, "start_us": 0, "end_us": 3 * S, "format": "wav" }),
    );
    client.finish(&preview["job"]);
}

#[test]
fn an_agent_translates_one_line_of_a_dub_and_leaves_the_rest_in_the_original() {
    use cueframe_core::{Command, Performance, Speaker};
    let mut client = rough_cut();
    client.view.voices = vec![crate::engine::Profile {
        id: "v-es".into(),
        name: "Lucía".into(),
        language: "es".into(),
        preset_voice_id: None,
        voice_type: "cloned".into(),
    }];
    let host = Speaker::new("Host".into(), Some("v-es".into()));
    let guest = Speaker::new("Guest".into(), Some("v-en".into()));
    let (hello, reply) = (Uuid::new_v4(), Uuid::new_v4());
    let line = |speaker: &Speaker, text: &str, id| Command::AddTurn {
        speaker_id: speaker.id,
        performance: Performance::from_text(text),
        id: Some(id),
    };
    // The person made the dub in the project panel; the agent works in it.
    client
        .session
        .apply_batch(
            crate::session::Actor::Person,
            None,
            vec![
                Command::SetSpeaker {
                    speaker: host.clone(),
                },
                Command::SetSpeaker {
                    speaker: guest.clone(),
                },
                line(&host, "Welcome.", hello),
                line(&guest, "Thanks.", reply),
                Command::Dub {
                    language: "es".into(),
                },
            ],
        )
        .unwrap();

    let created = client.ok("create_draft", json!({}));
    let (draft, first) = (created["draft"].clone(), created["draft_revision"].clone());
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(cast["dub"]["language"], "es");
    let gaps = cast["dub"]["gaps"].as_array().unwrap();
    assert_eq!(gaps[0]["kind"], "missing_voice", "{gaps:?}");
    assert_eq!(gaps.len(), 3);
    assert_eq!(cast["turns"][0]["translated"], false);

    let refused = client.tool(
        "generate_turns",
        json!({ "draft": draft, "turns": [hello] }),
    );
    let refused = refused.unwrap_err();
    assert!(refused.contains("translate"), "{refused}");
    let forked = client.tool(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": first,
            "commands": [{ "command": "dub", "language": "fr" }] }),
    );
    assert!(forked.unwrap_err().contains("new cut"));

    let edit = Command::EditTurn {
        turn: hello,
        speaker_id: host.id,
        performance: Performance::from_text("Bienvenidos."),
    };
    client.ok(
        "apply_edits",
        json!({ "draft": draft, "expected_revision": first, "commands": [edit] }),
    );
    let job = client.ok(
        "generate_turns",
        json!({ "draft": draft, "turns": [hello] }),
    )["job"]
        .clone();
    let done = client.finish(&job)["result"].clone();
    assert_eq!(done["placed"].as_array().unwrap().len(), 1, "{done}");
    let cast = client.ok("get_cast", json!({ "draft": draft }));
    assert_eq!(cast["turns"][0]["translated"], true);
    assert_eq!(cast["turns"][0]["original_text"], "Welcome.");
    assert!(cast["turns"][0]["take"].is_object());
    assert_eq!(cast["turns"][1]["translated"], false);
    assert_eq!(cast["dub"]["gaps"].as_array().unwrap().len(), 2);
    let checked = client.ok("check_edit", json!({ "draft": draft }));
    assert!(
        checked["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["check"] == "untranslated")
    );
}

#[test]
fn a_sixty_second_highlight_protects_the_regenerated_line() {
    use cueframe_core::{Asset, AssetKind, Clip, Command, Media, Performance, Speaker};
    let mut client = rough_cut();
    let speaker = Speaker::new("Host".into(), Some("host".into()));
    client.view.voices.push(crate::engine::Profile {
        id: "host".into(),
        name: "Host".into(),
        language: "en".into(),
        preset_voice_id: None,
        voice_type: "cloned".into(),
    });
    let scenes = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    let turn = client
        .session
        .edit(None, |project| {
            let image = Uuid::new_v4();
            project.add_asset(Asset {
                id: image,
                kind: AssetKind::Image,
                name: "Screen".into(),
                file: "screen.png".into(),
                duration_us: None,
                sound: None,
            })?;
            project.insert_clip(
                project.tracks[0].id,
                Media::Video,
                Clip::new(image, 3 * S, 0, 87 * S),
            )?;
            for (index, id) in scenes.iter().enumerate() {
                let start = index as u64 * 30 * S;
                project.apply(Command::AddScene {
                    id: Some(*id),
                    name: format!("Part {index}"),
                    start_us: start,
                    end_us: start + 30 * S,
                })?;
            }
            project.set_speaker(speaker.clone())?;
            project.add_turn(speaker.id, Performance::from_text("Watch this."))
        })
        .unwrap();
    let source = client.session.project().clone();
    let draft = client.ok("create_draft", json!({}))["draft"].clone();
    let generate = |client: &mut Client| {
        let job = client.ok("generate_turns", json!({"draft":draft,"turns":[turn]}))["job"].clone();
        client.finish(&job)["result"]["revision"].clone()
    };
    let revision = generate(&mut client);
    client.ok("apply_edits",json!({"draft":draft,"expected_revision":revision,"commands":[Command::EditTurn{turn,speaker_id:speaker.id,performance:Performance::from_text("Shorter.")}]}));
    let revision = generate(&mut client);
    let mut args = json!({"draft":draft,"expected_revision":revision,"target_us":20*S,"scenes":[scenes[2],scenes[1],scenes[0]],"priority_turns":[turn]});
    assert!(
        client
            .tool("make_highlight", args.clone())
            .unwrap_err()
            .contains("priority narration")
    );
    args["target_us"] = json!(60 * S);
    let result = client.ok("make_highlight", args);
    assert_eq!(result["actual_us"], 60 * S);
    assert_eq!(result["kept_scenes"], json!([scenes[0], scenes[2]]));
    assert_eq!(client.session.project(), &source);
    std::fs::remove_dir_all(client.dir).unwrap();
}
