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

/// Where one placed clip of this video sits: its timeline start and end and its source in-point,
/// all in microseconds.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::struct_field_names)]
pub struct Placed {
    pub start_us: Micros,
    pub end_us: Micros,
    pub source_in_us: Micros,
    /// How fast the source plays.
    pub speed: f64,
}

/// One frame forward or back from `playhead` inside a placed clip, as a timeline time. Forward
/// stops at the clip's end, the next cut; back stops at its start. Only exact presentation times
/// are used, so repeated steps never drift. `None` when there is no frame to go to.
pub fn step(info: &VideoInfo, clip: Placed, playhead: Micros, forward: bool) -> Option<Micros> {
    let played = playhead.checked_sub(clip.start_us)? as f64 * clip.speed;
    let source = clip.source_in_us + played.round() as Micros;
    let timeline = |pts: Micros| {
        let after = pts.saturating_sub(clip.source_in_us) as f64 / clip.speed;
        // Round up so stepping forward always lands on or after that frame.
        clip.start_us + after.ceil() as Micros
    };
    if forward {
        let next = info.frames.partition_point(|&t| t <= source);
        let at = info
            .frames
            .get(next)
            .map_or(clip.end_us, |&pts| timeline(pts).min(clip.end_us));
        (at > playhead).then_some(at)
    } else {
        let before = info.frames.partition_point(|&t| t < source).checked_sub(1);
        let at = before
            .map(|i| info.frames[i])
            .filter(|&pts| pts >= clip.source_in_us)
            .map_or(clip.start_us, timeline);
        (at < playhead).then_some(at)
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
pub fn tool(name: &str) -> PathBuf {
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

/// Listing the codecs does not mean macOS will grant an encoding session.
pub fn mp4_available() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let path = std::env::temp_dir().join(format!("cueframe-probe-{}.mp4", uuid::Uuid::new_v4()));
    let encoded = Command::new(tool("ffmpeg"))
        .args([
            "-nostdin",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=size=320x180:rate=30",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "0.2",
        ])
        .args(crate::render::Profile::Mp4.arguments())
        .arg(&path)
        .output()
        .is_ok_and(|result| result.status.success());
    let available =
        encoded && probe(&path).is_ok_and(|movie| movie.has_audio && !movie.frames.is_empty());
    let _ = std::fs::remove_file(path);
    available
}

/// Whether the installed `FFmpeg` can write an export's video and sound.
pub fn can_export() -> Result<(), String> {
    let output = Command::new(tool("ffmpeg"))
        .args(["-hide_banner", "-encoders"])
        .output()
        .map_err(|_| "FFmpeg is not installed, so video can't be exported.".to_owned())?;
    let encoders = String::from_utf8_lossy(&output.stdout);
    let missing: Vec<_> = [("libvpx-vp9", "VP9"), ("libopus", "Opus")]
        .into_iter()
        .filter(|(name, _)| !encoders.split_whitespace().any(|word| word == *name))
        .map(|(_, shown)| shown)
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The installed FFmpeg can't encode {}, so video can't be exported.",
        missing.join(" or ")
    ))
}

fn run(name: &str, args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
    let output = Command::new(tool(name))
        .args(args)
        .output()
        .map_err(|e| format!("Cueframe needs {name} to read video ({e})."))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.lines().last().unwrap_or("unknown error").trim();
        // The tools start with the file, which whoever asked already names.
        let mut named = args.iter().filter_map(|arg| arg.to_str());
        let reason = named
            .find_map(|arg| reason.strip_prefix(arg)?.strip_prefix(": "))
            .unwrap_or(reason);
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
    decode_picture(path, Some(pts), width, height)
}

/// The pixel size of a picture file's first image.
pub fn picture_size(path: &Path) -> Result<(u32, u32), String> {
    let arg = |s: &'static str| std::ffi::OsStr::new(s);
    let about: Value = serde_json::from_slice(&run(
        "ffprobe",
        &[
            arg("-v"),
            arg("error"),
            arg("-select_streams"),
            arg("v:0"),
            arg("-show_entries"),
            arg("stream=width,height"),
            arg("-of"),
            arg("json"),
            path.as_os_str(),
        ],
    )?)
    .map_err(|e| format!("Unexpected ffprobe answer: {e}"))?;
    let stream = &about["streams"][0];
    match (stream["width"].as_u64(), stream["height"].as_u64()) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Ok((w as u32, h as u32)),
        _ => Err("This picture can't be read.".into()),
    }
}

/// Decodes one picture, a still or the video frame presented at `seek_us`, scaled to exactly
/// `width` × `height` as RGBA.
pub fn decode_picture(
    path: &Path,
    seek_us: Option<Micros>,
    width: u32,
    height: u32,
) -> Result<Frame, String> {
    let scale = format!("scale={width}:{height}:flags=bilinear");
    let os = |s: &str| std::ffi::OsString::from(s);
    let mut args = vec![os("-v"), os("error")];
    if let Some(pts) = seek_us {
        args.extend([
            os("-ss"),
            os(&format!("{}.{:06}", pts / 1_000_000, pts % 1_000_000)),
        ]);
    }
    args.extend([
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
    ]);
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

/// Encodes RGBA pixels as PNG.
pub fn png(frame: &Frame) -> Result<Vec<u8>, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut encoder = Command::new(tool("ffmpeg"))
        .args(["-v", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{}x{}", frame.width, frame.height))
        .args([
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cueframe needs ffmpeg to make pictures ({e})."))?;
    let mut stdin = encoder.stdin.take().ok_or("ffmpeg did not start.")?;
    let rgba = frame.rgba.clone();
    let writer = std::thread::spawn(move || stdin.write_all(&rgba));
    let output = encoder.wait_with_output().map_err(|e| e.to_string())?;
    let written = writer
        .join()
        .map_err(|_| "ffmpeg input failed.".to_owned())?;
    if !output.status.success() || written.is_err() || output.stdout.is_empty() {
        return Err("Could not encode the picture.".into());
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/vfr-red-green.mp4")
    }

    #[test]
    fn frame_steps_land_on_exact_frames_and_stop_at_cuts() {
        let info = VideoInfo {
            width: 2,
            height: 2,
            duration_us: 1_000_000,
            // 10 fps, then 20 fps.
            frames: vec![0, 100_000, 200_000, 300_000, 350_000, 400_000],
            has_audio: false,
        };
        // The clip shows source 0.15 s – 0.375 s from timeline 2 s.
        let clip = Placed {
            start_us: 2_000_000,
            end_us: 2_225_000,
            source_in_us: 150_000,
            speed: 1.0,
        };
        let mut at = clip.start_us;
        let mut forward = vec![];
        while let Some(next) = step(&info, clip, at, true) {
            forward.push(next);
            at = next;
        }
        assert_eq!(forward, [2_050_000, 2_150_000, 2_200_000, 2_225_000]);
        let mut back = vec![];
        while let Some(previous) = step(&info, clip, at, false) {
            back.push(previous);
            at = previous;
        }
        assert_eq!(back, [2_200_000, 2_150_000, 2_050_000, 2_000_000]);
        // Many round trips come back to exactly the same time.
        for _ in 0..1000 {
            at = step(&info, clip, at, true).unwrap();
            at = step(&info, clip, at, false).unwrap();
        }
        assert_eq!(at, clip.start_us);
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
