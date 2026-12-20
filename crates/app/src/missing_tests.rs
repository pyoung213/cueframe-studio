//! Real files moved out of a library, looked for, and put back or refused.

use super::*;
use crate::render::{self, tests::mixed_project};
use crate::{Studio, session::Session, store};
use cueframe_core::Project;
use std::path::Path;

const S: Micros = 1_000_000;

fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cueframe-missing-{}", Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("elsewhere/deep")).unwrap();
    dir
}

/// The one-second film, its library known, on disk as an ordinary project.
fn project(dir: &Path) -> Project {
    let (project, ..) = mixed_project(dir);
    store::save(dir, &project).unwrap();
    relink::learn(dir, &["v.mp4".into(), "v.wav".into()]);
    project
}

fn studio(dir: &Path, project: Project) -> Studio {
    let mut studio = Studio::with_session(Session::new(dir.to_path_buf(), project));
    studio.look_for_missing();
    studio
}

/// Searches and puts back what is certain, as the editor does in the background.
fn search(studio: &mut Studio, folder: &Path) {
    let opened = studio.session.opened();
    let found = relink::search(folder, &studio.missing.needs, &Progress::default());
    let sure: Vec<_> = found.iter().flatten().cloned().collect();
    let _ = studio.missing_action(Action::Found(opened, found));
    for (id, candidates) in sure {
        if let Some(candidate) = candidates.iter().find(|c| c.same) {
            finish(studio, id, &candidate.path);
        }
    }
}

fn finish(studio: &mut Studio, id: Uuid, path: &Path) {
    let need = studio.need(id).unwrap().clone();
    let result = need.put_back(studio.session.dir(), path);
    let opened = studio.session.opened();
    let _ = studio.missing_action(Action::PutBack(opened, id, result));
}

fn library(dir: &Path) -> Vec<String> {
    let files = std::fs::read_dir(store::media_dir(dir)).unwrap();
    let mut names: Vec<_> = files
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_moved_file_is_known_by_what_it_holds_and_the_cut_plays_and_exports_again() {
    let dir = folder();
    let mut project = project(&dir);
    let track = project.tracks[0].id;
    let clip = project.tracks[0].clips[0].id;
    let trim = cueframe_core::Command::Trim {
        track,
        clip,
        start_us: 200_000,
        end_us: 900_000,
    };
    project.apply(trim).unwrap();
    store::save(&dir, &project).unwrap();
    let moved = dir.join("elsewhere/deep/Renamed by someone.mp4");
    std::fs::rename(dir.join("media/v.mp4"), &moved).unwrap();
    std::fs::remove_file(dir.join("media/v.wav")).unwrap();

    let mut studio = studio(&dir, project.clone());
    studio.playhead = S / 2;
    assert_eq!(studio.missing.ids.len(), 2);
    // The video's own sound comes back with it, so there is one thing to find.
    assert_eq!(studio.missing.needs.len(), 1);
    assert_eq!(studio.missing_here().unwrap().name, "v.mp4");

    search(&mut studio, &dir.join("elsewhere"));
    assert!(studio.missing.needs.is_empty() && studio.missing.ids.is_empty());
    assert!(studio.missing_here().is_none());
    assert_eq!(library(&dir), ["v.mp4", "v.wav"]);
    assert!(moved.exists(), "the file found is only read");
    assert_eq!(studio.session.project(), &project, "nothing was edited");

    let video = &project.assets.iter().find(|a| a.sound.is_some()).unwrap();
    let info = crate::video::probe(&dir.join("media/v.mp4")).unwrap();
    let videos = std::collections::HashMap::from([(video.id, Arc::new(info))]);
    let pcm = crate::media::decode(&dir.join("media/v.wav")).unwrap();
    let audio = std::collections::HashMap::from([(video.sound.unwrap(), Arc::new(pcm))]);
    let settings = render::Settings {
        size: (160, 90),
        ..render::Settings::default()
    };
    let out = dir.join("out.webm");
    let progress = Progress::default();
    render::export_video(&project, &dir, &videos, &audio, &out, &settings, &progress).unwrap();
}

#[test]
fn files_that_only_share_a_name_are_asked_about() {
    let dir = folder();
    let project = project(&dir);
    let film = std::fs::read(dir.join("media/v.mp4")).unwrap();
    // Two edits of it under the old name: neither holds the same bytes.
    for (place, extra) in [("elsewhere/v.mp4", 1), ("elsewhere/deep/V.MP4", 2)] {
        let other = [film.clone(), vec![0; extra]].concat();
        std::fs::write(dir.join(place), other).unwrap();
    }
    std::fs::remove_file(dir.join("media/v.mp4")).unwrap();
    let mut studio = studio(&dir, project);
    let id = studio.missing.needs[0].asset.id;

    search(&mut studio, &dir.join("elsewhere"));
    assert_eq!(studio.missing.needs.len(), 1);
    assert_eq!(studio.missing.maybe[0].1.len(), 2);
    assert!(studio.missing.copying.is_empty());
    assert_eq!(library(&dir), ["v.wav"]);

    let _ = studio.missing_action(Action::Decline(id));
    assert_eq!(studio.missing.maybe, []);
    assert_eq!(studio.missing.needs.len(), 1);

    finish(&mut studio, id, &dir.join("elsewhere/v.mp4"));
    assert!(studio.missing.needs.is_empty());
}

#[test]
fn a_stand_in_too_short_for_any_cut_or_of_another_kind_is_refused() {
    let dir = folder();
    let project = project(&dir);
    let mut other = store::create_cut(&dir, &project, "Teaser").unwrap();
    store::save_checkpoint(&dir, "Before", &project).unwrap();
    let sound = project.assets.iter().find(|a| a.sound.is_none()).unwrap();
    // Only the teaser still plays the sound, so only it can say how much is needed.
    let mut live = project.clone();
    for track in &mut live.tracks {
        track.clips.retain(|clip| clip.asset_id != sound.id);
    }
    other.title = "Teaser".into();
    std::fs::rename(dir.join("media/v.wav"), dir.join("elsewhere/kept.wav")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let short = dir.join("elsewhere/v.wav");
    let mut wav = hound::WavWriter::create(&short, spec).unwrap();
    (0..24_000).for_each(|_| wav.write_sample(0_i16).unwrap());
    wav.finalize().unwrap();

    let mut studio = studio(&dir, live);
    let need = studio.need(sound.id).unwrap();
    assert!(need.shared.iter().any(|name| name == "Teaser"));
    assert!(need.shared.iter().any(|name| name == "Checkpoint Before"));

    finish(&mut studio, sound.id, &short);
    let said = studio.missing.said.clone().unwrap();
    assert!(
        said.contains("0:00") && said.contains("plays up to"),
        "{said}"
    );
    finish(&mut studio, sound.id, &dir.join("media/v.mp4.txt"));
    assert!(
        studio
            .missing
            .said
            .as_ref()
            .unwrap()
            .contains("was a sound")
    );
    assert_eq!(library(&dir), ["v.mp4"]);
    assert_eq!(studio.missing.needs.len(), 1);

    // One file back mends every cut and checkpoint that shares it.
    finish(&mut studio, sound.id, &dir.join("elsewhere/kept.wav"));
    assert!(studio.missing.needs.is_empty());
    for (_, project) in store::other_versions(&dir, studio.session.project().id) {
        assert_eq!(store::missing_media(&dir, &project), [] as [Uuid; 0]);
    }
}

#[test]
fn a_detached_library_comes_back_by_looking_again_and_a_stopped_search_changes_nothing() {
    let dir = folder();
    let project = project(&dir);
    std::fs::rename(dir.join("media"), dir.join("elsewhere/media")).unwrap();
    let mut studio = studio(&dir, project);
    let needs = studio.missing.needs.len();
    assert_eq!(needs, 1);

    let stopped = Progress::default();
    stopped.cancel();
    let opened = studio.session.opened();
    let found = relink::search(&dir.join("elsewhere"), &studio.missing.needs, &stopped);
    let _ = studio.missing_action(Action::Found(opened, found));
    assert_eq!(studio.missing.needs.len(), needs);
    assert_eq!(studio.missing.said.as_deref(), Some("Search stopped."));
    assert!(!dir.join("media").exists());

    std::fs::rename(dir.join("elsewhere/media"), dir.join("media")).unwrap();
    let _ = studio.missing_action(Action::LookAgain);
    assert!(studio.missing.needs.is_empty());
}

#[test]
fn a_video_sound_lost_alone_is_made_again_from_its_video() {
    let dir = folder();
    let project = project(&dir);
    std::fs::remove_file(dir.join("media/v.wav")).unwrap();
    let mut studio = studio(&dir, project);
    let need = studio.missing.needs[0].clone();
    finish(&mut studio, need.asset.id, &need.from.unwrap());
    assert!(studio.missing.needs.is_empty());
    assert_eq!(library(&dir), ["v.mp4", "v.wav"]);
}
