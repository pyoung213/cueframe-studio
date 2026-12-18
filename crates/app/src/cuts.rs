//! Cut suggestions from the real sound and picture: the mix's pauses and the picture's
//! unchanging stretches, measured over the whole timeline, then judged by
//! `Project::suggest_cuts`. Shared by the inspector and MCP's `suggest_cuts` job.

use crate::jobs::Progress;
use crate::mixer::Audio;
use crate::video::VideoInfo;
use cueframe_core::suggest::{Evidence, Suggestion};
use cueframe_core::{Media, Project};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

pub fn suggest(
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    audio: &Audio,
    progress: &Progress,
) -> Result<Vec<Suggestion>, String> {
    let range = (0, project.duration_us());
    let frames = crate::mixer::mix_frames(project, audio, None, range, progress)?;
    let report = cueframe_audio::analysis::analyze(&frames, crate::media::RATE);
    let has_picture = project
        .tracks
        .iter()
        .any(|t| t.kind.media() == Media::Video && !t.clips.is_empty());
    let unchanged = if has_picture {
        crate::visual::analyze(
            project,
            dir,
            videos,
            range,
            &crate::visual::Settings::default(),
            progress,
        )?
        .into_iter()
        .filter(|o| o.kind == crate::visual::Kind::Static)
        .map(|o| (o.start_us, o.end_us, o.still))
        .collect()
    } else {
        Vec::new()
    };
    let evidence = Evidence {
        quiet: report
            .pauses
            .iter()
            .map(|s| (s.start_us, s.end_us))
            .collect(),
        unchanged,
    };
    Ok(project.suggest_cuts(&evidence))
}
