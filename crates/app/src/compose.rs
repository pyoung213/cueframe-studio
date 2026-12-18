//! Frame composition shared by the preview and offline rendering: what the picture is at a
//! project time, and how it is drawn into an output of a given size. The preview asks for the
//! same composition at a smaller size, so what you see is what renders.

use crate::store;
use crate::video::{self, Frame, VideoInfo};
use cueframe_core::camera::Framing;
use cueframe_core::picture::Placement;
use cueframe_core::{AssetKind, Clip, Micros, Project, TrackKind};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

/// The project canvas until projects carry their own output size.
pub const CANVAS: (u32, u32) = (1920, 1080);

/// How a picture is shown: the camera move at that moment, where the clip places it and the
/// areas it hides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look {
    pub framing: Framing,
    pub placement: Placement,
    pub hidden: Hidden,
    /// During a scene transition: the other picture and how much of each shows.
    pub blend: Option<Blend>,
}

/// One side of a transition, drawn under the shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Layer {
    pub asset: Uuid,
    /// A video frame's presentation time; `None` for a still.
    pub pts: Option<Micros>,
    pub framing: Framing,
    pub placement: Placement,
    pub hidden: Hidden,
}

/// How a shot mixes with black or another picture, in thousandths of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Blend {
    pub weight: u16,
    pub other: Option<(Layer, u16)>,
}

/// The areas hidden at one moment: which clip and source time to read them from, with a
/// fingerprint of the areas so a changed box never reuses a cached picture. A nil clip hides
/// nothing; it keeps every shot small enough to pass by value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hidden {
    clip: Uuid,
    source_us: Micros,
    fingerprint: u64,
}

impl Hidden {
    pub fn new(clip: &cueframe_core::Clip, source_us: Micros) -> Self {
        let areas = clip.hidden_at(source_us);
        if areas.is_empty() {
            return Self::default();
        }
        let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
        for value in areas.iter().flat_map(|a| [a.x, a.y, a.width, a.height]) {
            for byte in value.to_bits().to_le_bytes() {
                fingerprint = (fingerprint ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
        }
        Self {
            clip: clip.id,
            source_us,
            fingerprint,
        }
    }

    /// Paints each area opaque black on a decoded picture, rounding outward so no edge pixel of
    /// what is hidden shows at any size. Fails rather than show a picture whose areas it cannot
    /// find.
    pub fn cover(&self, project: &Project, picture: &mut Frame) -> Result<(), String> {
        let id = self.clip;
        if id.is_nil() {
            return Ok(());
        }
        let clip = project
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .find(|c| c.id == id)
            .ok_or("This picture's hidden areas are missing.")?;
        let (w, h) = (u64::from(picture.width), u64::from(picture.height));
        for area in clip.hidden_at(self.source_us) {
            let low =
                |size: u64, v: f64| ((size as f64 * v).floor().max(0.0) as u64).min(size) as usize;
            let high =
                |size: u64, v: f64| ((size as f64 * v).ceil().max(0.0) as u64).min(size) as usize;
            let (x0, x1) = (low(w, area.x), high(w, area.x + area.width));
            let (y0, y1) = (low(h, area.y), high(h, area.y + area.height));
            for row in y0..y1 {
                let line = row * picture.width as usize;
                for px in &mut picture.rgba.as_chunks_mut::<4>().0[line + x0..line + x1] {
                    *px = [0, 0, 0, 255];
                }
            }
        }
        Ok(())
    }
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

/// The first video clip covering `t`, as [`shot_at`] reads the tracks.
fn clip_at(project: &Project, t: Micros) -> Option<&Clip> {
    project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Video)
        .flat_map(|track| &track.clips)
        .find(|clip| clip.start_us <= t && t < clip.end_us())
}

/// What `clip` shows at `t`, which may fall outside it during a transition: past its end the
/// source plays on (holding its last frame), before its start it holds its first frame.
fn clip_shot(
    project: &Project,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    clip: Option<&Clip>,
    t: Micros,
) -> Option<Shot> {
    let Some(clip) = clip else {
        return Some(Shot::Empty);
    };
    let Some(asset) = project.asset(clip.asset_id) else {
        return Some(Shot::Empty);
    };
    let source = clip.source_at(t);
    // Through a transition the clip's own boxes stay up, so nothing they hide shows.
    let last = (clip.source_in_us + clip.source_len()).saturating_sub(1);
    let look = Look {
        framing: clip.framing(source),
        placement: clip.picture.placement(),
        hidden: Hidden::new(clip, source.clamp(clip.source_in_us, last)),
        blend: None,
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

/// The shot at `t`. Video tracks are read in order and the first clip covering `t` wins; a clip
/// covers its start but not its end, so a cut belongs to the clip after it. During a scene
/// transition the shot carries the other side and the mix. `None` while a video's frame times
/// are still being read.
pub fn shot_at(
    project: &Project,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    t: Micros,
) -> Option<Shot> {
    let Some(window) = project.transition_at(t) else {
        return clip_shot(project, videos, clip_at(project, t), t);
    };
    let (out_weight, in_weight) = window.weights(t);
    let outgoing = clip_shot(project, videos, clip_at(project, window.at_us - 1), t)?;
    let incoming = clip_shot(project, videos, clip_at(project, window.at_us), t)?;
    let mut sides = [(outgoing, out_weight), (incoming, in_weight)];
    // The stronger side is the shot; the other is drawn under it.
    if in_weight > out_weight {
        sides.swap(0, 1);
    }
    let [(shot, weight), (other, other_weight)] = sides;
    let (shot, weight, other) = match (layer(&shot), layer(&other)) {
        (Some(_), other) => (shot, weight, other.map(|l| (l, other_weight))),
        (None, Some(_)) => (other, other_weight, None),
        (None, None) => return Some(Shot::Empty),
    };
    let blend = Blend {
        weight,
        other: other.filter(|(_, w)| *w > 0),
    };
    Some(match shot {
        Shot::Empty => Shot::Empty,
        Shot::Still(asset, look) => Shot::Still(
            asset,
            Look {
                blend: Some(blend),
                ..look
            },
        ),
        Shot::Video(asset, pts, look) => Shot::Video(
            asset,
            pts,
            Look {
                blend: Some(blend),
                ..look
            },
        ),
    })
}

fn layer(shot: &Shot) -> Option<Layer> {
    let (asset, pts, look) = match *shot {
        Shot::Empty => return None,
        Shot::Still(asset, look) => (asset, None, look),
        Shot::Video(asset, pts, look) => (asset, Some(pts), look),
    };
    Some(Layer {
        asset,
        pts,
        framing: look.framing,
        placement: look.placement,
        hidden: look.hidden,
    })
}

/// An empty frame in the project's canvas colour.
fn canvas(project: &Project, width: u32, height: u32) -> Vec<u8> {
    let [r, g, b] = project.brand.background;
    [r, g, b, 255].repeat((width * height) as usize)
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

/// `command` with the sizes of the videos Studio has read filled in, when it reframes the cut.
/// Stills are not read ahead, so a reframe takes them to be the shape of the old canvas.
pub fn with_sources(
    command: cueframe_core::Command,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
) -> cueframe_core::Command {
    match command {
        cueframe_core::Command::Reframe {
            aspect,
            mut sources,
        } => {
            for (id, info) in videos {
                sources.entry(*id).or_insert([info.width, info.height]);
            }
            cueframe_core::Command::Reframe { aspect, sources }
        }
        other => other,
    }
}

/// Composes `shot` into a black `width` × `height` RGBA frame.
pub fn render(
    shot: &Shot,
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    (width, height): (u32, u32),
) -> Result<Frame, String> {
    let mut out = Frame {
        width,
        height,
        rgba: canvas(project, width, height),
    };
    let (Some(main), blend) = (layer(shot), shot_look(shot).and_then(|l| l.blend)) else {
        return Ok(out);
    };
    draw(&mut out, main, project, dir, videos)?;
    let Some(blend) = blend else {
        return Ok(out);
    };
    let mut under = None;
    if let Some((layer, _)) = blend.other {
        let mut frame = Frame {
            width,
            height,
            rgba: canvas(project, width, height),
        };
        draw(&mut frame, layer, project, dir, videos)?;
        under = Some(frame);
    }
    mix(&mut out, blend, under.as_ref());
    Ok(out)
}

fn shot_look(shot: &Shot) -> Option<Look> {
    match *shot {
        Shot::Empty => None,
        Shot::Still(_, look) | Shot::Video(_, _, look) => Some(look),
    }
}

/// Weighs the shot and the picture under it (or black) channel by channel; alpha stays opaque.
fn mix(out: &mut Frame, blend: Blend, under: Option<&Frame>) {
    let (w, uw) = (
        u32::from(blend.weight),
        u32::from(blend.other.map_or(0, |(_, w)| w)),
    );
    let below = under.map(|u| u.rgba.as_slice());
    for (i, byte) in out.rgba.iter_mut().enumerate() {
        // Every fourth byte is alpha, which stays opaque.
        if i % 4 != 3 {
            let other = below.map_or(0, |b| u32::from(b[i]));
            *byte = ((u32::from(*byte) * w + other * uw + 500) / 1000).min(255) as u8;
        }
    }
}

/// Draws one picture into `out` where its framing and placement put it.
fn draw(
    out: &mut Frame,
    layer: Layer,
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
) -> Result<(), String> {
    let (width, height) = (out.width, out.height);
    let asset = project.asset(layer.asset).ok_or("This media is missing.")?;
    let path = store::media_path(dir, asset);
    let size = match (layer.pts, videos.get(&asset.id)) {
        (Some(_), Some(info)) => (info.width, info.height),
        (Some(_), None) => return Err("This video is still being read.".into()),
        (None, _) => video::picture_size(&path)?,
    };
    let (left, top, scaled_width, scaled_height) = layer.framing.pixels(width, height);
    let fitted = fit(size, (scaled_width, scaled_height));
    let (x, y, w, h, crop) = place(fitted, (scaled_width, scaled_height), layer.placement);
    let mut picture = video::decode_picture(&path, layer.pts, w, h)?;
    layer.hidden.cover(project, &mut picture)?;
    blit(out, &picture, x - i64::from(left), y - i64::from(top), crop);
    if let Some((dim, focus)) = layer.framing.dimmed(width, height) {
        darken_outside(out, focus, dim);
    }
    Ok(())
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

/// The point of a picture's source, in fractions of the picture, shown at `at` (fractions of
/// the canvas) under `look`. Lets a box drawn on the preview hide the same content at any
/// zoom, placement or output size.
pub fn picture_point(
    look: &Look,
    canvas: (u32, u32),
    source: (u32, u32),
    at: (f64, f64),
) -> (f64, f64) {
    let (left, top, zoomed_w, zoomed_h) = look.framing.pixels(canvas.0, canvas.1);
    let fitted = fit(source, (zoomed_w, zoomed_h));
    let (x, y, w, h, _) = place(fitted, (zoomed_w, zoomed_h), look.placement);
    let along = |canvas: u32, offset: u32, start: i64, size: u32, fraction: f64| {
        ((fraction * f64::from(canvas) + f64::from(offset) - start as f64) / f64::from(size))
            .clamp(0.0, 1.0)
    };
    (
        along(canvas.0, left, x, w, at.0),
        along(canvas.1, top, y, h, at.1),
    )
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
                render(&shot, &project, &dir, &videos, size).unwrap()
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
                    render(&shot, &project, &dir, &videos, (160 * scale, 120 * scale)).unwrap();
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
            let frame = render(&shot, &project, &dir, &videos, (160 * scale, 120 * scale)).unwrap();
            let inside = pixel(&frame, 80 * scale, 60 * scale);
            assert!(near(inside, [255, 255, 0]), "{inside:?}");
            // Above the focus but on the picture: half as bright.
            let outside = pixel(&frame, 80 * scale, 20 * scale);
            assert!(near(outside, [128, 128, 0]), "{outside:?}");
        }
        // A hidden area stays over the same part of the picture through a zoom, a move and any
        // output size, and nothing under it shows.
        let still_clip = project.tracks[0].clips[1].id;
        project
            .apply(cueframe_core::Command::Redact {
                track,
                clip: still_clip,
                area: Focus {
                    x: 0.25,
                    y: 0.25,
                    width: 0.5,
                    height: 0.5,
                },
                start_us: 3 * S / 2,
                end_us: 5 * S / 2,
            })
            .unwrap();
        for picture in [
            cueframe_core::Picture::default(),
            cueframe_core::Picture {
                x: 0.1,
                scale: 1.5,
                ..cueframe_core::Picture::default()
            },
        ] {
            project.tracks[0].clips[1].picture = picture;
            for scale in [1, 2, 3] {
                let size = (160 * scale, 120 * scale);
                let shot = shot_at(&project, &videos, 2 * S).unwrap();
                let frame = render(&shot, &project, &dir, &videos, size).unwrap();
                let lit: Vec<u32> = (0..frame.width)
                    .filter(|&x| pixel(&frame, x, frame.height / 2)[0] > 100)
                    .collect();
                // Yellow shows either side of the hidden middle, never inside it.
                let gap = lit.windows(2).find(|w| w[1] > w[0] + 1).unwrap();
                let (shown, total) = (lit.len() as f32, (lit.last().unwrap() - lit[0] + 1) as f32);
                assert!((shown / total - 0.5).abs() < 0.05, "{shown}/{total}");
                assert!(gap[1] - gap[0] > 10);
            }
        }
        project.tracks[0].clips[1].picture = cueframe_core::Picture::default();
        project.tracks[0].clips[1].masks.clear();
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
                    &shot_at(&project, &videos, t).unwrap(),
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

    #[test]
    fn a_reframed_portrait_cut_fills_its_frame_where_the_landscape_one_letterboxes() {
        use cueframe_core::Command;
        use cueframe_core::reframe::Aspect;
        let dir = std::env::temp_dir().join(format!("cueframe-reframe-{}", Uuid::new_v4()));
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video");
        std::fs::copy(fixtures.join("rough-cut.mp4"), media.join("v.mp4")).unwrap();
        let mut project = Project::new("Shapes");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "v".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(3 * S),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, S))
            .unwrap();
        let videos =
            HashMap::from([(asset, Arc::new(video::probe(&media.join("v.mp4")).unwrap()))]);
        let corner = |project: &Project| {
            let (w, h) = project.aspect.canvas();
            let shot = shot_at(project, &videos, S / 2).unwrap();
            let frame = render(&shot, project, &dir, &videos, (w / 10, h / 10)).unwrap();
            assert_eq!((frame.width, frame.height), (w / 10, h / 10));
            frame.rgba[..3].to_vec()
        };
        // Shown as it was made, a landscape picture leaves a portrait frame's top black.
        let mut tall = project.clone();
        tall.aspect = Aspect::Portrait;
        assert_eq!(corner(&tall), [0, 0, 0]);
        project
            .apply(with_sources(
                Command::Reframe {
                    aspect: Aspect::Portrait,
                    sources: std::collections::BTreeMap::new(),
                },
                &videos,
            ))
            .unwrap();
        assert!(corner(&project)[0] > 200, "red to the corner");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn transitions_blend_the_same_way_at_any_size_and_leave_cuts_alone() {
        use cueframe_core::Command;
        use cueframe_core::transition::{Kind, Transition};
        let dir = std::env::temp_dir().join(format!("cueframe-transition-{}", Uuid::new_v4()));
        let media = dir.join("media");
        std::fs::create_dir_all(&media).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video");
        // One second each of red, green and blue.
        std::fs::copy(fixtures.join("rough-cut.mp4"), media.join("v.mp4")).unwrap();
        let mut project = Project::new("Transitions");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "v".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(3 * S),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        // Red, then blue, then red again.
        for (start, source) in [(0, 0), (S, 2 * S), (2 * S, 0)] {
            project
                .insert_clip(track, Media::Video, Clip::new(asset, start, source, S))
                .unwrap();
        }
        let mut scene = |name: &str, start, transition| {
            let id = project
                .apply(Command::AddScene {
                    name: name.into(),
                    start_us: start,
                    end_us: start + S,
                    id: None,
                })
                .unwrap()
                .created[0];
            project
                .apply(Command::SceneTransition {
                    scene: id,
                    transition,
                })
                .unwrap();
        };
        let with = |kind| {
            Some(Transition {
                kind,
                duration_us: 4 * S / 10,
                audio: false,
            })
        };
        scene("Red", 0, None);
        scene("Blue", S, with(Kind::Dissolve));
        scene("Red again", 2 * S, with(Kind::FadeBlack));
        let videos =
            HashMap::from([(asset, Arc::new(video::probe(&media.join("v.mp4")).unwrap()))]);
        let centre = |t: Micros, size: (u32, u32)| {
            let shot = shot_at(&project, &videos, t).unwrap();
            let frame = render(&shot, &project, &dir, &videos, size).unwrap();
            let at = ((size.1 / 2 * size.0 + size.0 / 2) * 4) as usize;
            [frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2]]
        };
        let near =
            |rgb: [u8; 3], want: [u8; 3]| rgb.iter().zip(want).all(|(a, b)| a.abs_diff(b) < 40);
        let expected = [
            // Before the dissolve: a plain cut picture.
            (S / 2, [255, 0, 0]),
            // A quarter in: mostly red over the held first frame of blue.
            (9 * S / 10, [191, 0, 64]),
            // Three quarters in: mostly blue over the red clip playing on into green.
            (11 * S / 10, [0, 64, 191]),
            (3 * S / 2, [0, 0, 255]),
            // Through black: half down, black on the boundary, half up.
            (19 * S / 10, [0, 0, 128]),
            (2 * S, [0, 0, 0]),
            (21 * S / 10, [128, 0, 0]),
            (5 * S / 2, [255, 0, 0]),
        ];
        for (t, want) in expected {
            let (small, large) = (centre(t, (160, 120)), centre(t, (320, 240)));
            assert!(near(small, want), "{t}: {small:?} not {want:?}");
            assert!(
                small.iter().zip(large).all(|(a, b)| a.abs_diff(b) <= 2),
                "{t}: sizes differ"
            );
        }
        // A box over all of the first red clip stays up on both sides of the dissolve.
        let first = project.tracks[0].clips[0].id;
        project
            .apply(Command::Redact {
                track,
                clip: first,
                area: cueframe_core::camera::Focus {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                start_us: 0,
                end_us: S,
            })
            .unwrap();
        let centre = |t: Micros| {
            let shot = shot_at(&project, &videos, t).unwrap();
            let frame = render(&shot, &project, &dir, &videos, (160, 120)).unwrap();
            let at = ((60 * 160 + 80) * 4) as usize;
            [frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2]]
        };
        for (t, want) in [
            (S / 2, [0, 0, 0]),
            (9 * S / 10, [0, 0, 64]),
            (11 * S / 10, [0, 0, 191]),
        ] {
            assert!(near(centre(t), want), "hidden {t}: {:?}", centre(t));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_canvas_shows_the_brand_colour_where_no_picture_covers_it() {
        let mut project = Project::new("Canvas");
        project.brand.background = [16, 24, 48];
        let frame = render(
            &Shot::Empty,
            &project,
            Path::new("."),
            &HashMap::new(),
            (64, 36),
        )
        .unwrap();
        assert!(
            frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [16, 24, 48, 255])
        );
    }
}
