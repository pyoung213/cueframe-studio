//! Frame composition shared by the preview and offline rendering: what the picture is at a
//! project time, and how it is drawn into an output of a given size. The preview asks for the
//! same composition at a smaller size, so what you see is what renders.

use crate::store;
use crate::video::{self, Frame, VideoInfo};
use cueframe_core::camera::Framing;
use cueframe_core::picture::Placement;
use cueframe_core::{AssetKind, Micros, Project, TrackKind};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// The project canvas until projects carry their own output size.
pub const CANVAS: (u32, u32) = (1920, 1080);

/// How a picture is shown: the camera move at that moment and where the clip places it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look {
    pub framing: Framing,
    pub placement: Placement,
}

/// What the picture shows at one project time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shot {
    /// No picture: black.
    Empty,
    Still(Uuid, Look),
    /// A video asset and the presentation time of its frame on screen.
    Video(Uuid, Micros, Look),
}

/// The shot at `t`. Video tracks are read in order and the first clip covering `t` wins; a clip
/// covers its start but not its end, so a cut belongs to the clip after it. `None` while a
/// video's frame times are still being read.
pub fn shot_at(
    project: &Project,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    t: Micros,
) -> Option<Shot> {
    let Some(clip) = project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
        .flat_map(|track| &track.clips)
        .find(|clip| clip.start_us <= t && t < clip.end_us())
    else {
        return Some(Shot::Empty);
    };
    let Some(asset) = project.asset(clip.asset_id) else {
        return Some(Shot::Empty);
    };
    let source = clip.source_at(t);
    let look = Look {
        framing: clip.framing(source),
        placement: clip.picture.placement(),
    };
    match asset.kind {
        AssetKind::Image => Some(Shot::Still(asset.id, look)),
        AssetKind::Video => {
            let info = videos.get(&asset.id)?;

            Some(Shot::Video(
                asset.id,
                info.frames[info.frame_index(source).unwrap_or(0)],
                look,
            ))
        }
        AssetKind::Audio => Some(Shot::Empty),
    }
}

/// Where a `source` picture goes inside an `out` frame: as large as fits without cropping,
/// centered, with even sizes. Returns x, y, width, height.
pub fn fit(source: (u32, u32), out: (u32, u32)) -> (u32, u32, u32, u32) {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (ow, oh) = (u64::from(out.0), u64::from(out.1));
    let (w, h) = if sw * oh >= sh * ow {
        (ow, (sh * ow + sw / 2) / sw)
    } else {
        ((sw * oh + sh / 2) / sh, oh)
    };
    let (w, h) = ((w as u32 & !1).max(2), (h as u32 & !1).max(2));
    ((out.0 - w.min(out.0)) / 2, (out.1 - h.min(out.1)) / 2, w, h)
}

/// The project time of output frame `n` at `numerator / denominator` frames per second, exact
/// for fractional rates such as 30000/1001.
pub fn frame_time(n: u64, numerator: u32, denominator: u32) -> Micros {
    (u128::from(n) * 1_000_000 * u128::from(denominator) / u128::from(numerator.max(1))) as Micros
}

/// Composes `shot` into a black `width` × `height` RGBA frame.
pub fn render(
    shot: Shot,
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    (width, height): (u32, u32),
) -> Result<Frame, String> {
    let mut out = Frame {
        width,
        height,
        rgba: [0, 0, 0, 255].repeat((width * height) as usize),
    };
    let (asset, seek, look) = match shot {
        Shot::Empty => return Ok(out),
        Shot::Still(asset, look) => (asset, None, look),
        Shot::Video(asset, pts, look) => (asset, Some(pts), look),
    };
    let asset = project.asset(asset).ok_or("This media is missing.")?;
    let path = store::media_path(dir, asset);
    let size = match (seek, videos.get(&asset.id)) {
        (Some(_), Some(info)) => (info.width, info.height),
        (Some(_), None) => return Err("This video is still being read.".into()),
        (None, _) => video::picture_size(&path)?,
    };
    let (left, top, scaled_width, scaled_height) = look.framing.pixels(width, height);
    let fitted = fit(size, (scaled_width, scaled_height));
    let (x, y, w, h, crop) = place(fitted, (scaled_width, scaled_height), look.placement);
    let picture = video::decode_picture(&path, seek, w, h)?;
    blit(
        &mut out,
        &picture,
        x - i64::from(left),
        y - i64::from(top),
        crop,
    );
    if let Some((dim, focus)) = look.framing.dimmed(width, height) {
        darken_outside(&mut out, focus, dim);
    }
    Ok(out)
}

/// Darkens every pixel outside `[x, y, width, height]` by `dim` (0–1), for highlights.
fn darken_outside(out: &mut Frame, [x, y, w, h]: [i64; 4], dim: f32) {
    let keep = 1.0 - dim.clamp(0.0, 1.0);
    let width = i64::from(out.width);
    for (index, pixel) in out.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (px, py) = (index as i64 % width, index as i64 / width);
        if px >= x && px < x + w && py >= y && py < y + h {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = (f32::from(*channel) * keep).round() as u8;
        }
    }
}

/// Where a fitted picture goes once its clip moves, scales and crops it, in a `canvas`-sized
/// frame: x and y of the whole (uncropped) picture, its even width and height, and the part of
/// it that shows as left, top, right and bottom pixel edges.
pub fn place(
    (x, y, width, height): (u32, u32, u32, u32),
    canvas: (u32, u32),
    placement: Placement,
) -> (i64, i64, u32, u32, [u32; 4]) {
    let (w, h) = (width, height);
    if placement == Placement::default() {
        return (i64::from(x), i64::from(y), w, h, [0, 0, w, h]);
    }
    let millionths =
        |size: u32, value: i64| (i64::from(size) * value + 500_000).div_euclid(1_000_000);
    let scale = i64::from(placement.scale);
    let (pw, ph) = (
        (millionths(w, scale) as u32 & !1).max(2),
        (millionths(h, scale) as u32 & !1).max(2),
    );
    let cx = i64::from(x) + i64::from(w) / 2 + millionths(canvas.0, i64::from(placement.x));
    let cy = i64::from(y) + i64::from(h) / 2 + millionths(canvas.1, i64::from(placement.y));
    let [left, top, right, bottom] = placement.crop.map(i64::from);
    let crop = [
        millionths(pw, left) as u32,
        millionths(ph, top) as u32,
        pw - millionths(pw, right) as u32,
        ph - millionths(ph, bottom) as u32,
    ];
    (cx - i64::from(pw) / 2, cy - i64::from(ph) / 2, pw, ph, crop)
}

/// Copies the `[left, top, right, bottom]` part of `picture`, whose upper left lands at `x`, `y`.
fn blit(out: &mut Frame, picture: &Frame, x: i64, y: i64, [cl, ct, cr, cb]: [u32; 4]) {
    let start = (x + i64::from(cl)).max(0);
    let end = (x + i64::from(cr)).min(i64::from(out.width));
    if start >= end {
        return;
    }
    let bytes = ((end - start) * 4) as usize;
    let lines = (y + i64::from(ct)).max(0)..(y + i64::from(cb)).min(i64::from(out.height));
    for line in lines {
        let from = (((line - y) * i64::from(picture.width) + start - x) * 4) as usize;
        let to = ((line * i64::from(out.width) + start) * 4) as usize;
        out.rgba[to..to + bytes].copy_from_slice(&picture.rgba[from..from + bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::camera::{Focus, Motion, Move};
    use cueframe_core::{Asset, Clip, Media};

    const S: Micros = 1_000_000;

    #[test]
    fn pictures_fit_inside_the_output_without_cropping() {
        // 16:9 into 4:3 letterboxes; portrait into landscape pillarboxes.
        assert_eq!(fit((1920, 1080), (640, 480)), (0, 60, 640, 360));
        assert_eq!(fit((30, 40), (160, 120)), (35, 0, 90, 120));
        assert_eq!(fit((1920, 1080), (1920, 1080)), (0, 0, 1920, 1080));
        // Odd results round down to even sizes and stay centered.
        let (x, y, w, h) = fit((100, 33), (99, 99));
        assert_eq!((w % 2, h % 2), (0, 0));
        assert!(x + w <= 99 && y + h <= 99);
    }

    #[test]
    fn cuts_at_fractional_frame_rates_belong_to_the_next_clip() {
        // 29.97 fps: frame 30 starts 1.001 s in.
        assert_eq!(frame_time(30, 30_000, 1_001), 1_001_000);
        assert_eq!(frame_time(1, 30_000, 1_001), 33_366);
        assert_eq!(frame_time(0, 24_000, 1_001), 0);
        let mut project = Project::new("Cuts");
        let still = |project: &mut Project| {
            let id = Uuid::new_v4();
            project
                .add_asset(Asset {
                    id,
                    name: "Still".into(),
                    kind: AssetKind::Image,
                    file: "still.png".into(),
                    duration_us: None,
                    sound: None,
                })
                .unwrap();
            id
        };
        let (a, b) = (still(&mut project), still(&mut project));
        let video = project.tracks[0].id;
        let cut = frame_time(30, 30_000, 1_001);
        project
            .insert_clip(video, Media::Video, Clip::new(a, 0, 0, cut))
            .unwrap();
        project
            .insert_clip(video, Media::Video, Clip::new(b, cut, 0, S))
            .unwrap();
        let videos = HashMap::new();
        let at = |n| shot_at(&project, &videos, frame_time(n, 30_000, 1_001));
        assert_eq!(at(29), Some(Shot::Still(a, Look::default())));
        assert_eq!(at(30), Some(Shot::Still(b, Look::default())));
        assert_eq!(at(100), Some(Shot::Empty));
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_reference_sequence_renders_the_same_picture_at_any_size() {
        let dir = std::env::temp_dir().join(format!("cueframe-compose-{}", Uuid::new_v4()));
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video");
        std::fs::copy(fixtures.join("vfr-red-green.mp4"), media.join("v.mp4")).unwrap();
        std::fs::copy(fixtures.join("yellow-portrait.png"), media.join("s.png")).unwrap();
        let mut project = Project::new("Reference");
        let add = |project: &mut Project, kind, file: &str, duration_us| {
            let id = Uuid::new_v4();
            project
                .add_asset(Asset {
                    id,
                    name: file.into(),
                    kind,
                    file: file.into(),
                    duration_us,
                    sound: None,
                })
                .unwrap();
            id
        };
        let clip_video = add(&mut project, AssetKind::Video, "v.mp4", Some(S));
        let clip_still = add(&mut project, AssetKind::Image, "s.png", None);
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(clip_video, 0, 0, S))
            .unwrap();
        project
            .insert_clip(track, Media::Video, Clip::new(clip_still, 3 * S / 2, 0, S))
            .unwrap();
        let info = video::probe(&media.join("v.mp4")).unwrap();
        let videos = HashMap::from([(clip_video, Arc::new(info))]);
        let pixel = |frame: &Frame, x: u32, y: u32| {
            let at = ((y * frame.width + x) * 4) as usize;
            [frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2]]
        };
        let near =
            |rgb: [u8; 3], want: [u8; 3]| rgb.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40);
        for size in [(160, 120), (320, 240)] {
            let (w, h) = size;
            let render_at = |t| {
                let shot = shot_at(&project, &videos, t).unwrap();
                render(shot, &project, &dir, &videos, size).unwrap()
            };
            let red = render_at(S / 4);
            assert!(near(pixel(&red, w / 2, h / 2), [255, 0, 0]));
            assert!(near(pixel(&red, w / 2, 1), [0, 0, 0]), "letterboxed");
            let green = render_at(3 * S / 4);
            assert!(near(pixel(&green, w / 2, h / 2), [0, 255, 0]));
            let gap = render_at(5 * S / 4);
            assert!(gap.rgba.chunks(4).all(|p| p == [0, 0, 0, 255]));
            let still = render_at(2 * S);
            assert!(near(pixel(&still, w / 2, h / 2), [255, 255, 0]));
            assert!(near(pixel(&still, 1, h / 2), [0, 0, 0]), "pillarboxed");
            // Rendering again gives the very same bytes.
            assert_eq!(render_at(2 * S).rgba, still.rgba);
        }
        project.tracks[0].clips[1].camera.push(Move {
            focus: Focus {
                x: 0.45,
                y: 0.45,
                width: 0.1,
                height: 0.1,
            },
            motion: Motion::Smooth,
            zoom: 2.,
            start_us: 0,
            arrive_us: S / 2,
            leave_us: S / 2,
            end_us: S,
            dim: 0.,
        });
        for (time, edge) in [(0, 35), (S / 4, 13), (S / 2, 0), (3 * S / 4, 13)] {
            let shot = shot_at(&project, &videos, 3 * S / 2 + time).unwrap();
            for scale in [1, 2] {
                let frame =
                    render(shot, &project, &dir, &videos, (160 * scale, 120 * scale)).unwrap();
                let first = (0..frame.width)
                    .find(|&x| pixel(&frame, x, frame.height / 2)[0] > 200)
                    .unwrap();
                assert!(first.abs_diff(edge * scale) <= 1);
            }
        }
        // A highlight without zoom dims around the focus at any preview size.
        project.tracks[0].clips[1].camera = vec![Move::around(
            Focus {
                x: 0.25,
                y: 0.25,
                width: 0.5,
                height: 0.5,
            },
            1.,
            0.5,
            0,
            S,
        )];
        for scale in [1, 2] {
            let shot = shot_at(&project, &videos, 2 * S).unwrap();
            let frame = render(shot, &project, &dir, &videos, (160 * scale, 120 * scale)).unwrap();
            let inside = pixel(&frame, 80 * scale, 60 * scale);
            assert!(near(inside, [255, 255, 0]), "{inside:?}");
            // Above the focus but on the picture: half as bright.
            let outside = pixel(&frame, 80 * scale, 20 * scale);
            assert!(near(outside, [128, 128, 0]), "{outside:?}");
        }
        // Moved left, halved and cropped on its right: preview and export sizes agree.
        project.tracks[0].clips[1].camera.clear();
        project
            .apply(cueframe_core::Command::ClipPicture {
                track,
                clip: project.tracks[0].clips[1].id,
                picture: cueframe_core::Picture {
                    x: -0.25,
                    y: 0.0,
                    scale: 0.5,
                    crop: cueframe_core::Crop {
                        right: 0.5,
                        ..cueframe_core::Crop::default()
                    },
                },
            })
            .unwrap();
        // Twice as fast: a quarter second in shows the source half a second in, green.
        project
            .apply(cueframe_core::Command::ClipSpeed {
                track,
                clip: project.tracks[0].clips[0].id,
                speed: 2.0,
            })
            .unwrap();
        assert_eq!(project.tracks[0].clips[0].duration_us, S / 2);
        for scale in [1, 2] {
            let size = (160 * scale, 120 * scale);
            let frame = |t| {
                render(
                    shot_at(&project, &videos, t).unwrap(),
                    &project,
                    &dir,
                    &videos,
                    size,
                )
                .unwrap()
            };
            let fast = frame(S / 4 + S / 8);
            assert!(near(pixel(&fast, 80 * scale, 60 * scale), [0, 255, 0]));
            let still = frame(2 * S);
            // The 90-wide portrait fits at 45 wide; centred 40 px left of the middle at 40,
            // only its left half (20 px) shows.
            let lit: Vec<u32> = (0..still.width)
                .filter(|&x| pixel(&still, x, still.height / 2)[0] > 200)
                .collect();
            let (first, last) = (lit[0], *lit.last().unwrap());
            assert!(first.abs_diff(18 * scale) <= 1, "{first}");
            assert!(last.abs_diff(39 * scale) <= 1, "{last}");
            assert!(near(pixel(&still, 80 * scale, 60 * scale), [0, 0, 0]));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
