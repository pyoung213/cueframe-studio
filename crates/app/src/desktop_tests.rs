//! The editor at desktop and laptop sizes: every important control is drawn whole and answers
//! a real click, and pointer edits do what they show. Run with `cargo x check`.

use super::*;
use desk::{Desk, S, dress, finished_cut};
use iced::keyboard::key::Named;
use iced::{Point, Size};

const SIZES: [Size; 3] = [
    layout::SMALLEST,
    Size::new(1280.0, 800.0),
    Size::new(1440.0, 900.0),
];

fn long_name() -> engine::Profile {
    engine::Profile {
        id: "test".into(),
        name: "Long narrator name ".repeat(8),
        language: "en".into(),
        voice_type: "preset".into(),
        preset_voice_id: None,
    }
}

fn clip_starts(desk: &Desk, track: usize) -> Vec<Micros> {
    let track = &desk.studio.session.project().tracks[track];
    track.clips.iter().map(|c| c.start_us).collect()
}

/// Every state the editor is checked in, at one size.
fn states(size: Size) -> Vec<(&'static str, Desk)> {
    let mut noticed = Desk::new(finished_cut(), size);
    noticed.studio.notice =
        Some("The voice engine did not answer. Check that nothing else uses its port.".repeat(3));
    let mut working = Desk::new(finished_cut(), size);
    working
        .studio
        .delivery
        .pretend_running(working.studio.session.project());
    let mut long = finished_cut();
    long.title = "A very long project title that keeps going ".repeat(4);
    vec![
        ("empty", Desk::new(Project::new("Untitled project"), size)),
        ("finished", Desk::new(finished_cut(), size)),
        ("long title", Desk::new(long, size)),
        ("notice", noticed),
        ("exporting", working),
    ]
}

#[test]
fn leaving_waits_for_changes_that_could_not_be_saved() {
    let mut desk = Desk::new(finished_cut(), layout::SMALLEST);
    desk.at("Saved");
    desk.studio.session.fail_saves(true);
    let track = desk.studio.session.project().tracks[2].id;
    desk.studio
        .command(Command::Mute { track, muted: true })
        .unwrap();
    desk.at("Not saved");
    for (message, way) in [
        (Message::Close, "Quit without saving"),
        (Message::CreateProject, "Leave without saving"),
    ] {
        let before = desk.studio.session.opened();
        desk.apply(vec![message]);
        desk.at(way);
        desk.at("Save a copy…");
        assert_eq!(desk.studio.session.opened(), before, "nothing was lost");
        desk.click("Stay");
        assert!(desk.find(way).is_err());
    }
    // Trying again saves and goes where it was going.
    desk.apply(vec![Message::CreateProject]);
    desk.studio.session.fail_saves(false);
    let before = desk.studio.session.opened();
    desk.click("Try again");
    assert_eq!(desk.studio.session.opened(), before + 1);
    desk.at("Saved");
}

#[test]
fn main_controls_are_whole_at_every_supported_size() {
    for size in SIZES {
        for (state, mut desk) in states(size) {
            for name in [
                "Editor",
                "Voices",
                "Media",
                "Narration",
                "Settings",
                "Story",
                "Record",
                "Play",
                "Go to start",
                "Zoom in",
                "Zoom out",
                "Add track",
            ] {
                desk.find(name)
                    .unwrap_or_else(|problem| panic!("{state} at {size:?}: {problem}"));
            }
            assert!(matches!(desk.asks("Play")[..], [Message::PlayPause]));
            assert!(
                matches!(
                    desk.asks("Settings")[..],
                    [Message::Page(Page::Settings(_))]
                ),
                "{state}"
            );
            desk.click("Media");
            assert!(
                matches!(desk.asks("Import…")[..], [Message::Import]),
                "{state} at {size:?}"
            );
            desk.click("Narration");
            desk.studio.voices.profiles = vec![long_name()];
            let pick = narration::Message::PickVoice(long_name());
            desk.apply(vec![Message::Narration(pick)]);
            desk.click("Direct");
            desk.at("Write");
        }
    }
}

#[test]
fn a_clipped_control_fails_even_though_its_label_exists() {
    // Far narrower than supported: the label is still in the tree, but not on the screen.
    let mut desk = Desk::new(finished_cut(), Size::new(380.0, 650.0));
    assert!(desk.survey().iter().any(|found| found.name == "Zoom in"));
    let problem = desk.find("Zoom in").unwrap_err();
    assert!(problem.contains("is cut off"), "{problem}");
    assert!(desk.find("Nothing called this").is_err());
}

#[test]
fn split_drag_and_undo_with_the_pointer() {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let line = desk.lane_point(1, 14 * S, 30.0);
    desk.click_at(line);
    let selected = desk.studio.selected.expect("a click selects the clip");
    let ruler = Point::new(desk.lane_point(1, 14 * S + S / 2, 0.0).x, line.y);
    let top = desk.at("Add track").center().y;
    desk.click_at(Point::new(ruler.x, top));
    assert_eq!(desk.studio.playhead, 14 * S + S / 2);
    desk.click("Split at playhead · S");
    let cut = desk.studio.session.project().clone();
    assert_eq!(clip_starts(&desk, 1), [S, 7 * S, 13 * S, 14 * S + S / 2]);

    let from = desk.lane_point(1, 16 * S, 30.0);
    desk.drag(
        from,
        &[
            from + iced::Vector::new(20.0, 0.0),
            from + iced::Vector::new(80.0, 0.0),
        ],
    );
    assert_eq!(clip_starts(&desk, 1), [S, 7 * S, 13 * S, 16 * S + S / 2]);
    desk.click("Undo");
    assert_eq!(desk.studio.session.project(), &cut);
    desk.click("Undo");
    assert_eq!(clip_starts(&desk, 1), [S, 7 * S, 13 * S]);
    assert_eq!(selected.track, desk.studio.session.project().tracks[1].id);
}

#[test]
fn a_track_is_renamed_in_place_and_typing_never_edits_the_cut() {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let clip = desk.lane_point(2, 5 * S, 30.0);
    desk.click_at(clip);
    let before = desk.studio.session.project().tracks[2].clips.clone();
    let name = desk.at("Music").center();
    desk.double_click(name);
    assert_eq!(desk.focused().as_deref(), Some("track-name"));
    desk.typed("sea s");
    desk.key(Named::Enter);
    let track = &desk.studio.session.project().tracks[2];
    assert_eq!(track.name, "sea s");
    assert_eq!(track.clips, before, "typing S in a name must not split");
}

#[test]
fn a_fade_is_pulled_in_and_bent() {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let music = desk.lane_point(2, 5 * S, 40.0);
    desk.click_at(music);
    desk.click("Automation");
    let expanded = 29.0;
    let end = desk.lane_point(2, 18 * S, expanded);
    let pulled = desk.lane_point(2, 16 * S + S / 5, expanded);
    desk.drag(end, &[end - iced::Vector::new(20.0, 0.0), pulled]);
    let fade = |desk: &Desk| {
        let track = &desk.studio.session.project().tracks[2];
        track.clips[0].visible_curve(Parameter::Volume, 1.0)
    };
    let curve = fade(&desk);
    assert_eq!(curve.len(), 3, "{curve:?}");
    assert!(curve[1].source_us.abs_diff(16 * S + S / 5) < 30_000);
    let (start, finish) = (curve[1].level, curve[2].level);
    assert!(start > 0.99 && finish == 0.0);
    let height = timeline::LANE_H + 76.0 - 41.0;
    let middle = desk.lane_point(2, 17 * S + S / 10, expanded + height / 2.0);
    desk.drag(middle, &[middle - iced::Vector::new(0.0, 12.0)]);
    let bent = fade(&desk);
    assert_eq!(bent.len(), 3, "bending adds no points: {bent:?}");
    assert!(bent[1].bend != 0.0);
    desk.click("Undo");
    assert_eq!(fade(&desk), curve);

    // Option-drag bends from anywhere along the segment.
    desk.hold(iced::keyboard::Modifiers::ALT);
    let off = desk.lane_point(2, 17 * S + S / 2, expanded + height / 4.0);
    desk.drag(off, &[off + iced::Vector::new(0.0, 12.0)]);
    let bent = fade(&desk);
    assert!(bent.len() == 3 && bent[1].bend != 0.0, "{bent:?}");
}

#[test]
fn the_inspector_and_expanded_automation_leave_the_timeline_in_reach() {
    for size in SIZES {
        let mut desk = Desk::new(finished_cut(), size);
        dress(&mut desk);
        let voice = desk.lane_point(1, 2 * S, 30.0);
        desk.click_at(voice);
        desk.click("Automation");
        desk.at("Done");
        desk.lane_point(1, 2 * S, 100.0);
        desk.at("Play");
    }
}

#[test]
fn action_states_and_transport_anchors() {
    use iced::widget::{button::Status, text_editor};
    let theme = style::theme();
    let active = style::ghost(&theme, Status::Active);
    assert_ne!(
        active.background,
        style::ghost(&theme, Status::Hovered).background
    );
    assert_ne!(
        active.text_color,
        style::ghost(&theme, Status::Disabled).text_color
    );
    assert!(style::nav(true)(&theme, Status::Active).border.width > active.border.width);
    assert!(style::primary(&theme, Status::Pressed).border.width > active.border.width);
    assert!(
        style::editor(&theme, text_editor::Status::Focused { is_hovered: false })
            .border
            .width
            > 1.
    );
    let mut project = finished_cut();
    project.title = "Wide W 漢字 ".repeat(48);
    for size in [12., 18., 24.] {
        let fitted = style::fit(&project.title, 120., size);
        assert!(fitted.ends_with('…'));
        assert!(style::measure(&fitted, size) <= 120.);
    }
    let mut desk = Desk::new(project, layout::SMALLEST);
    let play = desk.at("Play");
    let line = desk.lane_point(1, 14 * S, 30.);
    desk.click_at(line);
    assert_eq!(desk.at("Play"), play);
    desk.at("Settings");
    let mut desk = Desk::new(finished_cut(), Size::new(1280., 800.));
    desk.click("Narration");
    assert!(desk.asks("Listen").is_empty());
}

#[test]
fn panel_changes_preserve_the_time_axis_and_the_active_edit() {
    for size in SIZES {
        let mut desk = Desk::new(finished_cut(), size);
        let line = desk.lane_point(1, 2 * S, 30.);
        desk.click_at(line);
        let selected = desk.studio.selected;
        let revision = desk.studio.session.revision();
        for panel in ["Media", "Narration", "Narration"] {
            desk.click(panel);
            assert_eq!(desk.lane_point(1, 2 * S, 30.), line);
            assert_eq!(desk.studio.selected, selected);
            assert_eq!(desk.studio.playhead, 2 * S);
        }
        desk.apply(vec![
            Message::ResizeStart(layout::Side::Inspector),
            Message::ResizePanel(iced::Point::new(size.width - 400., 0.)),
        ]);
        assert_eq!(desk.lane_point(1, 2 * S, 30.), line);
        assert_eq!(desk.studio.session.revision(), revision);
        let other = desk.studio.session.project().tracks[2].id;
        desk.apply(vec![Message::TrackEditor(Some(other))]);
        assert!(desk.studio.selected.is_none());
    }
}
