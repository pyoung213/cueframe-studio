//! The caption editor, driven by clicks and keys over a cut whose last line has timed words.

use super::*;
use desk::{Desk, S, caption_cut};
use iced::Size;

fn desk() -> Desk {
    let mut desk = Desk::new(caption_cut(), Size::new(1440.0, 900.0));
    desk.click("Captions");
    desk
}

fn on_screen(desk: &mut Desk, words: &str) -> bool {
    desk.survey().iter().any(|f| f.name.contains(words))
}

fn cues(desk: &Desk) -> Vec<cueframe_core::captions::Cue> {
    desk.studio.session.project().captions().0
}

#[test]
fn a_caption_is_rewritten_over_its_picture_undone_and_restored() {
    let mut desk = desk();
    desk.click("Next");
    assert!(desk.studio.playhead > 13 * S, "{}", desk.studio.playhead);
    let shown = |desk: &Desk| desk.studio.preview_caption().unwrap().0;
    assert_eq!(shown(&desk), "The sky is just waking up.");
    let field = desk.at("caption-words");
    desk.click_at(field.center());
    desk.hold(iced::keyboard::Modifiers::empty());
    desk.typed(" Wow");
    let typed = shown(&desk);
    assert!(typed.contains(" Wow"), "seen before saving: {typed}");
    assert!(!cues(&desk)[1].corrected);
    desk.click("Save");
    assert_eq!(cues(&desk)[1].text, typed);
    assert!(cueframe_core::captions::srt(&cues(&desk)).contains(&typed));
    assert!(cueframe_core::captions::vtt(&cues(&desk)).contains(&typed));
    desk.apply(vec![Message::Undo]);
    assert_eq!(shown(&desk), "The sky is just waking up.");
    desk.apply(vec![Message::Redo]);
    assert_eq!(shown(&desk), typed);
    desk.click("Use the spoken words");
    assert_eq!(shown(&desk), "The sky is just waking up.");
}

#[test]
fn going_to_another_caption_or_closing_keeps_what_was_typed() {
    let mut desk = desk();
    desk.click("Next");
    let field = desk.at("caption-words");
    desk.click_at(field.center());
    desk.typed("!");
    desk.click("Previous");
    assert!(cues(&desk)[1].corrected);
    assert_eq!(desk.studio.preview_caption().unwrap().0, "Look north.");
    let field = desk.at("caption-words");
    desk.click_at(field.center());
    desk.typed("?");
    desk.key(iced::keyboard::key::Named::Escape);
    assert!(cues(&desk)[0].corrected);
    assert!(desk.studio.captions.is_none());
    assert_eq!(desk.studio.preview_caption(), None, "not in the video");
}

#[test]
fn a_retaken_line_keeps_its_correction_to_use_again() {
    let mut desk = desk();
    let key = cues(&desk)[1].key;
    desk.studio.command(Command::CaptionText {
        key,
        text: Some("The sky wakes up.".into()),
    });
    // The take's last words are cut away.
    let track = desk.studio.session.project().tracks[1].clone();
    let clip = track.clips[2].clone();
    desk.studio.command(Command::Trim {
        track: track.id,
        clip: clip.id,
        start_us: clip.start_us,
        end_us: clip.end_us() - 900_000,
    });
    desk.apply(vec![Message::Seek(14 * S)]);
    assert!(on_screen(&mut desk, "Its words were cut or retaken"));
    assert!(!cues(&desk).iter().any(|cue| cue.corrected));
    desk.click("Use on this caption");
    let (now, stale) = desk.studio.session.project().captions();
    assert!(now.iter().any(|cue| cue.text == "The sky wakes up."));
    assert_eq!(stale, Vec::<&cueframe_core::captions::Correction>::new());
    desk.apply(vec![Message::Undo]);
    assert_eq!(desk.studio.session.project().captions().1.len(), 1);
}

#[test]
fn without_timed_words_the_editor_says_what_to_do() {
    let mut desk = Desk::new(desk::finished_cut(), Size::new(1440.0, 900.0));
    desk.studio.speech = SpeechModel::Installed;
    desk.click("Captions");
    assert!(on_screen(&mut desk, "No captions yet"));
    assert!(matches!(
        desk.asks("Time words")[..],
        [Message::TimeWords(_)]
    ));
    let mut desk = Desk::new(Project::new("Blank"), Size::new(1440.0, 900.0));
    desk.click("Captions");
    desk.click("Write narration");
    assert_eq!(desk.studio.page, Page::Narration);
}

#[test]
fn choosing_a_clip_leaves_captions_and_a_look_redraws_the_picture() {
    let mut desk = desk();
    // A word in Story goes to its caption instead of its clip.
    let clip = desk.studio.session.project().tracks[1].clips[2].clone();
    let at = ClipRef {
        track: desk.studio.session.project().tracks[1].id,
        clip: clip.id,
    };
    desk.apply(vec![Message::Story(story::Action::Pick(at, 3, 15 * S))]);
    assert!(desk.studio.selected.is_none() && desk.studio.captions.is_some());
    let before = desk.studio.preview_caption();
    assert!(before.is_some());
    desk.click("Top");
    assert_ne!(desk.studio.preview_caption(), before, "drawn again");
    let music = desk.lane_point(2, 9 * S, 30.0);
    desk.click_at(music);
    assert!(desk.studio.captions.is_none());
}
