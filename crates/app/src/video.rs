//! Video files, read through separate `ffprobe` and `ffmpeg` processes. `FFmpeg` stays a separate
//! LGPL executable, never linked in (docs/Licensing.md). Frames are found by their real
//! presentation times, so variable frame rate footage shows the right picture at every moment.

use cueframe_core::Micros;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What Studio needs to know about a video file.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub duration_us: Micros,
    /// Presentation time of every frame of the first video stream, ascending.
    pub frames: Vec<Micros>,
    /// Whether the file also carries sound.
    pub has_audio: bool,
}

impl VideoInfo {
    /// The frame showing at `at_us`: the last one presented at or before it.
    pub fn frame_index(&self, at_us: Micros) -> Option<usize> {
        self.frames.partition_point(|&t| t <= at_us).checked_sub(1)
    }
}

/// One decoded picture, 8-bit RGBA.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

/// `CUEFRAME_FFMPEG_DIR`, then the folder beside Studio's own executable, then the PATH.
fn tool(name: &str) -> PathBuf {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    if let Some(dir) = std::env::var_os("CUEFRAME_FFMPEG_DIR") {
        return PathBuf::from(dir).join(file);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(&file)))
        .filter(|beside| beside.is_file())
        .unwrap_or_else(|| PathBuf::from(file))
}

fn run(name: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let output = Command::new(tool(name))
        .args(args)
        .output()
        .map_err(|e| format!("Cueframe needs {name} to read video ({e})."))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.lines().last().unwrap_or("unknown error").trim();
        return Err(format!("This video can't be read: {reason}"));
    }
    Ok(output.stdout)
}

fn seconds(value: &Value) -> Option<Micros> {
    let s: f64 = value.as_str()?.parse().ok()?;
    (s.is_finite() && s >= 0.0).then(|| (s * 1e6).round() as Micros)
}

/// Reads a file's video metadata and frame times. Files without a picture are refused.
pub fn probe(path: &Path) -> Result<VideoInfo, String> {
    let arg = |s: &'static str| std::ffi::OsStr::new(s);
    let about: Value = serde_json::from_slice(&run(
        "ffprobe",
        &[
            arg("-v"),
            arg("error"),
            arg("-show_entries"),
            arg("stream=codec_type,width,height:format=duration"),
            arg("-of"),
            arg("json"),
            path.as_os_str(),
        ],
    )?)
    .map_err(|e| format!("Unexpected ffprobe answer: {e}"))?;
    let streams = about["streams"].as_array().cloned().unwrap_or_default();
    let picture = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .ok_or("This file has no picture.")?;
    let has_audio = streams.iter().any(|s| s["codec_type"] == "audio");
    let packets: Value = serde_json::from_slice(&run(
        "ffprobe",
        &[
            arg("-v"),
            arg("error"),
            arg("-select_streams"),
            arg("v:0"),
            arg("-show_entries"),
            arg("packet=pts_time"),
            arg("-of"),
            arg("json"),
            path.as_os_str(),
        ],
    )?)
    .map_err(|e| format!("Unexpected ffprobe answer: {e}"))?;
    let mut frames: Vec<Micros> = packets["packets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| seconds(&p["pts_time"]))
        .collect();
    frames.sort_unstable();
    frames.dedup();
    let width = picture["width"].as_u64().unwrap_or(0) as u32;
    let height = picture["height"].as_u64().unwrap_or(0) as u32;
    let last = frames.last().copied().unwrap_or(0);
    let duration_us = seconds(&about["format"]["duration"])
        .unwrap_or(last)
        .max(last);
    if frames.is_empty() || width == 0 || height == 0 || duration_us < cueframe_core::MIN_CLIP_US {
        return Err("This video has no frames Cueframe can show.".into());
    }
    Ok(VideoInfo {
        width,
        height,
        duration_us,
        frames,
        has_audio,
    })
}

/// Writes a video's first sound stream to `dest` as a 48 kHz stereo float WAV.
pub fn extract_sound(path: &Path, dest: &Path) -> Result<(), String> {
    let arg = |s: &'static str| std::ffi::OsStr::new(s);
    run(
        "ffmpeg",
        &[
            arg("-v"),
            arg("error"),
            arg("-y"),
            arg("-i"),
            path.as_os_str(),
            arg("-map"),
            arg("0:a:0"),
            arg("-vn"),
            arg("-ac"),
            arg("2"),
            arg("-ar"),
            arg("48000"),
            arg("-c:a"),
            arg("pcm_f32le"),
            dest.as_os_str(),
        ],
    )
    .map(|_| ())
}

/// Decodes the frame showing at `at_us` in the source, scaled to at most `max_width` pixels wide.
pub fn frame_at(
    path: &Path,
    info: &VideoInfo,
    at_us: Micros,
    max_width: u32,
) -> Result<Frame, String> {
    let index = info.frame_index(at_us).unwrap_or(0);
    let pts = info.frames[index];
    let width = info.width.min(max_width.max(2)) & !1;
    let height =
        ((u64::from(info.height) * u64::from(width) / u64::from(info.width.max(1))) as u32 & !1)
            .max(2);
    let seek = format!("{}.{:06}", pts / 1_000_000, pts % 1_000_000);
    let scale = format!("scale={width}:{height}");
    let os = |s: &str| std::ffi::OsString::from(s);
    let args = [
        os("-v"),
        os("error"),
        os("-ss"),
        os(&seek),
        os("-i"),
        path.as_os_str().to_owned(),
        os("-map"),
        os("0:v:0"),
        os("-frames:v"),
        os("1"),
        os("-vf"),
        os(&scale),
        os("-f"),
        os("rawvideo"),
        os("-pix_fmt"),
        os("rgba"),
        os("-"),
    ];
    let refs: Vec<&std::ffi::OsStr> = args.iter().map(std::ffi::OsString::as_os_str).collect();
    let rgba = run("ffmpeg", &refs)?;
    if rgba.len() != (width * height * 4) as usize {
        return Err("The video decoder returned an incomplete frame.".into());
    }
    Ok(Frame {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/vfr-red-green.mp4")
    }

    #[test]
    fn variable_frame_rate_frames_are_found_by_presentation_time() {
        let info = probe(&fixture()).unwrap();
        assert_eq!((info.width, info.height, info.has_audio), (64, 36, false));
        assert_eq!(info.duration_us, 1_000_000);
        // 10 fps red, then 20 fps green.
        assert_eq!(
            info.frames[..6],
            [0, 100_000, 200_000, 300_000, 400_000, 500_000]
        );
        assert_eq!(info.frames[6], 550_000);
        assert_eq!(info.frame_index(549_999), Some(5));
        assert_eq!(info.frame_index(550_000), Some(6));

        let red = frame_at(&fixture(), &info, 270_000, 64).unwrap();
        let green = frame_at(&fixture(), &info, 760_000, 32).unwrap();
        assert_eq!((green.width, green.height), (32, 18));
        let center = |f: &Frame| {
            let i = ((f.height / 2 * f.width + f.width / 2) * 4) as usize;
            [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2]]
        };
        let [r, g, _] = center(&red);
        assert!(r > 200 && g < 60, "{:?}", center(&red));
        let [r, g, _] = center(&green);
        assert!(g > 200 && r < 60, "{:?}", center(&green));
    }

    #[test]
    fn corrupt_files_are_refused() {
        let path = std::env::temp_dir().join(format!("corrupt-{}.mp4", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"\0\0\0\x18ftypmp42 not really a video").unwrap();
        assert!(probe(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
