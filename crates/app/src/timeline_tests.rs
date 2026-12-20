//! Editing on the timeline with a real pointer and keyboard, in an in-memory window.

use super::*;
use desk::{Desk, S, finished_cut};
use iced::Size;
use iced::keyboard::key::Named;

/// The music clip's fades, in seconds, and its place on the timeline.
fn music(desk: &Desk) -> (Option<f64>, Option<f64>, Micros, Micros) {
    let clip = &desk.studio.session.project().tracks[2].clips[0];
    let length = |edge| clip.fade(edge).map(|fade| fade.length_us as f64 / 1e6);
    (
        length(Edge::In),
        length(Edge::Out),
        clip.start_us,
        clip.end_us(),
    )
}

#[test]
fn corner_handles_fade_and_bend_without_automation_and_edges_still_trim() {
    use iced::Vector;
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let px = desk.studio.px_per_s;
    // With no fade the grip rests 15 px inside the corner; the drag counts from the press.
    let grip = desk.lane_point(2, 18 * S, 29.0) - Vector::new(15.0, 0.0);
    desk.drag(
        grip,
        &[
            grip - Vector::new(30.0, 0.0),
            grip - Vector::new(1.8 * px, 0.0),
        ],
    );
    let close = |fade: Option<f64>, want: f64| fade.is_some_and(|f| (f - want).abs() < 0.02);
    let (fade_in, fade_out, start, end) = music(&desk);
    assert!(fade_in.is_none() && close(fade_out, 1.8), "{fade_out:?}");
    assert_eq!((start, end), (0, 18 * S), "a fade never trims");
    assert!(desk.studio.drawing.is_none(), "no automation mode");
    assert_eq!(
        desk.studio.selected.map(|at| at.track),
        Some(desk.studio.session.project().tracks[2].id)
    );

    let middle = desk.lane_point(2, 18 * S, 29.0) - Vector::new(0.9 * px, 0.0);
    let middle = middle + Vector::new(0.0, (timeline::LANE_H - 41.0) / 2.0);
    desk.drag(middle, &[middle - Vector::new(0.0, 6.0)]);
    let clip = |desk: &Desk| desk.studio.session.project().tracks[2].clips[0].clone();
    let bent = clip(&desk).fade(Edge::Out).unwrap();
    assert!(
        bent.bend < -0.2,
        "pulled up, it stays loud longer: {bent:?}"
    );

    // Near the very edge the pointer trims, and the fade moves with the new end.
    let edge = desk.lane_point(2, 18 * S, 45.0) - Vector::new(2.0, 0.0);
    desk.drag(
        edge,
        &[
            edge - Vector::new(20.0, 0.0),
            edge - Vector::new(0.3 * px, 0.0),
        ],
    );
    assert!(music(&desk).3 < 18 * S);
    desk.click("Undo");
    desk.click("Undo");
    assert_eq!(clip(&desk).fade(Edge::Out).unwrap().bend, 0.0);
    desk.click("Undo");
    assert!(
        clip(&desk).automation.is_empty(),
        "one step for each gesture"
    );
    assert!(!desk.studio.session.can_undo());
}

#[test]
fn escape_drops_a_fade_drag_and_short_clips_offer_exact_fades_instead() {
    use iced::Vector;
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    let clip = desk.lane_point(2, 5 * S, 45.0);
    desk.click_at(clip);
    let grip = desk.lane_point(2, 0, 29.0) + Vector::new(15.0, 0.0);
    desk.click_at(clip);
    desk.press_down(grip);
    desk.hover(grip + Vector::new(60.0, 0.0));
    desk.key(Named::Escape);
    desk.let_go();
    assert!(!desk.studio.session.can_undo(), "nothing was committed");
    assert!(desk.studio.selected.is_some(), "and the clip stays chosen");
    desk.key(Named::Escape);
    assert!(desk.studio.selected.is_none());

    // At the widest zoom the clip is too narrow for handles: dragging there moves it as before.
    desk.apply(vec![Message::Zoom(5.0)]);
    let voice = desk.lane_point(1, 14 * S, 29.0);
    desk.click_at(voice);
    assert!(!desk.studio.session.can_undo());
    desk.studio.playhead = 16 * S;
    desk.typed("]");
    let fade = |desk: &Desk| {
        desk.studio.session.project().tracks[1].clips[2]
            .fade(Edge::Out)
            .map(|fade| fade.length_us)
    };
    assert_eq!(fade(&desk), Some(S));
    let field = desk.at("fade-out").center();
    desk.double_click(field);
    desk.key(Named::End);
    for _ in 0..8 {
        desk.key(Named::Backspace);
    }
    desk.typed("0.5");
    desk.key(Named::Enter);
    assert_eq!(fade(&desk), Some(S / 2), "{:?}", desk.studio.notice);
}

fn de_ess(desk: &Desk) -> Vec<cueframe_core::GainPoint> {
    let clip = &desk.studio.session.project().tracks[1].clips[2];
    clip.curve(Parameter::DeEss).to_vec()
}

/// The last voice line with its de-esser curve open.
fn de_essing() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let voice = desk.lane_point(1, 14 * S, 45.0);
    desk.click_at(voice);
    desk.typed("a");
    desk.click("De-esser");
    desk
}

#[test]
fn one_automation_point_moves_alone_and_the_pencil_draws_both_ways() {
    use iced::Vector;
    let mut desk = de_essing();
    let height = timeline::LANE_H + 76.0 - 41.0;
    // The curve starts flat at zero, along the bottom of the lane.
    let floor = desk.lane_point(1, 15 * S, 29.0 + height);
    let away = floor - Vector::new(20.0, 60.0);
    desk.click_at(away);
    assert_eq!(de_ess(&desk), [], "a click off the line adds nothing");
    assert_eq!(desk.studio.playhead.abs_diff(14 * S + S / 2), 0);

    desk.drag(
        floor,
        &[
            floor - Vector::new(0.0, 10.0),
            floor - Vector::new(0.0, height / 2.0),
        ],
    );
    let points = de_ess(&desk);
    assert_eq!(points.len(), 3, "its own point and the clip's two edges");
    assert!((points[1].level - 0.5).abs() < 0.02, "{points:?}");
    assert_eq!((points[0].level, points[2].level), (0.0, 0.0));

    // Dragging sideways moves the point and leaves no trail; Shift moves it a tenth as far.
    let held = floor - Vector::new(0.0, height / 2.0);
    desk.drag(
        held,
        &[held + Vector::new(10.0, 0.0), held + Vector::new(20.0, 0.0)],
    );
    assert_eq!(de_ess(&desk).len(), 3);
    desk.hold(iced::keyboard::Modifiers::SHIFT);
    let held = held + Vector::new(20.0, 0.0);
    desk.drag(held, &[held - Vector::new(0.0, height / 5.0)]);
    desk.hold(iced::keyboard::Modifiers::empty());
    let level = de_ess(&desk)[1].level;
    assert!((level - 0.52).abs() < 0.01, "{level}");
    for _ in 0..3 {
        desk.click("Undo");
    }
    assert!(!desk.studio.session.can_undo(), "one step for each drag");

    desk.typed("b");
    let right = desk.lane_point(1, 16 * S, 29.0 + height / 2.0);
    let left = desk.lane_point(1, 14 * S, 29.0 + height / 4.0);
    let across: Vec<_> = (1..=8)
        .map(|step| left + (right - left) * (step as f32 / 8.0))
        .collect();
    desk.drag(left, &across);
    let drawn = de_ess(&desk).len();
    assert!(drawn > 6, "{drawn}");
    let lower = Vector::new(0.0, 12.0);
    let back: Vec<_> = across.iter().rev().map(|at| *at + lower).collect();
    desk.drag(right + lower, &back);
    assert!(
        de_ess(&desk)
            .windows(2)
            .all(|p| p[0].source_us < p[1].source_us)
    );
    let clip = &desk.studio.session.project().tracks[1].clips[2];
    assert!(clip.automation.is_empty() && clip.curve(Parameter::Pan).is_empty());
    desk.click("Undo");
    desk.click("Undo");
    assert_eq!(de_ess(&desk), []);
}

#[test]
fn a_point_takes_exact_numbers_and_double_click_resets_it() {
    use iced::Vector;
    let mut desk = de_essing();
    let height = timeline::LANE_H + 76.0 - 41.0;
    let floor = desk.lane_point(1, 15 * S, 29.0 + height);
    desk.drag(floor, &[floor - Vector::new(0.0, 30.0)]);
    for (field, typed) in [("point-value", "40%"), ("point-time", "15.25")] {
        let place = desk.at(field).center();
        desk.double_click(place);
        desk.key(Named::End);
        for _ in 0..10 {
            desk.key(Named::Backspace);
        }
        desk.typed(typed);
        desk.key(Named::Enter);
        assert_eq!(desk.studio.notice, None);
    }
    let point = de_ess(&desk)[1];
    assert!((point.level - 0.4).abs() < 1e-6);
    let clip = &desk.studio.session.project().tracks[1].clips[2];
    assert_eq!(clip.timeline_at(point.source_us), 15 * S + S / 4);

    desk.apply(vec![
        Message::PointTyped(points::Field::Time, "40".into()),
        Message::PointSet(points::Field::Time),
    ]);
    assert_eq!(de_ess(&desk)[1], point, "refused past its neighbour");
    assert!(desk.studio.notice.take().is_some());

    let place = desk.lane_point(1, 15 * S + S / 4, 29.0 + height * 0.6);
    desk.double_click(place);
    assert_eq!(de_ess(&desk)[1].level, 0.0);
}

#[test]
fn tools_follow_the_selection_and_typing_never_changes_them() {
    let mut desk = de_essing();
    desk.typed("b");
    assert!(desk.studio.pencil);
    let music = desk.lane_point(0, 5 * S, 30.0);
    desk.click_at(music);
    assert!(desk.studio.drawing.is_none(), "a picture has no automation");
    desk.typed("a");
    assert!(desk.studio.drawing.is_none());
    let music = desk.lane_point(2, 5 * S, 45.0);
    desk.click_at(music);
    desk.typed("a");
    assert_eq!(desk.studio.parameter, Parameter::Volume);
    assert!(desk.find("De-esser").is_err());
    let voice = desk.lane_point(1, 14 * S, 45.0);
    desk.click_at(voice);
    desk.typed("a");
    assert_eq!(desk.studio.parameter, Parameter::DeEss, "as it was left");
    desk.key(Named::Escape);
    assert!(desk.studio.drawing.is_none() && desk.studio.selected.is_some());

    let name = desk.at("My Voice").center();
    desk.double_click(name);
    desk.typed("abba");
    assert!(desk.studio.drawing.is_none());
    desk.key(Named::Enter);
    assert_eq!(desk.studio.session.project().tracks[3].name, "abba");

    // Escape in the middle of a stroke, then a release, leaves the curve alone.
    let voice = desk.lane_point(1, 14 * S, 45.0);
    desk.click_at(voice);
    desk.typed("b");
    let undo = desk.studio.session.revision();
    let at = desk.lane_point(1, 15 * S, 80.0);
    desk.press_down(at);
    desk.hover(at + iced::Vector::new(30.0, 10.0));
    desk.key(Named::Escape);
    desk.let_go();
    assert_eq!(desk.studio.session.revision(), undo);
    assert!(
        desk.studio.drawing.is_some(),
        "the first Escape only drops it"
    );
}

#[test]
fn choosing_a_clip_keeps_the_timeline_scrolled() {
    use iced::mouse::{Event::WheelScrolled, ScrollDelta};
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let place = desk.lane_point(1, 20 * S, 45.0);
    desk.hover(place);
    let scrolled = desk.send(&[iced::Event::Mouse(WheelScrolled {
        delta: ScrollDelta::Pixels { x: -200.0, y: 0.0 },
    })]);
    desk.apply(scrolled);
    let before = desk.scrolled_x("timeline");
    let line = desk.lane_point(1, 14 * S, 45.0);
    desk.click_at(line);
    assert!(desk.studio.selected.is_some());
    assert!(before > 150.0, "{before}");
    assert_eq!(desk.scrolled_x("timeline"), before);
}

#[test]
fn the_clip_menu_runs_the_same_actions_as_the_keyboard() {
    let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
    let line = desk.lane_point(1, 14 * S, 45.0);
    desk.right_click(line);
    // The playhead is elsewhere, so splitting is listed but refused.
    assert!(desk.asks("Split clip at playhead").is_empty());
    desk.key(Named::Escape);
    assert!(desk.find("Split clip at playhead").is_err());
    assert!(desk.studio.selected.is_some());
    desk.apply(vec![Message::Seek(15 * S)]);
    desk.right_click(line);
    desk.click("Split clip at playhead");
    assert_eq!(desk.studio.session.project().tracks[1].clips.len(), 4);
    desk.right_click(line);
    desk.click("Rename clip");
    assert_eq!(desk.focused().as_deref(), Some("clip-label"));
    desk.typed("Opening");
    desk.key(Named::Enter);
    let clip = &desk.studio.session.project().tracks[1].clips[2];
    assert_eq!(clip.label.as_deref(), Some("Opening"));
    desk.right_click(line);
    desk.click("Show automation");
    assert!(desk.studio.drawing.is_some());
    desk.key(Named::Escape);
    desk.right_click(line);
    desk.click_top("Delete clip");
    assert_eq!(desk.studio.session.project().tracks[1].clips.len(), 3);
}
