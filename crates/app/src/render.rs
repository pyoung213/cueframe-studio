//! Offline video export: every output frame composed by [`compose`], the sound from the same
//! mixer that plays live, encoded by a separate `FFmpeg` process.
//! Output goes to a temporary file renamed into place only after
//! `FFmpeg` succeeds, so a cancel or an encoder failure leaves any earlier export untouched.

use crate::compose::{self, Shot};
use crate::jobs::Progress;
use crate::mixer;
use crate::video::{self, Frame, VideoInfo};
use cueframe_core::{Micros, Project};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    #[default]
    WebM,
    Mp4,
}

impl Profile {
    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::WebM => &[
                "-c:v",
                "libvpx-vp9",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                "0",
                "-crf",
                "32",
                "-deadline",
                "realtime",
                "-cpu-used",
                "8",
                "-row-mt",
                "1",
                "-c:a",
                "libopus",
                "-b:a",
                "160k",
                "-f",
                "webm",
            ],
            Self::Mp4 => &[
                "-c:v",
                "h264_videotoolbox",
                "-allow_sw",
                "1",
                "-pix_fmt",
                "yuv420p",
                "-b:v",
                "10M",
                "-c:a",
                "aac_at",
                "-b:a",
                "160k",
                "-movflags",
                "+faststart",
                "-f",
                "mp4",
            ],
        }
    }
}

/// What to render.
pub struct Settings {
    pub profile: Profile,
    pub size: (u32, u32),
    /// Frames per second as numerator / denominator.
    pub rate: (u32, u32),
    pub solo: Option<Uuid>,
    /// Only this part of the timeline, start included and end excluded; all of it when `None`.
    pub range: Option<(Micros, Micros)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: Profile::WebM,
            size: compose::CANVAS,
            rate: (30, 1),
            solo: None,
            range: None,
        }
    }
}

/// How many output frames cover `duration_us`, the last one possibly partial.
pub fn frame_count(duration_us: Micros, (numerator, denominator): (u32, u32)) -> u64 {
    let per = 1_000_000 * u128::from(denominator);
    ((u128::from(duration_us) * u128::from(numerator)).div_ceil(per)) as u64
}

/// The part of the timeline a render covers, clamped to the project.
fn span(project: &Project, range: Option<(Micros, Micros)>) -> (Micros, Micros) {
    let end = project.duration_us();
    range.map_or((0, end), |(from, to)| {
        (from.min(end), to.min(end).max(from.min(end)))
    })
}

/// A range widened by `context_us` on both sides and clamped to the project's edges.
pub fn with_context(
    project: &Project,
    (from, to): (Micros, Micros),
    context_us: Micros,
) -> (Micros, Micros) {
    let end = project.duration_us();
    (
        from.min(end).saturating_sub(context_us),
        to.saturating_add(context_us).min(end),
    )
}

/// A short draft render of one range, for review.
pub struct Preview {
    pub range: (Micros, Micros),
    /// Added before and after, clamped to the project's edges.
    pub context_us: Micros,
    pub size: (u32, u32),
    /// Hear only this track.
    pub solo: Option<Uuid>,
    /// A `WebM` with picture, or only the sound as WAV.
    pub picture: bool,
}

/// Where previews go: the project's disposable cache, never beside final exports.
pub fn previews_dir(dir: &Path) -> PathBuf {
    dir.join("cache").join("previews")
}

/// Renders a preview to `path`. Pass a draft's project to preview a proposal without touching
/// the live timeline.
pub fn preview_range(
    project: &Project,
    dir: &Path,
    (videos, audio): (&HashMap<Uuid, Arc<VideoInfo>>, &mixer::Audio),
    preview: &Preview,
    path: &Path,
    progress: &Progress,
) -> Result<(), String> {
    let range = with_context(project, preview.range, preview.context_us);
    if range.1 <= range.0 {
        return Err("That range is empty.".into());
    }
    if preview.picture {
        let settings = Settings {
            size: preview.size,
            range: Some(range),
            solo: preview.solo,
            ..Settings::default()
        };
        return export_video(project, dir, videos, audio, path, &settings, progress);
    }
    let wav = mixer::mix_wav(project, audio, preview.solo, range, progress)?;
    write_whole(path, &wav)
}

/// Writes a file under another name and puts it in place once it is complete.
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not write the export: {e}"))?;
    }
    let part = part_of(path);
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Could not write the export: {e}")
        })
}

fn part_of(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}

/// Removes temporary files however the export ends.
struct Cleanup(Vec<PathBuf>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Renders the selected video profile.
pub fn export_video(
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    audio: &mixer::Audio,
    path: &Path,
    settings: &Settings,
    progress: &Progress,
) -> Result<(), String> {
    if settings.profile == Profile::Mp4 && !cfg!(target_os = "macos") {
        return Err("MP4 needs the macOS system encoders. Choose WebM.".into());
    }
    if progress.canceled() {
        return Err("Canceled.".into());
    }
    let (from, to) = span(project, settings.range);
    let frames = frame_count(to - from, settings.rate);
    if frames == 0 {
        return Err("The timeline is empty.".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let part = part_of(path);
    let sound = path.with_extension(format!("{}.mix.wav.part", Uuid::new_v4()));
    let _cleanup = Cleanup(vec![part.clone(), sound.clone()]);
    let quiet = Progress::default();
    std::fs::write(
        &sound,
        mixer::mix_wav(project, audio, settings.solo, (from, to), &quiet)?,
    )
    .map_err(|e| format!("Could not prepare the sound: {e}"))?;

    let (width, height) = settings.size;
    let (numerator, denominator) = settings.rate;
    let duration = to - from;
    let mut encoder = Command::new(video::tool("ffmpeg"))
        .args(["-v", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
        .args(["-s", &format!("{width}x{height}")])
        .args(["-framerate", &format!("{numerator}/{denominator}")])
        .args(["-i", "pipe:0", "-i"])
        .arg(&sound)
        .args(["-map", "0:v:0", "-map", "1:a:0"])
        .args([
            "-t",
            &format!("{}.{:06}", duration / 1_000_000, duration % 1_000_000),
        ])
        .args(settings.profile.arguments())
        .arg(&part)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cueframe needs ffmpeg to export video ({e})."))?;
    let written = feed(
        &mut encoder,
        project,
        dir,
        videos,
        settings,
        (from, frames),
        progress,
    );
    if written.is_err() {
        let _ = encoder.kill();
    }
    let output = encoder.wait_with_output().map_err(|e| e.to_string())?;
    let reason = String::from_utf8_lossy(&output.stderr);
    let reason = reason
        .lines()
        .last()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    match (written, reason) {
        // What stopped the encoder says more than the pipe it left closed.
        (Err(stopped), Some(reason)) if stopped.starts_with(STOPPED) => {
            return Err(format!("The video encoder failed: {reason}"));
        }
        (written, _) => written?,
    }
    if !output.status.success() {
        let reason = reason.unwrap_or("unknown error");
        return Err(format!("The video encoder failed: {reason}"));
    }
    if progress.canceled() {
        return Err("Canceled.".into());
    }
    std::fs::rename(&part, path).map_err(|e| format!("Could not write the export: {e}"))
}

const STOPPED: &str = "The video encoder stopped";

/// Writes every composed frame to the encoder, reusing a picture while the shot is unchanged.
fn feed(
    encoder: &mut std::process::Child,
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    settings: &Settings,
    (from, frames): (Micros, u64),
    progress: &Progress,
) -> Result<(), String> {
    let mut stdin = encoder
        .stdin
        .take()
        .ok_or("The video encoder did not start.")?;
    let mut last: Option<((Shot, Option<String>), Frame)> = None;
    let (numerator, denominator) = settings.rate;
    let style = project.caption_style;
    let cues = if style.burn_in {
        project.captions().0
    } else {
        Vec::new()
    };
    for n in 0..frames {
        if progress.canceled() {
            return Err("Canceled.".into());
        }
        let t = from + compose::frame_time(n, numerator, denominator);
        let shot = compose::shot_at(project, videos, t)
            .ok_or("A video in the project could not be read.")?;
        let look = (shot, crate::burn::text_at(&cues, style, t));
        if last.as_ref().is_none_or(|(l, _)| *l != look) {
            let mut frame = compose::render(&shot, project, dir, videos, settings.size)?;
            if let Some(text) = &look.1 {
                crate::burn::caption(&mut frame, text, style, project.brand.font.as_deref());
            }
            last = Some((look, frame));
        }
        if let Some((_, frame)) = &last {
            stdin
                .write_all(&frame.rgba)
                .map_err(|e| format!("{STOPPED}: {e}"))?;
        }
        progress.set((n + 1) as f64 / frames as f64);
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use cueframe_core::{Asset, AssetKind, Clip, Media, Micros};
    use serde_json::Value;

    const S: Micros = 1_000_000;

    pub fn probe(path: &Path) -> Value {
        let output = Command::new(video::tool("ffprobe"))
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_streams",
                "-show_format",
            ])
            .args(["-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// A one-second video beside its own extracted tone, both on the timeline.
    pub fn mixed_project(dir: &Path) -> (Project, HashMap<Uuid, Arc<VideoInfo>>, mixer::Audio) {
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/blue-with-tone.mp4");
        std::fs::copy(&fixture, media.join("v.mp4")).unwrap();
        video::extract_sound(&fixture, &media.join("v.wav")).unwrap();
        let mut project = Project::new("Mixed");
        let (picture, sound) = (Uuid::new_v4(), Uuid::new_v4());
        let pcm = crate::media::decode(&media.join("v.wav")).unwrap();
        for (id, kind, file, sound_of) in [
            (sound, AssetKind::Audio, "v.wav", None),
            (picture, AssetKind::Video, "v.mp4", Some(sound)),
        ] {
            project
                .add_asset(Asset {
                    id,
                    name: file.into(),
                    kind,
                    file: file.into(),
                    duration_us: Some(if kind == AssetKind::Audio {
                        pcm.duration_us()
                    } else {
                        S
                    }),
                    sound: sound_of,
                })
                .unwrap();
        }
        project.place_footage(picture, 0).unwrap();
        let info = video::probe(&media.join("v.mp4")).unwrap();
        (
            project,
            HashMap::from([(picture, Arc::new(info))]),
            HashMap::from([(sound, Arc::new(pcm))]),
        )
    }

    #[test]
    fn a_mixed_project_exports_playable_synced_webm() {
        let dir = std::env::temp_dir().join(format!("cueframe-render-{}", Uuid::new_v4()));
        let (project, videos, audio) = mixed_project(&dir);
        let out = dir.join("exports").join("cut.webm");
        let settings = Settings {
            size: (160, 90),
            ..Settings::default()
        };
        let progress = Progress::default();
        export_video(&project, &dir, &videos, &audio, &out, &settings, &progress).unwrap();
        assert_eq!(progress.fraction(), 1.0);
        let about = probe(&out);
        let streams = about["streams"].as_array().unwrap();
        let picture = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
        let sound = streams.iter().find(|s| s["codec_type"] == "audio").unwrap();
        assert_eq!(picture["codec_name"], "vp9");
        assert_eq!(sound["codec_name"], "opus");
        assert_eq!(
            (picture["width"].as_u64(), picture["height"].as_u64()),
            (Some(160), Some(90))
        );
        assert_eq!(picture["nb_read_frames"], "30");
        let length: f64 = about["format"]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((length - 1.0).abs() < 0.05, "{length}");
        // Sound starts with the picture: no offset between the streams.
        let start = |s: &Value| s["start_time"].as_str().unwrap().parse::<f64>().unwrap();
        assert!((start(picture) - start(sound)).abs() < 0.01);
        assert_eq!(
            std::fs::read_dir(out.parent().unwrap()).unwrap().count(),
            1,
            "no temp files"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancel_and_encoder_failure_keep_the_previous_export() {
        let dir = std::env::temp_dir().join(format!("cueframe-render-{}", Uuid::new_v4()));
        let (mut project, videos, audio) = mixed_project(&dir);
        let out = dir.join("exports").join("cut.webm");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(&out, b"previous export").unwrap();
        let settings = Settings {
            size: (160, 90),
            ..Settings::default()
        };
        let canceled = Progress::default();
        canceled.cancel();
        assert!(export_video(&project, &dir, &videos, &audio, &out, &settings, &canceled).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"previous export");
        // A picture that cannot be decoded fails mid-render.
        std::fs::write(dir.join("media").join("still.png"), b"not a picture").unwrap();
        let still = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: still,
                name: "Broken".into(),
                kind: AssetKind::Image,
                file: "still.png".into(),
                duration_us: None,
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(still, S, 0, S / 2))
            .unwrap();
        let progress = Progress::default();
        assert!(export_video(&project, &dir, &videos, &audio, &out, &settings, &progress).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"previous export");
        assert_eq!(
            std::fs::read_dir(out.parent().unwrap()).unwrap().count(),
            1,
            "no temp files"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_range_preview_starts_on_the_requested_frame_with_its_sound() {
        let dir = std::env::temp_dir().join(format!("cueframe-render-{}", Uuid::new_v4()));
        let (mut project, mut videos, audio) = mixed_project(&dir);
        // Swap the picture for the red-then-green fixture: green starts at 0.5 s.
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/vfr-red-green.mp4");
        std::fs::copy(&fixture, dir.join("media").join("v.mp4")).unwrap();
        let picture = project
            .assets
            .iter()
            .find(|a| a.kind == AssetKind::Video)
            .unwrap()
            .id;
        videos.insert(picture, Arc::new(video::probe(&fixture).unwrap()));
        let progress = Progress::default();
        let preview = |range, context_us, picture| Preview {
            range,
            context_us,
            size: (64, 36),
            solo: None,
            picture,
        };
        let path = previews_dir(&dir).join("a.webm");
        let sources = (&videos, &audio);
        preview_range(
            &project,
            &dir,
            sources,
            &preview((S / 2, 7 * S / 10), 0, true),
            &path,
            &progress,
        )
        .unwrap();
        assert!(
            !dir.join("exports").exists(),
            "previews stay out of exports"
        );
        let about = probe(&path);
        let streams = about["streams"].as_array().unwrap();
        let picture_stream = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
        assert_eq!(picture_stream["nb_read_frames"], "6");
        let length: f64 = about["format"]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((length - 0.2).abs() < 0.05, "{length}");
        // The very first frame is the green one at 0.5 s, not red from before the range.
        let first = Command::new(video::tool("ffmpeg"))
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args([
                "-frames:v",
                "1",
                "-vf",
                "scale=1:1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-",
            ])
            .output()
            .unwrap()
            .stdout;
        assert!(first[1] > 150 && first[0] < 100, "{first:?}");
        // Context clamps at the start of the project.
        let wide = previews_dir(&dir).join("b.webm");
        preview_range(
            &project,
            &dir,
            sources,
            &preview((S / 10, S / 5), S / 2, true),
            &wide,
            &progress,
        )
        .unwrap();
        assert_eq!(probe(&wide)["streams"][0]["nb_read_frames"], "21");
        // Sound only: a WAV of exactly the range.
        let sound = previews_dir(&dir).join("c.wav");
        preview_range(
            &project,
            &dir,
            sources,
            &preview((S / 2, 7 * S / 10), 0, false),
            &sound,
            &progress,
        )
        .unwrap();
        let pcm = crate::media::decode(&sound).unwrap();
        assert!(pcm.duration_us().abs_diff(S / 5) < 1_000);
        project.tracks.iter_mut().for_each(|t| t.clips.clear());
        assert!(
            preview_range(
                &project,
                &dir,
                sources,
                &preview((0, S), 0, true),
                &wide,
                &progress
            )
            .is_err()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn frame_counts_cover_the_whole_project() {
        let mut project = Project::new("Count");
        let id = Uuid::new_v4();
        project
            .add_asset(Asset {
                id,
                name: "S".into(),
                kind: AssetKind::Image,
                file: "s.png".into(),
                duration_us: None,
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(id, 0, 0, S))
            .unwrap();
        assert_eq!(frame_count(project.duration_us(), (30, 1)), 30);
        assert_eq!(frame_count(project.duration_us(), (30_000, 1_001)), 30);
        assert_eq!(frame_count(project.duration_us(), (24, 1)), 24);
        assert_eq!(frame_count(0, (30, 1)), 0);
        // Context widens a range but never past the project's edges.
        assert_eq!(
            with_context(&project, (S / 10, S / 2), S / 5),
            (0, 7 * S / 10)
        );
        assert_eq!(with_context(&project, (S / 2, 3 * S), S), (0, S));
        assert_eq!(span(&project, Some((2 * S, 3 * S))), (S, S));
    }
}
