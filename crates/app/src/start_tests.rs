//! Starting from nothing and coming back, in an in-memory window and on disk.

use super::*;
use crate::desk::{Desk, finished_cut};
use crate::session::Session;
use cueframe_core::{Asset, Clip, Media, Project};
use iced::Size;
use uuid::Uuid;

fn blank() -> Desk {
    Desk::new(Project::new("Untitled project"), Size::new(1280.0, 800.0))
}

#[test]
fn an_empty_project_leads_to_a_first_clip_and_steps_aside() {
    let mut desk = blank();
    assert!(matches!(
        desk.asks("Import video or audio")[..],
        [Message::Import]
    ));
    // Closing the picker leaves everything as it was.
    desk.apply(vec![Message::Library(library::Action::Import(Vec::new()))]);
    assert_eq!(desk.studio.page, Page::Editor);
    desk.at("Import video or audio");

    let still = Asset {
        id: Uuid::new_v4(),
        name: "Harbor".into(),
        kind: AssetKind::Image,
        file: "harbor.png".into(),
        duration_us: None,
        sound: None,
    };
    desk.apply(vec![Message::Imported(vec![Ok(vec![(still, None)])])]);
    desk.click("Add “Harbor” to the timeline");
    assert_eq!(desk.studio.session.project().tracks[0].clips.len(), 1);
    assert!(desk.find("Start your edit").is_err());

    let mut returning = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    assert!(returning.find("Start your edit").is_err());
}

#[test]
fn script_and_narration_open_where_they_are_written() {
    for (step, script) in [("Start a script", true), ("Write narration", false)] {
        let mut desk = blank();
        desk.click(step);
        assert_eq!(desk.studio.page, Page::Narration, "{step}");
        let lines = |found: &crate::desk::Found| found.name.contains("Select a name to edit");
        assert_eq!(desk.survey().iter().any(lines), script, "{step}");
    }
    let mut desk = blank();
    assert!(matches!(
        desk.asks("Record your voice")[..],
        [Message::Take(take::Message::Start)]
    ));
    // As when the microphone can't be opened: a notice, no take, and the steps still there.
    desk.studio.notice = Some("The microphone could not be opened.".into());
    assert!(desk.studio.take.is_none());
    desk.at("Record your voice");
}

#[test]
fn files_held_over_an_empty_project_show_where_they_land() {
    use iced::window::Event;
    let mut desk = blank();
    let path = PathBuf::from("/nowhere/a.wav");
    desk.apply(
        dropped(&iced::Event::Window(Event::FileHovered(path)))
            .into_iter()
            .collect(),
    );
    desk.at("Drop to import");
    let left = dropped(&iced::Event::Window(Event::FilesHoveredLeft));
    desk.apply(left.into_iter().collect());
    desk.at("or drop files here");
}

#[test]
fn creating_over_an_untouched_project_names_it_instead_of_leaving_it_behind() {
    let dir = std::env::temp_dir().join(format!("cueframe-start-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut studio = Studio::with_session(Session::new(dir.clone(), Project::new("Untitled")));
    studio.new_title = "  Harbor nights ".into();
    let _ = studio.update(Message::CreateProject);
    assert_eq!(studio.session.dir(), dir);
    assert_eq!(studio.session.project().title, "Harbor nights");
    assert_eq!(studio.page, Page::Editor);
}

#[test]
fn a_project_comes_back_on_the_cut_it_was_left_on() {
    let (dir, mut main) = store::create("Coming back").unwrap();
    let sound = Uuid::new_v4();
    main.add_asset(Asset {
        id: sound,
        name: "Tone".into(),
        kind: AssetKind::Audio,
        file: "tone.wav".into(),
        duration_us: Some(9_000_000),
        sound: None,
    })
    .unwrap();
    let track = main.tracks[2].id;
    let clip = Clip::new(sound, 0, 0, 9_000_000);
    main.insert_clip(track, Media::Audio, clip).unwrap();
    store::save(&dir, &main).unwrap();
    let listed = || {
        let all = store::list();
        all.into_iter().find(|listed| listed.dir == dir).unwrap()
    };
    assert_eq!((listed().duration_us, listed().cut), (9_000_000, None));

    let cut = store::create_cut(&dir, &main, "Portrait").unwrap();
    store::open_cut(&dir, cut.id).unwrap();
    assert_eq!(listed().cut.as_deref(), Some("Portrait"));
    assert_eq!(store::open(&dir).unwrap().id, cut.id);
    store::open_cut(&dir, main.id).unwrap();
    assert_eq!(store::open(&dir).unwrap().id, main.id);

    // The kept picture is small and is read back with the list.
    let frame = crate::video::Frame {
        width: 960,
        height: 540,
        rgba: vec![200; 960 * 540 * 4],
    };
    let small = shrink(&frame);
    assert_eq!((small.width, small.height), (320, 180));
    let bytes = crate::video::png(&small).unwrap();
    crate::render::write_whole(&cover_file(&dir), &bytes).unwrap();
    let mut studio = Studio::with_session(Session::new(dir.clone(), main));
    studio.list_projects();
    assert!(studio.start.covers.contains_key(&dir));
}
