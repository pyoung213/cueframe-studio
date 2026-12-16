use super::*;

fn chatterbox() -> Abilities {
    Abilities {
        tags: ["laugh", "cough", "sigh", "angry", "happy"]
            .map(String::from)
            .to_vec(),
        instruct: false,
    }
}

fn qwen() -> Abilities {
    Abilities {
        tags: vec![],
        instruct: true,
    }
}

fn speak(text: &str, instruct: Option<&str>, pitch: f32) -> Take {
    Take::Speak {
        text: text.into(),
        instruct: instruct.map(String::from),
        pitch_semitones: pitch,
    }
}

fn line() -> Performance {
    // "I tried. It did not work. But then it did!"
    let mut p = Performance::from_text("I tried. It did not work. But then it did!");
    let sad = Style {
        emotion: Emotion::Sad,
        pitch_semitones: -2.0,
    };
    p.style_range(9, 25, sad).unwrap();
    p.insert_cue(9, Cue::Breath).unwrap();
    p.insert_cue(26, Cue::Laugh).unwrap();
    p
}

#[test]
fn styling_splits_only_the_selected_words() {
    let p = line();
    assert_eq!(p.plain_text(), "I tried. It did not work. But then it did!");
    let texts: Vec<_> = p
        .parts
        .iter()
        .map(|part| match part {
            Part::Text { text, style } => format!("{text}|{:?}", style.emotion),
            Part::Cue { cue } => format!("<{cue:?}>"),
        })
        .collect();
    assert_eq!(
        texts,
        [
            "I tried. |Neutral",
            "<Breath>",
            "It did not work.|Sad",
            " |Neutral",
            "<Laugh>",
            "But then it did!|Neutral"
        ]
    );
}

#[test]
fn an_instruct_engine_gets_prose_and_breaths_become_gaps() {
    let compiled = line().compile(&qwen()).unwrap();
    assert_eq!(
        compiled.takes,
        [
            speak("I tried.", None, 0.0),
            Take::Silence { ms: BREATH_GAP_MS },
            speak(
                "It did not work.",
                Some("Speak in a sad, subdued tone."),
                -2.0
            ),
            speak("But then it did!", None, 0.0),
        ]
    );
    assert_eq!(compiled.unsupported, ["laugh"]);
}

#[test]
fn a_tag_engine_performs_cues_inline_and_reports_emotions_it_lacks() {
    let compiled = line().compile(&chatterbox()).unwrap();
    assert_eq!(
        compiled.takes,
        [
            speak("I tried.", None, 0.0),
            Take::Silence { ms: BREATH_GAP_MS },
            speak("It did not work.", None, -2.0),
            speak("[laugh] But then it did!", None, 0.0),
        ]
    );
    assert_eq!(compiled.unsupported, ["sad"]);

    let mut angry = Performance::from_text("Stop that.");
    angry
        .style_range(
            0,
            10,
            Style {
                emotion: Emotion::Angry,
                pitch_semitones: 0.0,
            },
        )
        .unwrap();
    angry.insert_cue(10, Cue::Cough).unwrap();
    assert_eq!(
        angry.compile(&chatterbox()).unwrap().takes,
        [speak("[angry] Stop that. [cough]", None, 0.0)]
    );
}

#[test]
fn pauses_and_bad_values_are_checked() {
    let mut p = Performance::from_text("One. Two.");
    p.insert_cue(4, Cue::Pause { ms: 800 }).unwrap();
    assert_eq!(
        p.compile(&qwen()).unwrap().takes,
        [
            speak("One.", None, 0.0),
            Take::Silence { ms: 800 },
            speak("Two.", None, 0.0)
        ]
    );

    let before = p.clone();
    assert!(p.insert_cue(4, Cue::Pause { ms: 10 }).is_err());
    assert!(
        p.style_range(
            0,
            3,
            Style {
                emotion: Emotion::Calm,
                pitch_semitones: 9.0
            }
        )
        .is_err()
    );
    assert!(p.style_range(0, 99, Style::default()).is_err());
    assert_eq!(p, before, "failed edits change nothing");
    assert!(Performance::from_text("").validate().is_err());
}

#[test]
fn non_ascii_text_splits_on_characters() {
    let mut p = Performance::from_text("Café — très bien");
    p.style_range(
        7,
        16,
        Style {
            emotion: Emotion::Happy,
            pitch_semitones: 1.0,
        },
    )
    .unwrap();
    assert_eq!(p.plain_text(), "Café — très bien");
    assert!(matches!(&p.parts[1], Part::Text { text, .. } if text == "très bien"));
}

#[test]
fn json_shape_is_stable() {
    let json = serde_json::to_value(line()).unwrap();
    assert_eq!(
        json["parts"][1],
        serde_json::json!({"kind": "cue", "cue": "breath"})
    );
    assert_eq!(json["parts"][2]["style"]["emotion"], "sad");
    let back: Performance = serde_json::from_value(json).unwrap();
    assert_eq!(back, line());
}

#[test]
fn removing_a_cue_rejoins_the_words_around_it() {
    let mut p = Performance::from_text("Hello there.");
    p.insert_cue(5, Cue::Laugh).unwrap();
    assert_eq!(p.parts.len(), 3);
    assert!(p.remove_cue(0).is_err(), "text is not a cue");
    p.remove_cue(1).unwrap();
    assert_eq!(p, Performance::from_text("Hello there."));
}
