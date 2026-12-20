//! Deliveries made for real: files written, read back and compared with what was promised.

use super::*;
use crate::render::tests::{mixed_project, probe};
use crate::{Clip, Micros, session::Session};
use cueframe_core::align::{Heard, align};

const S: Micros = 1_000_000;

/// The one-second film with its tone narrated over it, "Look" at 0.2 s and "north" at 0.6 s.
fn studio(dir: &Path) -> Studio {
    let (mut project, videos, audio) = mixed_project(dir);
    let sound = *audio.keys().next().unwrap();
    let voice = project.tracks[1].id;
    project
        .insert_clip(voice, Media::Audio, Clip::new(sound, 0, 0, S))
        .unwrap();
    let heard = [("Look", 200_000), ("north", 600_000)].map(|(word, start_us)| Heard {
        word: word.into(),
        start_us,
        end_us: start_us + 300_000,
    });
    let alignment = cueframe_core::align::Alignment {
        text: "Look north".into(),
        fingerprint: "f".into(),
        words: align("Look north", &heard),
    };
    project.set_alignment(sound, alignment).unwrap();
    let mut studio = Studio::with_session(Session::new(dir.to_path_buf(), project));
    (studio.videos, studio.audio) = (videos, audio);
    studio
}

fn folder() -> PathBuf {
    std::env::temp_dir().join(format!("cueframe-delivery-{}", Uuid::new_v4()))
}

/// Does the export in progress to its end.
fn finish(studio: &mut Studio) {
    let export = studio.delivery.export.as_ref().unwrap();
    let (plan, path) = (export.plan.clone(), export.path.clone());
    let result = plan.write(&path, &export.progress);
    let result = result.map_err(|reason| trouble(&plan, reason));
    let _ = studio.delivery_action(Action::Finished(result));
}

fn pick(studio: &mut Studio, choices: Choices, path: &Path) {
    let _ = studio.delivery_action(Action::Choose(choices));
    let plan = Arc::new(studio.plan());
    assert_eq!(studio.blocker(&plan), None);
    // Dropped unrun: `finish` does the work where the test can wait for it.
    let _ = studio.delivery_action(Action::Picked(plan, Some(path.to_path_buf())));
}

fn state(studio: &Studio) -> &State {
    &studio.delivery.export.as_ref().unwrap().state
}

#[test]
fn full_and_marked_deliveries_are_as_long_as_promised_with_captions_on_time() {
    let dir = folder();
    let mut studio = studio(&dir);
    studio.marks = (Some(300_000), Some(800_000));
    let usual = Choices::usual(studio.session.project());
    assert_eq!(usual.format, Format::Video);
    let captions = Captions::Beside(Text::Srt);
    for (marked, frames, first) in [
        (false, 30, "00:00:00,200 -->"),
        (true, 15, "00:00:00,000 -->"),
    ] {
        let path = dir.join(format!("out-{marked}.webm"));
        let choices = Choices {
            marked,
            captions,
            ..usual
        };
        pick(&mut studio, choices, &path);
        finish(&mut studio);
        assert!(
            matches!(state(&studio), State::Done),
            "{:?}",
            state(&studio)
        );
        let about = probe(&path);
        let streams = about["streams"].as_array().unwrap();
        let picture = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
        assert_eq!(
            (&picture["width"], &picture["height"]),
            (&1920.into(), &1080.into())
        );
        assert_eq!(picture["nb_read_frames"], frames.to_string());
        let starts: Vec<f64> = streams
            .iter()
            .map(|s| s["start_time"].as_str().unwrap().parse().unwrap())
            .collect();
        assert!((starts[0] - starts[1]).abs() < 0.01, "{starts:?}");
        let length: f64 = about["format"]["duration"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let wanted = f64::from(frames) / 30.0;
        assert!(
            (length - wanted).abs() < 1.0 / 30.0,
            "{length} for {wanted}"
        );
        let srt = std::fs::read_to_string(path.with_extension("srt")).unwrap();
        assert!(srt.contains(first), "{srt}");
        assert!(!srt.contains("00:00:01"), "past the end: {srt}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_marked_sound_holds_only_the_chosen_track_and_its_exact_size() {
    let dir = folder();
    let mut studio = studio(&dir);
    studio.marks = (Some(250_000), Some(750_000));
    let voice = studio.session.project().tracks[1].id;
    let choices = Choices {
        format: Format::Sound,
        marked: true,
        scope: Scope::Track(voice),
        ..Choices::usual(studio.session.project())
    };
    let path = dir.join("voice.wav");
    pick(&mut studio, choices, &path);
    let promised = studio.plan().bytes().unwrap();
    // What happens to the project after that doesn't reach the file.
    let expected = mixer::mix_frames(
        studio.session.project(),
        &studio.audio,
        Some(voice),
        (250_000, 750_000),
        &jobs::Progress::default(),
    )
    .unwrap();
    let cut = cueframe_core::Command::Mute {
        track: voice,
        muted: true,
    };
    studio.command(cut);
    finish(&mut studio);
    assert!(
        matches!(state(&studio), State::Done),
        "{:?}",
        state(&studio)
    );
    let written: Vec<f32> = hound::WavReader::open(&path)
        .unwrap()
        .into_samples::<f32>()
        .map(Result::unwrap)
        .collect();
    let same = written.iter().zip(expected.iter().flatten());
    assert!(same.clone().all(|(a, b)| a.to_bits() == b.to_bits()));
    assert_eq!(written.len(), expected.len() * 2);
    assert!(expected.iter().any(|frame| frame[0].abs() > 0.01));
    let size = std::fs::metadata(&path).unwrap().len();
    assert!(size.abs_diff(promised) < 64, "{size} for {promised}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn canceling_keeps_the_old_file_and_trying_again_needs_no_choices() {
    let dir = folder();
    let mut studio = studio(&dir);
    let path = dir.join("cut.webm");
    std::fs::write(&path, b"the old one").unwrap();
    let choices = Choices {
        fps: 60,
        captions: Captions::Burned,
        ..Choices::usual(studio.session.project())
    };
    pick(&mut studio, choices, &path);
    assert!(studio.delivery.running());
    std::thread::scope(|scope| {
        let progress = studio.delivery.export.as_ref().unwrap().progress.clone();
        scope.spawn(move || {
            while progress.fraction() < 0.1 {
                std::thread::yield_now();
            }
            progress.cancel();
        });
        finish(&mut studio);
    });
    assert!(matches!(state(&studio), State::Canceled));
    assert_eq!(std::fs::read(&path).unwrap(), b"the old one");
    assert!(!path.with_extension("webm.part").exists());
    let _ = studio.delivery_action(Action::Retry);
    finish(&mut studio);
    assert!(matches!(state(&studio), State::Done));
    let about = probe(&path);
    let streams = about["streams"].as_array().unwrap();
    let picture = streams.iter().find(|s| s["codec_type"] == "video").unwrap();
    assert_eq!(picture["nb_read_frames"], "60");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn another_project_does_not_claim_the_export_as_its_own() {
    let size = iced::Size::new(1280.0, 800.0);
    let dir = folder();
    let mut desk = crate::desk::Desk::new(Project::new("Other"), size);
    let made = studio(&dir);
    (desk.studio.videos, desk.studio.audio) = (made.videos.clone(), made.audio.clone());
    desk.studio
        .session
        .open(dir.clone(), made.session.project().clone());
    let choices = Choices {
        format: Format::Captions(Text::Vtt),
        ..Choices::usual(desk.studio.session.project())
    };
    pick(&mut desk.studio, choices, &dir.join("words.vtt"));
    finish(&mut desk.studio);
    let said = |desk: &mut crate::desk::Desk| {
        let all = desk.survey();
        let line = all.iter().find(|f| f.name.contains("Exported words.vtt"));
        line.map(|f| f.name.clone())
    };
    assert!(said(&mut desk).unwrap().starts_with("Exported"));
    desk.studio
        .session
        .open(folder(), Project::new("Elsewhere"));
    assert!(said(&mut desk).unwrap().starts_with("From Mixed: "));
    desk.click("Dismiss");
    assert_eq!(said(&mut desk), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failures_say_what_would_help_and_never_claim_a_file() {
    let dir = folder();
    let mut studio = studio(&dir);
    let usual = Choices::usual(studio.session.project());
    let sound = Choices {
        format: Format::Sound,
        ..usual
    };
    // A file where the folder should be.
    let place = dir.join("media").join("v.wav").join("cut.wav");
    pick(&mut studio, sound, &place);
    finish(&mut studio);
    assert!(
        matches!(state(&studio), State::Failed(Trouble::Place, _)),
        "{:?}",
        state(&studio)
    );
    let plan = studio.plan();
    let full = "Could not write the export: No space left on device (os error 28)";
    assert_eq!(trouble(&plan, full.into()).0, Trouble::Full);
    assert_eq!(trouble(&plan, "Something else".into()).0, Trouble::Other);

    // Nothing to write is never written.
    let _ = studio.delivery_action(Action::Choose(Choices {
        format: Format::Captions(Text::Srt),
        marked: true,
        ..usual
    }));
    studio.marks = (Some(0), Some(100_000));
    let plan = studio.plan();
    assert!(studio.blocker(&plan).unwrap().contains("No captions"));
    let nothing = dir.join("nothing.srt");
    assert!(plan.write(&nothing, &jobs::Progress::default()).is_err());
    assert!(!nothing.exists());

    // Without an encoder, video waits but sound still works.
    studio.delivery.encoder = Some(Err("FFmpeg is not installed.".into()));
    let _ = studio.delivery_action(Action::Choose(usual));
    assert!(studio.blocker(&studio.plan()).unwrap().contains("FFmpeg"));
    let _ = studio.delivery_action(Action::Choose(sound));
    assert_eq!(studio.blocker(&studio.plan()), None);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_name_for_a_format_studio_does_not_write_never_holds_another() {
    let dir = folder();
    let mut studio = studio(&dir);
    let usual = Choices::usual(studio.session.project());
    for (format, real) in [(Format::Video, "cut.webm"), (Format::Sound, "cut.wav")] {
        pick(
            &mut studio,
            Choices { format, ..usual },
            &dir.join("cut.mp4"),
        );
        assert_eq!(
            studio.delivery.alternative.as_ref().unwrap().1,
            dir.join(real)
        );
        assert!(!studio.delivery.running());
        let _ = studio.delivery_action(Action::AcceptFormat(true));
        finish(&mut studio);
        assert!(matches!(state(&studio), State::Done));
        assert!(dir.join(real).exists() && !dir.join("cut.mp4").exists());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn declining_an_mp4_alternative_or_overwrite_keeps_both_files() {
    let dir = folder();
    let mut studio = studio(&dir);
    let usual = Choices::usual(studio.session.project());
    let requested = dir.join("film.MP4");
    let alternative = dir.join("film.webm");
    std::fs::write(&requested, "source").unwrap();
    std::fs::write(&alternative, "previous").unwrap();
    pick(&mut studio, usual, &requested);
    let _ = studio.delivery_action(Action::AcceptFormat(false));
    assert!(studio.delivery.alternative.is_none() && studio.delivery.export.is_none());
    pick(&mut studio, usual, &requested);
    let _ = studio.delivery_action(Action::AcceptFormat(true));
    assert!(studio.delivery.replacing.is_some() && studio.delivery.export.is_none());
    let _ = studio.delivery_action(Action::Replace(false));
    assert_eq!(std::fs::read(&requested).unwrap(), b"source");
    assert_eq!(std::fs::read(&alternative).unwrap(), b"previous");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_the_dialog_did_not_ask_about_are_asked_about_here() {
    let dir = folder();
    let mut studio = studio(&dir);
    let old = dir.join("cut.vtt");
    std::fs::write(&old, "mine").unwrap();
    let choices = Choices {
        format: Format::Sound,
        captions: Captions::Beside(Text::Vtt),
        ..Choices::usual(studio.session.project())
    };
    pick(&mut studio, choices, &dir.join("cut"));
    assert!(studio.delivery.replacing.is_some() && studio.delivery.export.is_none());
    let _ = studio.delivery_action(Action::Replace(false));
    assert_eq!(std::fs::read(&old).unwrap(), b"mine");
    pick(&mut studio, choices, &dir.join("cut"));
    let _ = studio.delivery_action(Action::Replace(true));
    finish(&mut studio);
    assert!(dir.join("cut.wav").exists());
    assert!(std::fs::read_to_string(old).unwrap().starts_with("WEBVTT"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_corrected_caption_looks_the_same_in_the_preview_and_the_video() {
    let dir = folder();
    let mut studio = studio(&dir);
    let key = studio.session.project().captions().0[0].key;
    for command in [
        cueframe_core::Command::CaptionText {
            key,
            text: Some("Northern lights,\nover the bay".into()),
        },
        cueframe_core::Command::CaptionStyle {
            style: cueframe_core::captions::Style {
                burn_in: true,
                preset: cueframe_core::captions::Preset::Large,
                ..Default::default()
            },
        },
    ] {
        studio.command(command);
    }
    studio.playhead = 500_000;
    studio.refresh_captions();
    let project = studio.session.project().clone();
    let shot = crate::compose::shot_at(&project, &studio.videos, 500_000).unwrap();
    let look = |caption| (shot, caption, (None, [0; 3]), (960, 540));
    let with = look(studio.preview_caption());
    let preview = crate::draw_look(&with, &project, &dir, &studio.videos).unwrap();
    let plain = crate::draw_look(&look(None), &project, &dir, &studio.videos).unwrap();

    let path = dir.join("cut.webm");
    let usual = Choices::usual(&project);
    assert_eq!(usual.captions, Captions::Burned);
    pick(&mut studio, usual, &path);
    finish(&mut studio);
    let info = video::probe(&path).unwrap();
    let video = video::frame_at(&path, &info, 500_000, 960).unwrap();
    assert_eq!((video.width, video.height), (960, 540));
    let apart = |other: &video::Frame| {
        let pairs = other.rgba.iter().zip(&video.rgba);
        pairs.map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / video.rgba.len() as f64
    };
    let (same, without) = (apart(&preview), apart(&plain));
    assert!(
        same < 3.0 && without > same * 2.0,
        "{same} with the caption, {without} without"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mp4_needs_a_successful_probe_and_a_matching_plan() {
    let dir = folder();
    let mut studio = studio(&dir);
    let webm = studio.plan();
    let _ = studio.delivery_action(Action::Encoder(Ok(()), true));
    assert_eq!(studio.plan().format(), Format::Mp4);
    let _ = studio.delivery_action(Action::Encoder(Ok(()), false));
    let path = dir.join("video.mp4");
    assert!(webm.write(&path, &jobs::Progress::default()).is_err());
    assert!(!path.exists());
    let settings = Choices {
        format: Format::Mp4,
        ..Choices::usual(studio.session.project())
    };
    let _ = studio.delivery_action(Action::Choose(settings));
    assert!(studio.blocker(&studio.plan()).unwrap().contains("WebM"));
    let _ = studio.delivery_action(Action::Encoder(Ok(()), true));
    assert!(studio.blocker(&studio.plan()).is_none());
    assert_eq!(
        Path::new(&studio.plan().file_name()).extension().unwrap(),
        "mp4"
    );
    assert!(studio.plan().summary().contains("H.264 and AAC"));
    std::fs::write(&path, "original").unwrap();
    let canceled = jobs::Progress::default();
    canceled.cancel();
    assert!(studio.plan().write(&path, &canceled).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    let _ = studio.delivery_action(Action::Encoder(Ok(()), false));
    assert_eq!(studio.plan().format(), Format::Video);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn mp4_on_an_available_mac_preserves_timing_and_captions() {
    if !video::mp4_available() {
        eprintln!("No working system MP4 encoder in this session");
        return;
    }
    let dir = folder();
    let mut studio = studio(&dir);
    let _ = studio.delivery_action(Action::Encoder(Ok(()), true));
    studio.marks = (Some(300_000), Some(800_000));
    let choices = Choices {
        format: Format::Mp4,
        marked: true,
        captions: Captions::Beside(Text::Srt),
        ..Choices::usual(studio.session.project())
    };
    let path = dir.join("excerpt.mp4");
    pick(&mut studio, choices, &path);
    finish(&mut studio);
    assert!(
        matches!(state(&studio), State::Done),
        "{:?}",
        state(&studio)
    );
    let metadata = probe(&path);
    let streams = metadata["streams"].as_array().unwrap();
    assert_eq!(streams[0]["codec_name"], "h264");
    assert_eq!(streams[1]["codec_name"], "aac");
    assert_eq!(streams[0]["width"], 1920);
    assert_eq!(streams[0]["height"], 1080);
    assert_eq!(streams[0]["nb_read_frames"], "15");
    assert_eq!(streams[0]["r_frame_rate"], "30/1");
    for stream in streams {
        let start: f64 = stream["start_time"].as_str().unwrap().parse().unwrap();
        let duration: f64 = stream["duration"].as_str().unwrap().parse().unwrap();
        assert!(start.abs() < 0.034 && (duration - 0.5).abs() < 0.034);
    }
    assert!(
        std::fs::read_to_string(path.with_extension("srt"))
            .unwrap()
            .contains("00:00:00,000 -->")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
