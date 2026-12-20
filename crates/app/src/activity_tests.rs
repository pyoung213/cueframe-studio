//! Background work is followed, stopped, retried and left without touching anything else.

use crate::activity::{self, Action, Status};
use crate::desk::{Desk, S, finished_cut};
use crate::dialogue::{Message as Line, Stage};
use crate::{EngineState, Message, Page, Studio, narration, session::Session, store};
use cueframe_core::{Performance, Project, Speaker};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const GONE: &str = "The voice engine is not answering: connection refused";

/// Two speakers trading four lines.
fn script(project: &mut Project) -> Vec<Uuid> {
    let speakers = ["Maya", "Theo"].map(|name| {
        let speaker = Speaker::new(name.into(), Some(name.into()));
        project.set_speaker(speaker.clone()).unwrap();
        speaker.id
    });
    let words = ["Are you up?", "Barely.", "Look outside.", "Oh. Wow."];
    let turns = words.iter().enumerate().map(|(i, words)| {
        let words = Performance::from_text(words);
        project.add_turn(speakers[i % 2], words).unwrap()
    });
    turns.collect()
}

fn voices(studio: &mut Studio) {
    studio.engine = EngineState::Ready;
    studio.voices.loaded = true;
    studio.voices.profiles = ["Maya", "Theo"]
        .map(|name| crate::engine::Profile {
            id: name.into(),
            name: name.into(),
            language: "en".into(),
            voice_type: "preset".into(),
            preset_voice_id: None,
        })
        .into();
}

/// Acts on a message but leaves the work it starts undone: no engine is asked anything.
fn act(studio: &mut Studio, message: Message) {
    drop(studio.update(message));
}

fn line(studio: &mut Studio, message: Line) {
    act(
        studio,
        Message::Narration(narration::Message::Dialogue(message)),
    );
}

fn wav(seconds: usize) -> Vec<u8> {
    let samples = vec![0.1; 8_000 * seconds];
    let sound = crate::record::Recording {
        samples,
        rate: 8_000,
    };
    sound.wav_bytes().unwrap()
}

fn speak(studio: &mut Studio, turn: Uuid, result: Result<Vec<u8>, String>) {
    let message = studio.dialogue.spoken(turn, result);
    line(studio, message);
}

fn stages(studio: &Studio, turns: &[Uuid]) -> Vec<Option<Stage>> {
    turns.iter().map(|id| studio.dialogue.stage(*id)).collect()
}

fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cueframe-activity-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn studio(dir: &Path, project: Project) -> Studio {
    let mut studio = Studio::with_session(Session::new(dir.to_path_buf(), project));
    voices(&mut studio);
    studio.recall_unfinished();
    studio
}

fn saved(dir: &Path, title: &str) -> (Project, Vec<Uuid>) {
    let mut project = Project::new(title);
    let turns = script(&mut project);
    store::save(dir, &project).unwrap();
    (project, turns)
}

/// For drawing: the first line refused, the second being spoken, the rest behind it.
pub fn busy(studio: &mut Studio) {
    let mut project = studio.session.project().clone();
    let turns = script(&mut project);
    studio.session = Session::in_memory(project);
    voices(studio);
    line(studio, Line::Generate);
    let why = "The voice sample is too short.".to_owned();
    speak(studio, turns[0], Err(why));
}

#[test]
fn lines_go_to_the_engine_one_at_a_time_and_come_back_in_script_order() {
    let dir = folder();
    let (project, turns) = saved(&dir, "Night");
    let mut studio = studio(&dir, project);
    let (running, queued) = (Some(Stage::Running), Some(Stage::Queued));
    line(&mut studio, Line::Generate);
    assert_eq!(stages(&studio, &turns), [running, queued, queued, queued]);

    // A refused line holds its place, and what comes after it waits.
    speak(&mut studio, turns[0], Err("Too long.".into()));
    speak(&mut studio, turns[1], Ok(wav(1)));
    let held = [Some(Stage::Failed), Some(Stage::Held), running, queued];
    assert_eq!(stages(&studio, &turns), held);
    assert!(studio.session.project().turn_clip(turns[1]).is_none());

    // Editing goes on meanwhile, a line still queued included.
    act(&mut studio, Message::Page(Page::Editor));
    studio
        .session
        .edit(None, |project| {
            project.title = "Night, again".into();
            project.turns[3].performance = Performance::from_text("Oh. It's snowing.");
            Ok(())
        })
        .unwrap();

    // Canceling one and retrying another asks for those alone.
    line(&mut studio, Line::Cancel(turns[2]));
    assert_eq!(studio.dialogue.stage(turns[3]), running);
    line(&mut studio, Line::Retry(turns[0]));
    assert_eq!(stages(&studio, &turns)[..2], [queued, Some(Stage::Held)]);
    speak(&mut studio, turns[3], Ok(wav(1)));
    assert_eq!(studio.dialogue.stage(turns[0]), running);
    speak(&mut studio, turns[0], Ok(wav(2)));

    let project = studio.session.project();
    assert_eq!(project.title, "Night, again");
    let placed: Vec<_> = [0, 1, 3]
        .map(|i| {
            let (_, clip) = project.turn_clip(turns[i]).unwrap();
            assert_eq!(clip.speaker_id, Some(project.turns[i].speaker_id));
            clip.start_us
        })
        .into();
    assert!(placed.is_sorted(), "{placed:?}");
    assert!(project.turn_clip(turns[2]).is_none());
    assert_eq!(stages(&studio, &turns[3..]), [None]);

    // The news leads back to the first of them.
    assert!(studio.activity_news().is_some());
    let first = project.turn_clip(turns[0]).unwrap().1.id;
    act(&mut studio, Message::Activity(Action::Line(turns[0])));
    assert_eq!(studio.selected.unwrap().clip, first);
    assert!(studio.activity_news().is_none());
    // Undone, a line is no longer reported as there.
    let ready = |studio: &Studio| {
        let rows = studio.activity_rows();
        rows.iter().filter(|r| r.status == Status::Ready).count()
    };
    assert_eq!(ready(&studio), 3);
    act(&mut studio, Message::Undo);
    assert_eq!(ready(&studio), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_lost_engine_leaves_nothing_running() {
    let dir = folder();
    let (project, turns) = saved(&dir, "Night");
    let mut studio = studio(&dir, project);
    line(&mut studio, Line::Generate);
    speak(&mut studio, turns[0], Err(GONE.into()));
    // It is started again, and what was never sent waits for it.
    assert!(matches!(studio.engine, EngineState::Starting));
    let queued = Some(Stage::Queued);
    let waiting = [Some(Stage::Failed), queued, queued, queued];
    assert_eq!(stages(&studio, &turns), waiting);
    act(
        &mut studio,
        Message::EngineStarted(Err("No Python.".into())),
    );
    assert_eq!(stages(&studio, &turns), [Some(Stage::Failed); 4]);
    assert!(!studio.dialogue.waiting());

    // Asking again asks for the engine too.
    line(&mut studio, Line::Retry(turns[0]));
    assert!(matches!(studio.engine, EngineState::Starting));
    assert_eq!(studio.dialogue.stage(turns[0]), queued);
    act(&mut studio, Message::EngineStarted(Ok(())));
    assert_eq!(studio.dialogue.stage(turns[0]), Some(Stage::Running));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closing_midway_brings_back_only_what_was_not_placed() {
    let dir = folder();
    let (project, turns) = saved(&dir, "Night");
    let cut = project.id;
    let mut before = studio(&dir, project);
    line(&mut before, Line::Generate);
    let all = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().contains(".unfinished-"))
        .unwrap();
    let note = std::fs::read_to_string(&all).unwrap();
    assert!(!note.contains("outside") && !note.contains("Maya"));
    speak(&mut before, turns[0], Ok(wav(1)));
    // The note as it stood had Studio died between placing the line and noting it.
    std::fs::write(&all, note).unwrap();
    activity::note(&dir, cut, |left| left.export = Some("Night.webm".into()));
    drop(before);

    let mut after = studio(&dir, store::open(&dir).unwrap());
    let left = Some(Stage::Interrupted);
    assert_eq!(stages(&after, &turns), [None, left, left, left]);
    let rows = after.activity_rows();
    assert!(rows.iter().all(|row| row.status == Status::Waiting));
    assert!(rows.iter().any(|row| row.what == "Night.webm"));
    let clips = |studio: &Studio| -> usize {
        let tracks = &studio.session.project().tracks;
        tracks.iter().map(|track| track.clips.len()).sum()
    };
    assert_eq!(clips(&after), 1);

    line(&mut after, Line::Generate);
    assert_eq!(after.dialogue.stage(turns[1]), Some(Stage::Running));
    for turn in &turns[1..] {
        speak(&mut after, *turn, Ok(wav(1)));
    }
    assert_eq!(clips(&after), 4);
    act(&mut after, Message::Activity(Action::Clear));
    assert!(after.activity_rows().is_empty());
    assert!(!all.exists(), "nothing is left to bring back");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn work_for_one_project_never_reaches_another() {
    let (here, there) = (folder(), folder());
    let (project, turns) = saved(&here, "Night");
    let (other, _) = saved(&there, "Day");
    let mut studio = studio(&here, project.clone());
    line(&mut studio, Line::Generate);
    let late = studio.dialogue.spoken(turns[0], Ok(wav(1)));
    let opened = studio.session.opened();

    // Leaving stops the lines, so it asks first.
    act(&mut studio, Message::OpenProject(there.clone()));
    assert_eq!(studio.session.project().title, "Night");
    act(&mut studio, Message::Saving(crate::saving::Action::Leave));
    assert_eq!(studio.session.project().title, "Day");
    line(&mut studio, late);
    let words = Message::WordsTimed(opened, Uuid::new_v4(), Err("No speech.".into()));
    act(&mut studio, words);
    assert_eq!(studio.session.project(), &other);
    assert!(studio.activity_rows().is_empty());

    act(&mut studio, Message::OpenProject(here.clone()));
    assert_eq!(stages(&studio, &turns), [Some(Stage::Interrupted); 4]);
    for dir in [here, there] {
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn the_list_opens_from_the_top_bar_and_never_offers_a_file_that_is_gone() {
    let mut desk = Desk::new(finished_cut(), iced::Size::new(1280.0, 800.0));
    assert!(desk.find("Activity").is_err(), "quiet when nothing is on");
    busy(&mut desk.studio);
    let project = desk.studio.session.project().clone();
    desk.studio.delivery.pretend_running(&project);
    desk.click("4 in progress");
    desk.at("Cancel all lines");
    desk.at("Theo · line 2");
    desk.studio.delivery.pretend_ended(None);
    desk.at("Its file is no longer there");
    desk.click("Cancel all lines");
    assert!(!desk.studio.dialogue.waiting());
    desk.at("1 unfinished");
    // Escape closes the list and keeps the selection.
    let clip = desk.lane_point(1, 14 * S, 30.0);
    desk.apply(vec![Message::Activity(Action::Toggle)]);
    desk.click_at(clip);
    desk.apply(vec![Message::Activity(Action::Toggle)]);
    desk.key(iced::keyboard::key::Named::Escape);
    assert!(!desk.studio.activity.open);
    assert!(desk.studio.selected.is_some());
}

#[test]
fn a_placed_take_is_not_still_offered() {
    let dir = folder();
    let (project, turns) = saved(&dir, "Night");
    let mut studio = studio(&dir, project);
    act(&mut studio, Message::Page(Page::Narration));
    let voice = studio.voices.profiles[0].clone();
    let take = |studio: &mut Studio, message| act(studio, Message::Narration(message));
    take(&mut studio, narration::Message::OpenTurn(turns[0]));
    take(&mut studio, narration::Message::PickVoice(voice));
    take(&mut studio, narration::Message::Generate);
    // Looked at from elsewhere, so nothing is played.
    act(&mut studio, Message::Page(Page::Editor));
    take(&mut studio, narration::Message::Audio(Ok(wav(1))));
    assert_eq!(studio.activity_rows()[0].status, Status::Ready);
    take(&mut studio, narration::Message::Place);
    assert_eq!(studio.session.project().tracks[1].clips.len(), 1);
    assert!(studio.activity_rows().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_script_can_be_generated_without_scrolling() {
    for size in [iced::Size::new(1280.0, 800.0), crate::layout::SMALLEST] {
        let mut project = finished_cut();
        script(&mut project);
        let mut desk = Desk::new(project, size);
        voices(&mut desk.studio);
        desk.studio.narration.ready = true;
        desk.apply(vec![
            Message::Page(Page::Narration),
            Message::Narration(narration::Message::ToggleScript),
        ]);
        let asked = desk.asks("Generate script");
        assert!(!asked.is_empty(), "at {size:?}");
        desk.at("Place");
    }
}

#[test]
fn an_unreadable_file_is_named_once() {
    let dir = folder();
    let file = dir.join("broken.webm");
    std::fs::write(&file, b"not a film").unwrap();
    let error = store::import(&dir, &file).unwrap_err();
    assert!(!error.contains("broken.webm"), "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}
