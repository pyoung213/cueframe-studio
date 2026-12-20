use super::*;
use iced::{advanced::renderer::Headless, mouse};

fn click(studio: &Studio, x: f32, y: f32) -> Vec<Message> {
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        Some("tiny-skia"),
    ))
    .unwrap();
    let (width, drawer) = studio.drawer().unwrap();
    let mut ui = iced_runtime::UserInterface::build(
        drawer,
        iced::Size::new(width, 650.),
        iced_runtime::user_interface::Cache::default(),
        &mut renderer,
    );
    let mut messages = vec![];
    let _ = ui.update(
        &[
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
        mouse::Cursor::Available(iced::Point::new(x, y)),
        &mut renderer,
        &mut iced_runtime::core::clipboard::Null,
        &mut messages,
    );
    messages
}

#[test]
fn drawer_actions_fit() {
    let mut studio = Studio::with_session(session::Session::in_memory(Project::new("North")));
    for width in [900., 1280., 1440.] {
        studio.window_width = width;
        studio.page = Page::Media;
        assert!(
            click(&studio, 65., 95.)
                .iter()
                .any(|message| matches!(message, Message::Import))
        );
        assert!(
            click(&studio, 215., 95.)
                .iter()
                .any(|message| matches!(message, Message::Capture(Capturing::List)))
        );
        studio.page = Page::Narration;
        let profile = engine::Profile {
            id: "test".into(),
            name: "Long narrator name ".repeat(8),
            language: "en".into(),
            voice_type: "preset".into(),
            preset_voice_id: None,
        };
        let _ = studio.narration.update(
            narration::Message::PickVoice(profile.clone()),
            studio.session.project(),
        );
        studio.voices.profiles = vec![profile];
        assert!(click(&studio, 310., 32.).iter().any(|message| matches!(
            message,
            Message::Narration(narration::Message::Mode(narration::Mode::Direct))
        )));
    }
}

#[test]
fn waveform_release_seeks_then_splits_without_losing_the_right_half() {
    let mut project = Project::new("Northern lights");
    let track = project.tracks[1].id;
    let clip = project
        .insert_clip(
            track,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 12_600_000, 0, 5_000_000),
        )
        .unwrap();
    let mut studio = Studio::with_session(session::Session::in_memory(project));
    studio.window_width = 1280.;
    studio.seek(1_000_000);
    let mut renderer = iced::futures::executor::block_on(iced::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(16.),
        Some("tiny-skia"),
    ))
    .unwrap();
    let mut cache = iced_runtime::user_interface::Cache::default();
    for event in [
        mouse::Event::ButtonPressed(mouse::Button::Left),
        mouse::Event::ButtonReleased(mouse::Button::Left),
    ] {
        let mut ui = iced_runtime::UserInterface::build(
            studio.view(),
            iced::Size::new(1280., 800.),
            cache,
            &mut renderer,
        );
        let mut messages = Vec::new();
        let _ = ui.update(
            &[iced::Event::Mouse(event)],
            mouse::Cursor::Available(iced::Point::new(758., 628.)),
            &mut renderer,
            &mut iced_runtime::core::clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            let _ = studio.update(message);
        }
    }
    assert_eq!(studio.selected, Some(ClipRef { track, clip }));
    assert_eq!(studio.playhead, 14_500_000);
    assert!(studio.applies(palette::Act::Split));
    let _ = studio.update(Message::Split);
    let right = studio.selected.unwrap();
    assert_ne!(right.clip, clip);
    assert_eq!(studio.clip(right).unwrap().1.source_in_us, 1_900_000);
    assert!(!studio.applies(palette::Act::Split));
    studio.gesture(Gesture::Move {
        clip: right,
        to: track,
        start: 15_000_000,
    });
    assert_eq!(studio.clip(right).unwrap().1.start_us, 15_000_000);
    let _ = studio.update(Message::Undo);
    assert_eq!(studio.clip(right).unwrap().1.start_us, 14_500_000);
    let _ = studio.update(Message::Undo);
    assert_eq!(studio.session.project().tracks[1].clips[0].id, clip);
    assert_eq!(studio.session.project().tracks[1].clips.len(), 1);
}
