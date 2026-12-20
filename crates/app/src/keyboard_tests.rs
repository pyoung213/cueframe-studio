//! The keyboard and the command list in an in-memory window.

use super::*;
use desk::{Desk, S, finished_cut};
use iced::Size;
use palette::Act;

fn places(desk: &Desk) -> Vec<(Micros, Micros)> {
    let tracks = desk.studio.session.project().tracks.iter();
    let clips = tracks.flat_map(|t| &t.clips);
    clips.map(|c| (c.start_us, c.end_us())).collect()
}

fn line_selected() -> Desk {
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    let line = desk.lane_point(1, 14 * S, 45.0);
    desk.click_at(line);
    desk.apply(vec![Message::Seek(15 * S)]);
    desk
}

#[test]
fn typing_in_a_field_never_edits_moves_or_plays() {
    let typed = "dialogue boxes, quick lines [and] more = 0 - 1";
    let field = |desk: &mut Desk, name: &str| {
        let before = places(desk);
        desk.typed(typed);
        for key in [Named::ArrowUp, Named::ArrowDown, Named::ArrowLeft] {
            desk.key(key);
        }
        for key in [Named::Space, Named::Backspace, Named::Delete, Named::Home] {
            desk.key(key);
        }
        assert!(desk.studio.playing.is_none(), "{name}");
        assert_eq!(desk.studio.playhead, 15 * S, "{name}");
        assert_eq!(desk.studio.marks, (None, None), "{name}");
        assert_eq!(places(desk), before, "{name}");
        assert!(desk.studio.selected.is_some(), "{name}");
        desk.key(Named::Escape);
        assert!(desk.focused().is_none(), "{name}");
        assert!(desk.studio.selected.is_some(), "Escape only leaves {name}");
    };
    let mut desk = line_selected();
    desk.apply(vec![Message::Act(Act::RenameClip)]);
    assert_eq!(desk.focused().as_deref(), Some("clip-label"));
    field(&mut desk, "a clip's name");

    desk.apply(vec![Message::Act(Act::RenameTrack)]);
    assert_eq!(desk.focused().as_deref(), Some("track-name"));
    field(&mut desk, "a track's name");
    assert!(desk.studio.rename.is_none());

    // Out of the field the same keys are shortcuts again.
    desk.key(Named::ArrowUp);
    assert!(desk.studio.playhead < 15 * S);
}

#[test]
fn a_shortcut_and_its_row_in_the_list_do_the_same() {
    for (search, keys) in [
        ("split clip", "s"),
        ("mark in", "i"),
        ("trim clip end", "w"),
    ] {
        let mut by_key = line_selected();
        by_key.typed(keys);
        let mut by_list = line_selected();
        by_list.click("Commands and shortcuts");
        by_list.typed(search);
        by_list.key(Named::Enter);
        assert!(by_list.studio.palette.is_none());
        let state = |desk: &Desk| (places(desk), desk.studio.marks);
        assert_eq!(state(&by_key), state(&by_list), "{search}");
        assert_ne!(state(&by_key), state(&line_selected()), "{search}");
    }
}

#[test]
fn an_action_that_cannot_run_says_why_in_the_list_and_on_its_key() {
    let mut desk = Desk::new(finished_cut(), Size::new(1440.0, 900.0));
    desk.typed("w");
    assert_eq!(
        desk.studio.notice.as_deref(),
        Some("Select a clip to trim.")
    );
    desk.studio.notice = None;
    for entry in palette::ACTIONS {
        if let Some(reason) = desk.studio.blocked(entry.act) {
            assert!(reason.ends_with('.'), "{}: {reason}", entry.name);
        }
    }
    desk.apply(vec![Message::Act(Act::Commands)]);
    desk.typed("rename track");
    assert!(desk.find("Select a clip on the track first.").is_ok());
    desk.key(Named::Escape);
    assert!(desk.studio.palette.is_none());

    // Edit check opens where its findings are, and Escape comes back.
    desk.apply(vec![Message::Act(Act::CheckEdit)]);
    assert_eq!(desk.studio.page, Page::Settings(Section::Tools));
    assert!(desk.studio.edit_check.is_some());
    desk.key(Named::Escape);
    assert_eq!(desk.studio.page, Page::Editor);
    desk.apply(vec![Message::Export]);
    assert!(desk.studio.delivery.open);
    desk.key(Named::Escape);
    assert!(!desk.studio.delivery.open);
}

#[test]
fn the_arrows_keep_the_chosen_command_in_view() {
    let mut desk = line_selected();
    desk.apply(vec![Message::Act(Act::Commands)]);
    for _ in 0..palette::ACTIONS.len() {
        desk.key(Named::ArrowDown);
        let (_, row) = desk.studio.palette.clone().unwrap();
        let mut shown = palette::search("")
            .into_iter()
            .filter(|entry| desk.studio.applies(entry.act));
        desk.at(shown.nth(row).unwrap().name);
    }
}
