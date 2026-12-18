//! Data-only touch editor. The host opens a document and exports a new copy.
use cueframe_core::{Command, Project, changes};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
struct Request {
    original: String,
    draft: Option<String>,
    scene: Option<Uuid>,
    trim: Option<Trim>,
}

#[derive(Deserialize)]
struct Trim {
    track: Uuid,
    clip: Uuid,
    edge: Edge,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Edge {
    Start,
    End,
}

fn respond(request: Request) -> Result<Value, Box<dyn std::error::Error>> {
    let original = Project::from_json(request.original.as_bytes())?;
    let mut draft = match request.draft {
        None => original.clone(),
        Some(text) => Project::from_json(text.as_bytes())?,
    };
    if draft.id != original.id {
        return Err("The draft belongs to another project.".into());
    }
    if let Some(trim) = request.trim {
        let clip = draft
            .track(trim.track)?
            .clips
            .iter()
            .find(|clip| clip.id == trim.clip)
            .ok_or("Clip no longer available.")?;
        let (mut start_us, mut end_us) = (clip.start_us, clip.end_us());
        match trim.edge {
            Edge::Start => start_us += 100_000,
            Edge::End => end_us = end_us.saturating_sub(100_000),
        }
        if end_us <= start_us {
            return Err("The clip is too short to trim another 100 ms.".into());
        }
        draft.apply(Command::Trim {
            track: trim.track,
            clip: trim.clip,
            start_us,
            end_us,
        })?;
    }
    let scene = request.scene.map(|id| draft.scene(id)).transpose()?;
    let mut clips = Vec::new();
    for track in &draft.tracks {
        for clip in &track.clips {
            if scene.is_some_and(|s| clip.start_us >= s.end_us || clip.end_us() <= s.start_us) {
                continue;
            }
            let name = draft
                .asset(clip.asset_id)
                .map_or("Clip", |a| a.name.as_str());
            clips.push((clip.start_us,json!({"track":track.id, "clip":clip.id, "label":format!("{} · {name}   {:.1}–{:.1} s",track.name,clip.start_us as f64/1e6,clip.end_us() as f64/1e6)})));
        }
    }
    clips.sort_by_key(|entry| entry.0);
    let summary = changes::summarize(&original, &draft);
    let mut review = vec![summary.headline()];
    for group in summary.scenes {
        for change in group.changes {
            review.push(format!("{} · {}", group.name, change.description));
        }
    }
    Ok(
        json!({"title":draft.title,"scenes":draft.scenes,"clips":clips.into_iter().map(|(_,item)|item).collect::<Vec<_>>(),
        "review":review.join("\n"),"changed":summary.count>0,"draft":String::from_utf8(draft.to_json()?)?}),
    )
}

fn answer(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes)
        .map_err(Into::into)
        .and_then(respond)
        .unwrap_or_else(|error| json!({"error":error.to_string()}))
}

// Only the host ABI touches raw pointers. Neither host receives a mutable project reference.
#[allow(unsafe_code)]
mod bridge {
    use std::ffi::{CString, c_char};

    #[unsafe(no_mangle)]
    unsafe extern "C" fn cueframe_edit(data: *const u8, length: usize) -> *mut c_char {
        if data.is_null() || length > isize::MAX as usize {
            return std::ptr::null_mut();
        }
        // SAFETY: the host keeps its byte buffer alive for the duration of this call.
        let bytes = unsafe { std::slice::from_raw_parts(data, length) };
        std::panic::catch_unwind(|| super::answer(bytes).to_string())
            .ok()
            .and_then(|text| CString::new(text).ok())
            .map_or(std::ptr::null_mut(), CString::into_raw)
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn cueframe_free(reply: *mut c_char) {
        if !reply.is_null() {
            // SAFETY: the host returns the unchanged pointer once after copying the reply.
            drop(unsafe { CString::from_raw(reply) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Asset, AssetKind, Clip, Media};

    #[test]
    fn desktop_document_round_trips_without_mutating_the_source() {
        let mut source = Project::new("Walkthrough");
        let asset = Uuid::new_v4();
        source
            .add_asset(Asset {
                id: asset,
                kind: AssetKind::Image,
                name: "Sample".into(),
                file: "yellow-portrait.png".into(),
                duration_us: None,
                sound: None,
            })
            .unwrap();
        let track = source.tracks[0].id;
        let clip = source
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, 1_000_000))
            .unwrap();
        source
            .apply(Command::AddScene {
                id: None,
                name: "Intro".into(),
                start_us: 0,
                end_us: 1_000_000,
            })
            .unwrap();
        let original = String::from_utf8(source.to_json().unwrap()).unwrap();
        let mut request = json!({"original":original,"scene":source.scenes[0].id,"trim":{"track":track,"clip":clip,"edge":"start"}});
        let result = answer(request.to_string().as_bytes());
        assert_eq!(result["changed"], true);
        let edited = Project::from_json(result["draft"].as_str().unwrap().as_bytes()).unwrap();
        assert_eq!(edited.tracks[0].clips[0].start_us, 100_000);
        assert_eq!(edited.assets, source.assets);
        assert_eq!(source, Project::from_json(original.as_bytes()).unwrap());
        request["original"] = json!(r#"{"schema_version":9999}"#);
        let rejected = answer(request.to_string().as_bytes());
        assert!(rejected["error"].is_string() && rejected.get("draft").is_none());
    }
}
