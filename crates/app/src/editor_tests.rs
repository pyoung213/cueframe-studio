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
        let _ = studio
            .narration
            .update(narration::Message::PickVoice(profile.clone()));
        studio.voices.profiles = vec![profile];
        assert!(click(&studio, 310., 195.).iter().any(|message| matches!(
            message,
            Message::Narration(narration::Message::Mode(narration::Mode::Direct))
        )));
    }
}
