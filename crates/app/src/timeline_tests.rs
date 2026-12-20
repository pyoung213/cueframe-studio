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
    use iced::{Event, Vector, mouse};
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    let clip = desk.lane_point(2, 5 * S, 45.0);
    desk.click_at(clip);
    let grip = desk.lane_point(2, 0, 29.0) + Vector::new(15.0, 0.0);
    desk.click_at(clip);
    let press = [Event::Mouse(mouse::Event::ButtonPressed(
        mouse::Button::Left,
    ))];
    desk.hover(grip);
    let down = desk.send(&press);
    desk.apply(down);
    desk.hover(grip + Vector::new(60.0, 0.0));
    desk.key(Named::Escape);
    let up = desk.send(&[Event::Mouse(mouse::Event::ButtonReleased(
        mouse::Button::Left,
    ))]);
    desk.apply(up);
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
