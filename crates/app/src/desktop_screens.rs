//! The editor drawn in memory and compared with pictures people reviewed, saved in
//! `crates/app/screens`. Run with `cargo x screens`; `--accept` saves new pictures. Areas are
//! averaged before comparing, so a glyph's edges may shift but a missing control may not.

use super::*;
use desk::{Desk, S, dress, finished_cut};
use iced::Size;

/// Side of the squares whose average colours are compared, in pixels.
const BLOCK: u32 = 16;
/// The most an average may move, out of 255.
const TOLERANCE: f32 = 9.0;
/// How many squares may move further. The smallest button covers more than this.
const STRAY: usize = 2;

struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn average(picture: &Picture, left: u32, top: u32) -> [f32; 3] {
    let mut sum = [0.0_f32; 3];
    let mut count = 0.0_f32;
    for y in top..(top + BLOCK).min(picture.height) {
        for x in left..(left + BLOCK).min(picture.width) {
            let at = ((y * picture.width + x) * 4) as usize;
            for (sum, value) in sum.iter_mut().zip(&picture.rgba[at..at + 3]) {
                *sum += f32::from(*value);
            }
            count += 1.0;
        }
    }
    sum.map(|sum| sum / count.max(1.0))
}

/// The squares that differ, by their top-left corner.
fn differences(now: &Picture, before: &Picture) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    for top in (0..now.height).step_by(BLOCK as usize) {
        for left in (0..now.width).step_by(BLOCK as usize) {
            let (a, b) = (average(now, left, top), average(before, left, top));
            if a.iter().zip(b).any(|(a, b)| (a - b).abs() > TOLERANCE) {
                found.push((left, top));
            }
        }
    }
    found
}

fn save(path: &std::path::Path, picture: &Picture) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    ::image::save_buffer(
        path,
        &picture.rgba,
        picture.width,
        picture.height,
        ::image::ColorType::Rgba8,
    )
    .unwrap();
}

/// Marks each differing square with a red outline.
fn marked(picture: &Picture, blocks: &[(u32, u32)]) -> Picture {
    let mut rgba = picture.rgba.clone();
    for &(left, top) in blocks {
        for step in 0..BLOCK {
            for (x, y) in [
                (left + step, top),
                (left + step, top + BLOCK - 1),
                (left, top + step),
                (left + BLOCK - 1, top + step),
            ] {
                if x < picture.width && y < picture.height {
                    let at = ((y * picture.width + x) * 4) as usize;
                    rgba[at..at + 4].copy_from_slice(&[255, 40, 40, 255]);
                }
            }
        }
    }
    Picture { rgba, ..*picture }
}

fn compare(name: &str, desk: &mut Desk, scale: f32) -> Result<(), String> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let (width, height, rgba) = desk.picture(scale);
    let now = Picture {
        width,
        height,
        rgba,
    };
    let first = now.rgba[..4].to_vec();
    if now.rgba.chunks(4).all(|pixel| pixel == first) {
        return Err(format!("{name}: nothing was drawn"));
    }
    let failed = root.join("../../target/screens");
    if !cfg!(target_os = "macos") {
        // Fonts differ too much between systems to share pictures; drawing is still checked.
        save(&failed.join(format!("{name}.png")), &now);
        println!("{name}: SKIPPED comparing, the saved pictures are from macOS");
        return Ok(());
    }
    let saved = root.join("screens").join(format!("{name}.png"));
    if std::env::var("CUEFRAME_SCREENS").is_ok_and(|mode| mode == "accept") {
        save(&saved, &now);
        println!("{name}: saved");
        return Ok(());
    }
    let before = ::image::open(&saved)
        .map_err(|error| format!("{name}: no saved picture to compare with: {error}"))?
        .into_rgba8();
    let before = Picture {
        width: before.width(),
        height: before.height(),
        rgba: before.into_raw(),
    };
    if (before.width, before.height) != (width, height) {
        return Err(format!("{name}: the picture changed size"));
    }
    let moved = differences(&now, &before);
    if moved.len() <= STRAY {
        println!("{name}: matches");
        return Ok(());
    }
    save(&failed.join(format!("{name}.png")), &marked(&now, &moved));
    Err(format!(
        "{name}: {} areas changed; see target/screens/{name}.png",
        moved.len()
    ))
}

fn track_at(desk: &Desk, index: usize) -> uuid::Uuid {
    desk.studio.session.project().tracks[index].id
}

const DEVICES: [(&str, cueframe_core::Stage); 3] = [
    ("device-eq", cueframe_core::Stage::Equalizer),
    ("device-compressor", cueframe_core::Stage::Compressor),
    ("device-delay", cueframe_core::Stage::Delay),
];

/// Some noise being taken out of the track whose rack is open.
fn open_cleaning(desk: &mut Desk) {
    let clips = desk.studio.session.project().tracks[1].clips.clone();
    for pcm in clips
        .iter()
        .filter_map(|c| desk.studio.audio.get(&c.asset_id))
    {
        pcm.restoration();
    }
    desk.apply(vec![
        Message::Device(devices::Action::Open(None)),
        Message::Cleaning(cleaning::Action::Open(true)),
        Message::Cleaning(cleaning::Action::Noise(0.6)),
        Message::AdjustDone,
    ]);
}

/// A saved sound being heard on the track whose rack is open.
fn open_saved_chains(desk: &mut Desk) {
    desk.apply(vec![
        Message::Cleaning(cleaning::Action::Open(false)),
        Message::Chains(chains::Action::Open),
        Message::Chains(chains::Action::Name("Close mic".into())),
        Message::Chains(chains::Action::Save),
    ]);
    desk.click("Close mic");
}

/// Air bent on the first line from its knob, with the rack following the curve.
fn knob_automation() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    let line = desk.lane_point(1, 2 * S, 45.0);
    desk.click_at(line);
    desk.click("Track mix");
    let knob = desk.at("Air").center() - iced::Vector::new(0.0, 30.0);
    desk.right_click(knob);
    let at = desk.studio.selected.unwrap();
    let point = |source_us, level, bend| cueframe_core::GainPoint {
        source_us,
        level,
        bend,
    };
    let points = vec![
        point(0, 0.5, 0.5),
        point(2 * S, 1.0, 0.0),
        point(4 * S, 0.5, 0.0),
    ];
    desk.studio.set_curve(at, Parameter::Air, points);
    desk.studio.playhead = 2 * S;
    desk
}

/// Music cut at 9 s and crossfaded, its later part chosen.
fn crossfaded() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    let music = desk.lane_point(2, 13 * S, 45.0);
    desk.click_at(music);
    desk.studio.playhead = 9 * S;
    desk.typed("s");
    let music = desk.lane_point(2, 13 * S, 45.0);
    desk.click_at(music);
    desk.studio.playhead = 10 * S;
    desk.typed("c");
    let cut = desk.lane_point(2, 9 * S, 29.0);
    desk.drag(
        cut + iced::Vector::new(14.0, 0.0),
        &[cut + iced::Vector::new(60.0, 0.0)],
    );
    desk.click("Clip");
    desk
}

/// The export workspace over the finished cut with a marked stretch, its media at hand.
fn delivering(size: Size) -> Desk {
    let mut desk = Desk::new(finished_cut(), size);
    for asset in desk.studio.session.project().assets.clone() {
        if asset.kind == cueframe_core::AssetKind::Video {
            let info = video::VideoInfo {
                width: 1920,
                height: 1080,
                duration_us: 20 * S,
                frames: vec![0],
                has_audio: false,
            };
            desk.studio.videos.insert(asset.id, Arc::new(info));
        } else {
            let pcm = media::Pcm::new(vec![[0.1; 2]; 480]);
            desk.studio.audio.insert(asset.id, Arc::new(pcm));
        }
    }
    desk.studio.marks = (Some(5 * S), Some(6 * S));
    desk.click("Export");
    desk.studio.delivery.pretend_ready();
    desk
}

/// A corrected caption being edited over the northern lights, with a correction left over.
fn captioning(size: Size) -> Desk {
    let mut project = desk::caption_cut();
    let cues = project.captions().0;
    let mut gone = cues[1].key;
    gone.words += 1;
    for (key, text) in [
        (cues[1].key, "The sky is waking up."),
        (gone, "Just waking up now."),
    ] {
        let text = Some(text.to_owned());
        project
            .apply(cueframe_core::Command::CaptionText { key, text })
            .unwrap();
    }
    let mut desk = Desk::new(project, size);
    desk.studio.speech = SpeechModel::Installed;
    desk.apply(vec![
        Message::Captions(captions::Action::Open),
        Message::Seek(15 * S),
    ]);
    // A made-up evening sky under the real caption.
    let (width, height) = (960, 540);
    let sky = |y: u32| [12, (30 + y / 12) as u8, (52 + y / 9) as u8, 255];
    let mut frame = video::Frame {
        width,
        height,
        rgba: (0..height)
            .flat_map(|y| sky(y).repeat(width as usize))
            .collect(),
    };
    let (text, style) = desk.studio.preview_caption().unwrap();
    burn::caption(&mut frame, &text, style, None);
    let shot = compose::Shot::Empty;
    let look = (shot, Some((text, style)), (None, [0; 3]), (width, height));
    let handle = iced::widget::image::Handle::from_rgba(width, height, frame.rgba);
    desk.studio.frame = Some((look, handle));
    desk
}

/// About, with a newer build installed over the running one.
/// A line placed, one refused, one being spoken and one behind it, with an export under way.
fn working(size: Size) -> Desk {
    let mut desk = Desk::new(finished_cut(), size);
    crate::activity_tests::busy(&mut desk.studio);
    let project = desk.studio.session.project().clone();
    desk.studio.delivery.pretend_running(&project);
    desk.studio.activity.open = true;
    desk
}

/// The delivery and names of the whole project, with a voice that can't take direction.
fn said(size: Size) -> Desk {
    use cueframe_core::{Command, Delivery, Pronunciation, performance::INSTRUCTION};
    let mut desk = crate::direction::tests::directing(size, &[INSTRUCTION, "calm"]);
    let rule = |word: &str, say: &str| Pronunciation {
        word: word.into(),
        say: say.into(),
        match_case: false,
    };
    desk.studio.command(Command::SetDelivery {
        delivery: Delivery::presets()[0].1.clone(),
    });
    desk.studio.command(Command::SetPronunciations {
        pronunciations: vec![rule("Siobhan", "shi-VAWN"), rule("Tromsø", "TROOM-suh")],
    });
    desk
}

fn about() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    desk.studio.pretend_installed();
    desk.studio.page = crate::Page::Settings(crate::Section::About);
    desk
}

/// The open project with a portrait cut and two checkpoints, and others to open.
fn projects() -> Desk {
    use crate::store::{Checkpoint, Cut, Listed};
    use cueframe_core::reframe::Aspect;
    use std::time::{Duration, SystemTime};
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let ago = |hours: u64| SystemTime::now() - Duration::from_secs(hours * 3_600 + 60);
    let studio = &mut desk.studio;
    let listed = |title: &str, dir, hours, seconds, cut: Option<&str>| Listed {
        dir,
        title: title.into(),
        modified: ago(hours),
        duration_us: seconds * S,
        cut: cut.map(str::to_owned),
        problem: None,
    };
    studio.projects = vec![
        listed(
            "After Dark · North Shore",
            studio.session.dir().into(),
            0,
            18,
            None,
        ),
        listed("Harbor nights", "harbor".into(), 5, 94, Some("Portrait")),
        listed("Winter diary", "winter".into(), 80, 312, None),
    ];
    let cut = |id, title: &str, main, aspect, hours| Cut {
        id,
        title: title.into(),
        main,
        aspect,
        duration_us: 18 * S,
        modified: ago(hours),
    };
    let open = studio.session.project().id;
    studio.cuts = vec![
        cut(open, "After Dark · North Shore", true, Aspect::Landscape, 0),
        cut(
            uuid::Uuid::new_v4(),
            "After Dark for phones",
            false,
            Aspect::Portrait,
            3,
        ),
    ];
    let since = |when: SystemTime| when.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let checkpoint = |name: &str, hours| Checkpoint {
        id: uuid::Uuid::new_v4(),
        name: name.into(),
        created_unix_s: since(ago(hours)).as_secs(),
    };
    studio.checkpoints = vec![
        checkpoint("Before the music", 2),
        checkpoint("First draft", 30),
    ];
    studio.page = crate::Page::Projects;
    desk
}

/// Every command, with what can't run yet and why.
fn commands() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    desk.apply(vec![Message::Act(crate::palette::Act::Commands)]);
    desk
}

/// Two files gone, one with a file that may be it.
fn missing() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    desk.studio.pretend_missing();
    desk.apply(vec![
        Message::Page(crate::Page::Media),
        Message::Seek(8 * S),
    ]);
    desk
}

/// Quitting while the last change could not be saved.
fn not_saved() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    desk.studio.session.fail_saves(true);
    let track = track_at(&desk, 2);
    let mute = cueframe_core::Command::Mute { track, muted: true };
    desk.studio.command(mute);
    desk.apply(vec![Message::Close]);
    desk
}

/// The export line, while the file is made or when its place can't be written.
fn exporting(failed: bool) -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let project = desk.studio.session.project().clone();
    desk.studio.delivery.pretend_running(&project);
    if failed {
        let full = "The disk is full. Free some space and try again, or choose another place.";
        let trouble = (delivery::Trouble::Full, full);
        desk.studio.delivery.pretend_ended(Some(trouble));
    }
    desk
}

type Made = (&'static str, fn() -> Desk);

/// Pictures that need nothing from the ones before them.
const MADE: [Made; 17] = [
    ("knob-automation", knob_automation),
    ("crossfade", crossfaded),
    ("not-saved", not_saved),
    ("missing", missing),
    ("commands", commands),
    ("projects", projects),
    ("about", about),
    ("activity", || working(Size::new(1280.0, 800.0))),
    ("activity-smallest", || working(layout::SMALLEST)),
    ("captions", || captioning(Size::new(1440.0, 900.0))),
    ("captions-smallest", || captioning(layout::SMALLEST)),
    ("export", || delivering(Size::new(1280.0, 800.0))),
    ("export-smallest", || delivering(layout::SMALLEST)),
    ("export-running", || exporting(false)),
    ("export-failed", || exporting(true)),
    ("how-its-said", || said(Size::new(1440.0, 1250.0))),
    ("how-its-said-smallest", || said(layout::SMALLEST)),
];

#[test]
#[ignore = "slow; run with cargo x screens"]
fn the_editor_looks_as_reviewed() {
    let laptop = Size::new(1280.0, 800.0);
    let mut problems = Vec::new();
    let mut check = |name: &str, desk: &mut Desk, scale| {
        dress(desk);
        problems.extend(compare(name, desk, scale).err());
    };

    check(
        "empty",
        &mut Desk::new(Project::new("Untitled project"), laptop),
        1.0,
    );

    let mut desk = Desk::new(finished_cut(), laptop);
    check("editor", &mut desk, 1.0);
    let line = desk.lane_point(1, 14 * S, 30.0);
    desk.click_at(line);
    check("selected-line", &mut desk, 1.0);
    let mut mixing = Desk::new(finished_cut(), laptop);
    let voice = mixing.studio.session.project().tracks[1].id;
    mixing.apply(vec![
        Message::TrackEditor(Some(voice)),
        Message::TrackEffects(
            voice,
            Some(cueframe_core::Effects::new(cueframe_core::Preset::Podcast)),
        ),
    ]);
    check("voice-rack", &mut mixing, 1.0);
    desk.click("Automation");
    check("automation-2x", &mut desk, 2.0);

    // Fades are set and bent on the waveform; their shape stays after the clip is deselected.
    let mut desk = Desk::new(finished_cut(), laptop);
    let track = desk.studio.session.project().tracks[2].id;
    for (edge, length_us, bend) in [(Edge::In, 2 * S, 0.0), (Edge::Out, 3 * S, -0.6)] {
        let clip = desk.studio.session.project().tracks[2].clips[0].clone();
        let points = clip.with_fade(edge, Fade { length_us, bend }).unwrap();
        desk.studio.set_curve(
            ClipRef {
                track,
                clip: clip.id,
            },
            Parameter::Volume,
            points,
        );
    }
    let voice = desk.lane_point(1, 2 * S, 45.0);
    desk.click_at(voice);
    desk.hover(voice + iced::Vector::new(0.0, timeline::LANE_H));
    check("fades", &mut desk, 1.0);

    let mut desk = Desk::new(finished_cut(), laptop);
    let line = desk.lane_point(1, 14 * S, 30.0);
    desk.right_click(line);
    check("clip-menu", &mut desk, 1.0);
    desk.click("Show automation");
    desk.click("Pan");
    let middle = desk.lane_point(1, 15 * S, 29.0 + 49.5);
    desk.drag(middle, &[middle - iced::Vector::new(0.0, 25.0)]);
    check("automation-point", &mut desk, 1.0);

    // A start being trimmed onto the playhead, zoomed in, on a taller track.
    let mut desk = Desk::new(finished_cut(), laptop);
    desk.studio.heights.set(track_at(&desk, 1), 140.0);
    desk.studio.seek(8 * S);
    desk.studio.scale.px_per_s = 220.0;
    desk.studio.scale.scroll = 220.0 * 5.5;
    let edge = desk.lane_point(1, 7 * S, 60.0) + iced::Vector::new(2.0, 0.0);
    desk.press_down(edge);
    desk.hover(edge + iced::Vector::new(216.0, 0.0));
    check("trimming", &mut desk, 1.0);

    // Two lines chosen together, being copied later.
    let mut desk = Desk::new(finished_cut(), laptop);
    let gap = desk.lane_point(1, 6 * S, 30.0);
    let end = desk.lane_point(1, 13 * S + S / 2, 50.0);
    desk.drag(gap, &[gap + iced::Vector::new(30.0, 4.0), end]);
    let line = desk.lane_point(1, 14 * S, 45.0);
    desk.press_down(line);
    desk.hold(iced::keyboard::Modifiers::ALT);
    desk.hover(line + iced::Vector::new(440.0, 0.0));
    check("copying-clips", &mut desk, 1.0);

    for (name, stage) in DEVICES {
        mixing.apply(vec![Message::Rack(rack::Action::Add(stage))]);
        mixing.apply(vec![Message::Device(devices::Action::Open(Some(stage)))]);
        check(name, &mut mixing, 1.0);
    }
    open_cleaning(&mut mixing);
    check("noise-and-breaths", &mut mixing, 1.0);
    open_saved_chains(&mut mixing);
    check("saved-chains", &mut mixing, 1.0);

    // A marked phrase repeating; exports still run to the end.
    let mut desk = Desk::new(finished_cut(), laptop);
    desk.studio.marks = (Some(7 * S), Some(11 * S));
    desk.click("Loop");
    check("looping", &mut desk, 1.0);

    let mut desk = Desk::new(finished_cut(), laptop);
    desk.click("Media");
    check("media", &mut desk, 1.0);
    desk.click("Narration");
    check("narration", &mut desk, 1.0);

    for (name, make) in MADE {
        check(name, &mut make(), 1.0);
    }

    let mut desk = Desk::new(finished_cut(), layout::SMALLEST);
    desk.studio.notice = Some("The voice engine did not answer.".into());
    check("smallest", &mut desk, 1.0);

    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_missing_button_is_a_difference_and_a_softer_edge_is_not() {
    let plain = Picture {
        width: 160,
        height: 96,
        rgba: [24, 27, 33, 255].repeat(160 * 96),
    };
    let draw = |left: u32, edge: u8| {
        let mut rgba = plain.rgba.clone();
        for y in 20..50 {
            for x in left..left + 60 {
                let value = if x == left { edge } else { 200 };
                let at = ((y * 160 + x) * 4) as usize;
                rgba[at..at + 3].fill(value);
            }
        }
        Picture { rgba, ..plain }
    };
    let button = draw(40, 200);
    assert!(differences(&draw(40, 120), &button).len() <= STRAY);
    assert!(differences(&plain, &button).len() > STRAY);
}
