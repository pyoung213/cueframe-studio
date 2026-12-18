//! Offline video export: every output frame composed by [`compose`], the sound from the same
//! mixer that plays live, encoded by a separate `FFmpeg` process into `WebM` with VP9 video and Opus
//! audio. Both codecs are royalty-free with BSD-licensed reference encoders, so the format is safe
//! for a commercial product to write. Output goes to a `.part` file renamed into place only after
//! `FFmpeg` succeeds, so a cancel or an encoder failure leaves any earlier export untouched.

use crate::compose::{self, Shot};
use crate::jobs::Progress;
use crate::mixer;
use crate::video::{self, Frame, VideoInfo};
use cueframe_core::Project;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use uuid::Uuid;

/// What to render.
pub struct Settings {
    pub size: (u32, u32),
    /// Frames per second as numerator / denominator.
    pub rate: (u32, u32),
    pub solo: Option<Uuid>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            size: compose::CANVAS,
            rate: (30, 1),
            solo: None,
        }
    }
}

/// How many output frames cover the project, the last one possibly partial.
pub fn frame_count(project: &Project, (numerator, denominator): (u32, u32)) -> u64 {
    let us = u128::from(project.duration_us());
    let per = 1_000_000 * u128::from(denominator);
    ((us * u128::from(numerator)).div_ceil(per)) as u64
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

/// Renders `project` to a `WebM` file at `path`.
pub fn export_video(
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    audio: &mixer::Audio,
    path: &Path,
    settings: &Settings,
    progress: &Progress,
) -> Result<(), String> {
    let frames = frame_count(project, settings.rate);
    if frames == 0 {
        return Err("The timeline is empty.".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let part = part_of(path);
    let sound = path.with_extension("mix.wav.part");
    let _cleanup = Cleanup(vec![part.clone(), sound.clone()]);
    let quiet = Progress::default();
    std::fs::write(
        &sound,
        mixer::mix_wav(project, audio, settings.solo, &quiet)?,
    )
    .map_err(|e| format!("Could not prepare the sound: {e}"))?;

    let (width, height) = settings.size;
    let (numerator, denominator) = settings.rate;
    let duration = project.duration_us();
    let mut encoder = Command::new(video::tool("ffmpeg"))
        .args(["-v", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
        .args(["-s", &format!("{width}x{height}")])
        .args(["-framerate", &format!("{numerator}/{denominator}")])
        .args(["-i", "pipe:0", "-i"])
        .arg(&sound)
        .args(["-map", "0:v:0", "-map", "1:a:0"])
        .args([
            "-c:v",
            "libvpx-vp9",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "0",
            "-crf",
            "32",
        ])
        .args(["-deadline", "realtime", "-cpu-used", "8", "-row-mt", "1"])
        .args(["-c:a", "libopus", "-b:a", "160k"])
        .args([
            "-t",
            &format!("{}.{:06}", duration / 1_000_000, duration % 1_000_000),
        ])
        .args(["-f", "webm"])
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
        frames,
        progress,
    );
    if written.is_err() {
        let _ = encoder.kill();
    }
    let output = encoder.wait_with_output().map_err(|e| e.to_string())?;
    written?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.lines().last().unwrap_or("unknown error").trim();
        return Err(format!("The video encoder failed: {reason}"));
    }
    std::fs::rename(&part, path).map_err(|e| format!("Could not write the export: {e}"))
}

/// Writes every composed frame to the encoder, reusing a picture while the shot is unchanged.
fn feed(
    encoder: &mut std::process::Child,
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    settings: &Settings,
    frames: u64,
    progress: &Progress,
) -> Result<(), String> {
    let mut stdin = encoder
        .stdin
        .take()
        .ok_or("The video encoder did not start.")?;
    let mut last: Option<(Shot, Frame)> = None;
    let (numerator, denominator) = settings.rate;
    for n in 0..frames {
        if progress.canceled() {
            return Err("Canceled.".into());
        }
        let t = compose::frame_time(n, numerator, denominator);
        let shot = compose::shot_at(project, videos, t)
            .ok_or("A video in the project could not be read.")?;
        if last.as_ref().is_none_or(|(s, _)| *s != shot) {
            last = Some((
                shot,
                compose::render(shot, project, dir, videos, settings.size)?,
            ));
        }
        if let Some((_, frame)) = &last {
            stdin
                .write_all(&frame.rgba)
                .map_err(|e| format!("The video encoder stopped: {e}"))?;
        }
        progress.set((n + 1) as f64 / frames as f64);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Asset, AssetKind, Clip, Media, Micros};
    use serde_json::Value;

    const S: Micros = 1_000_000;

    fn probe(path: &Path) -> Value {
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
    fn mixed_project(dir: &Path) -> (Project, HashMap<Uuid, Arc<VideoInfo>>, mixer::Audio) {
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
        assert_eq!(frame_count(&project, (30, 1)), 30);
        assert_eq!(frame_count(&project, (30_000, 1_001)), 30);
        assert_eq!(frame_count(&project, (24, 1)), 24);
        assert_eq!(frame_count(&Project::new("Empty"), (30, 1)), 0);
    }
}
