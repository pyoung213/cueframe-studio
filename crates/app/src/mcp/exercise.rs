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

    /// Runs queued jobs the way the editor does, then reads the job back.
    fn finish(&mut self, job: &Value) -> Value {
        for start in self.agents.take_starts() {
            let id = start.job;
            let done = start.run(
                self.session.project(),
                &self.dir,
                &self.view.videos,
                &self.audio,
            );
            self.agents.publish(id, done, &self.session);
        }
        let done = self.ok("get_job", json!({ "job": job }));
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

#[test]
#[allow(clippy::too_many_lines)]
fn an_agent_makes_a_rough_cut_end_to_end_with_one_step_undo() {
    // A project with the recording placed as linked picture and sound.
    let dir = std::env::temp_dir().join(format!("cueframe-rough-cut-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/rough-cut.mp4");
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
    let placed = project.place_footage(picture.unwrap(), 0).unwrap();
    assert_eq!(placed.len(), 2, "picture and sound");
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
