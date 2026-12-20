use super::*;
use crate::desk::{Desk, finished_cut};
use crate::{EngineState, Page, narration};
use iced::Size;

fn voice() -> Profile {
    Profile {
        id: "ryan".into(),
        name: "Ryan".into(),
        language: "en".into(),
        voice_type: "preset".into(),
        preset_voice_id: None,
    }
}

/// Narration open on “How it's said”, for a voice that can't do what `left_out` names.
pub fn directing(size: Size, left_out: &[&str]) -> Desk {
    let mut desk = Desk::new(finished_cut(), size);
    desk.studio.engine = EngineState::Ready;
    desk.studio.voices.loaded = true;
    desk.studio.voices.profiles = vec![voice()];
    desk.studio.narration.ready = true;
    desk.studio.page = Page::Narration;
    let names = left_out.iter().map(|&name| name.to_owned()).collect();
    for message in [
        narration::Message::PickVoice(voice()),
        narration::Message::Limits(Ok(("ryan".into(), names))),
        narration::Message::Directing(Message::Toggle),
    ] {
        say(&mut desk, message);
    }
    desk
}

/// Acts on a message but leaves the work it starts undone: no engine is asked anything.
fn say(desk: &mut Desk, message: narration::Message) {
    drop(desk.studio.update(crate::Message::Narration(message)));
}

fn tell(desk: &mut Desk, message: Message) {
    say(desk, narration::Message::Directing(message));
}

#[test]
fn a_preset_shows_its_values_undoes_and_never_claims_what_the_voice_leaves_out() {
    let mut desk = directing(Size::new(1440.0, 900.0), &[]);
    let documentary = Delivery::presets()[0].1.clone();
    tell(&mut desk, Message::Preset(documentary.clone()));
    assert_eq!(desk.studio.session.project().delivery, documentary);
    let (does, left_out) = applied(&documentary, &[]);
    assert_eq!(does, [INSTRUCTION, "calm", "-1.0 semitones"]);
    assert_eq!(left_out, [] as [String; 0]);
    desk.at("Next take: written direction · calm · -1.0 semitones");

    // The same delivery with a voice that only speaks: the pitch is all it gets.
    let limits = ["calm".to_owned(), INSTRUCTION.to_owned()];
    say(
        &mut desk,
        narration::Message::Limits(Ok(("ryan".into(), limits.to_vec()))),
    );
    desk.at("Next take: -1.0 semitones");
    desk.at("This voice can't follow: written direction, calm. The take is made without it.");

    // Another voice's limits say nothing about this one.
    say(
        &mut desk,
        narration::Message::Limits(Ok(("maya".into(), vec![]))),
    );
    assert!(desk.find("Next take: -1.0 semitones").is_err());

    drop(desk.studio.update(crate::Message::Undo));
    assert!(desk.studio.session.project().delivery.is_plain());

    // A line of its own leaves the project alone.
    tell(&mut desk, Message::Own(true));
    tell(&mut desk, Message::Preset(documentary));
    assert!(desk.studio.session.project().delivery.is_plain());
    desk.at("Documentary");
}

#[test]
fn a_pronunciation_is_tried_in_two_sentences_then_listed_edited_and_removed() {
    let mut desk = directing(Size::new(1440.0, 900.0), &[]);
    let project = desk.studio.session.project().clone();
    let panel = |word: &str, say: &str| Panel {
        rule: Pronunciation {
            word: word.into(),
            say: say.into(),
            match_case: false,
        },
        ..Panel::default()
    };
    let nothing = Performance::default();
    let typed = Performance::from_text("Siobhan waves. Nobody sees. Ask Siobhan!");
    let name = panel("Siobhan ", "shi-VAWN");
    assert_eq!(
        name.sentences(&project, &typed),
        "Siobhan waves. Ask Siobhan!"
    );
    assert_eq!(
        name.sentences(&project, &nothing),
        "This is Siobhan. Say Siobhan once more."
    );

    for message in [
        Message::Word("Siobhan ".into()),
        Message::Say("shi-VAWN".into()),
        Message::Save,
    ] {
        tell(&mut desk, message);
    }
    let first = panel("Siobhan", "shi-VAWN").rule;
    assert_eq!(
        desk.studio.session.project().pronunciations,
        std::slice::from_ref(&first)
    );
    assert_eq!(desk.studio.narration.direction.rule.word, "");

    // A second entry for the word is refused and stays in the form to fix.
    tell(&mut desk, Message::Word("siobhan".into()));
    tell(&mut desk, Message::Say("sigh".into()));
    tell(&mut desk, Message::Save);
    assert_eq!(desk.studio.session.project().pronunciations.len(), 1);
    assert!(desk.studio.narration.direction.problem.is_some());
    assert_eq!(desk.studio.narration.direction.rule.word, "siobhan");

    tell(&mut desk, Message::Edit(first));
    tell(&mut desk, Message::Say("shiv-AWN".into()));
    tell(&mut desk, Message::Save);
    let second = panel("Siobhan", "shiv-AWN").rule;
    assert_eq!(
        desk.studio.session.project().pronunciations,
        std::slice::from_ref(&second)
    );
    tell(&mut desk, Message::Remove(second));
    assert_eq!(desk.studio.session.project().pronunciations, []);
}

#[test]
fn a_late_preview_is_not_played_for_another_word() {
    let project = Project::new("Names");
    let mut panel = Panel::default();
    let written = Performance::default();
    let mut send = |message| {
        let voice = voice();
        let (task, ask) = panel.update(message, &project, (&written, None), Some(&voice));
        drop(task);
        (ask, panel.job.as_ref().map(|job| job.0))
    };
    send(Message::Word("Louth".into()));
    send(Message::Say("lowth".into()));
    let first = send(Message::Listen).1.unwrap();
    send(Message::Say("LOW-th".into()));
    let heard = |request| Message::Heard(request, Ok((vec![1], vec![])));
    assert!(matches!(send(heard(first)).0, Ask::Nothing));
    let second = send(Message::Listen).1.unwrap();
    assert!(matches!(send(heard(second)).0, Ask::Play(_)));
}
