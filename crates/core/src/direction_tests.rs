use super::*;
use crate::performance::{Abilities, Cue, INSTRUCTION, Take};
use crate::{Asset, AssetKind, Command, SCHEMA_VERSION, Speaker, TurnTiming};

fn rule(word: &str, say: &str, match_case: bool) -> Pronunciation {
    Pronunciation {
        word: word.into(),
        say: say.into(),
        match_case,
    }
}

fn said(text: &str, rules: &[Pronunciation]) -> String {
    let direction = Direction {
        pronunciations: rules.to_vec(),
        delivery: None,
    };
    direction.sent(&Performance::from_text(text)).plain_text()
}

/// Two lines by one speaker, with a voice, in a project of their own.
fn script(lines: [&str; 2]) -> (Project, Vec<Uuid>) {
    let mut project = Project::new("Harbour");
    let host = Speaker::new("Host".into(), Some("ryan".into()));
    let id = host.id;
    project.set_speaker(host).unwrap();
    let turns = lines.map(|line| project.add_turn(id, Performance::from_text(line)).unwrap());
    (project, turns.to_vec())
}

fn render(project: &mut Project, turn: Uuid) {
    let id = Uuid::new_v4();
    let asset = Asset {
        id,
        name: "Take".into(),
        kind: AssetKind::Audio,
        file: format!("{id}.wav"),
        duration_us: Some(1_000_000),
        sound: None,
    };
    project
        .apply(Command::RenderTurn {
            turn,
            asset,
            start_us: None,
            timing: TurnTiming::Keep,
        })
        .unwrap();
}

#[test]
fn only_whole_words_are_replaced_and_capitals_count_when_asked() {
    let rules = [
        rule("Siobhan", "shi-VAWN", false),
        rule("US", "you ess", true),
    ];
    for (written, expected) in [
        ("Siobhan met SIOBHAN.", "shi-VAWN met shi-VAWN."),
        ("“Siobhan’s” boat, Siobhan!", "“shi-VAWN’s” boat, shi-VAWN!"),
        (
            "Siobhana and pre-Siobhan stay.",
            "Siobhana and pre-Siobhan stay.",
        ),
        ("Tell us about the US.", "Tell us about the you ess."),
        ("Café Siobhan été", "Café shi-VAWN été"),
    ] {
        assert_eq!(said(written, &rules), expected);
    }
    // “don” is no word in “don't”.
    assert_eq!(
        said("I don't, Don.", &[rule("don", "dawn", false)]),
        "I don't, dawn."
    );
}

#[test]
fn rules_that_name_each_other_are_applied_once_and_the_longest_wins() {
    let loops = [
        rule("Ana", "Ben", false),
        rule("Ben", "Ana", false),
        rule("Echo", "Echo Echo", false),
        rule("North Shore", "nor shore", false),
        rule("North", "norf", false),
    ];
    assert_eq!(
        said("Ana, Ben, Echo. North Shore, north.", &loops),
        "Ben, Ana, Echo Echo. nor shore, norf."
    );
    // Two entries for one word can't both hold; one that minds capitals goes first.
    let mut project = Project::new("Clash");
    let set = |pronunciations| Command::SetPronunciations { pronunciations };
    assert!(
        project
            .apply(set(vec![rule("Ana", "a", false), rule("ana", "b", false)]))
            .is_err()
    );
    assert!(project.apply(set(vec![rule(" Ana", "a", false)])).is_err());
    assert!(project.apply(set(vec![rule("Ana", " ", false)])).is_err());
    assert!(
        project.pronunciations.is_empty(),
        "a refused list changes nothing"
    );
    let pair = vec![rule("may", "mey", false), rule("May", "MY", true)];
    project.apply(set(pair.clone())).unwrap();
    assert_eq!(said("May may", &pair), "MY mey");
}

#[test]
fn replacements_keep_styles_and_never_swallow_a_cue() {
    let rules = [rule("North Shore", "nor shore", false)];
    let direction = Direction {
        pronunciations: rules.to_vec(),
        delivery: None,
    };
    let happy = Style {
        emotion: Emotion::Happy,
        pitch_semitones: 0.0,
    };
    let mut line = Performance::from_text("On North Shore now.");
    line.style_range(9, 14, happy).unwrap();
    assert_eq!(direction.sent(&line).plain_text(), "On nor shore now.");
    direction.sent(&line).validate().unwrap();
    line.insert_cue(8, Cue::Breath).unwrap();
    assert_eq!(direction.sent(&line), line, "a breath splits the name");
}

#[test]
fn a_project_without_rules_sends_exactly_what_was_written() {
    let (mut project, turns) = script(["Siobhan is here.", "Ask Siobhan."]);
    let written = project.turns[0].performance.clone();
    let sent = project.direction(&written, None).sent(&written);
    assert_eq!(
        serde_json::to_string(&sent).unwrap(),
        r#"{"parts":[{"kind":"text","text":"Siobhan is here.","style":{"emotion":"neutral","pitch_semitones":0.0}}]}"#
    );
    render(&mut project, turns[0]);
    let saved = String::from_utf8(project.to_json().unwrap()).unwrap();
    for field in ["pronunciations", "\"direction\"", "instruction"] {
        assert!(!saved.contains(field), "{field} is written only when used");
    }
}

#[test]
fn a_name_is_said_one_way_in_two_turns_while_the_script_keeps_its_spelling() {
    let (mut project, turns) = script(["Siobhan is here.", "Ask Siobhan."]);
    for turn in &turns {
        render(&mut project, *turn);
    }
    assert_eq!(project.outdated_takes(), 0);
    let before = project.clone();
    project
        .apply(Command::SetPronunciations {
            pronunciations: vec![
                rule("Siobhan", "shi-VAWN", false),
                rule("Cork", "cork", false),
            ],
        })
        .unwrap();
    assert_eq!(project.outdated_takes(), 2, "both takes say it the old way");
    assert_eq!(project.tracks, before.tracks, "and are left as they were");
    for turn in &turns {
        let line = project.turns.iter().find(|t| t.id == *turn).unwrap();
        let direction = project.direction(&line.performance, Some(line.speaker_id));
        assert!(
            direction
                .sent(&line.performance)
                .plain_text()
                .contains("shi-VAWN")
        );
        assert_eq!(direction.pronunciations.len(), 1, "only the rule it used");
        render(&mut project, *turn);
        let (_, clip) = project.turn_clip(*turn).unwrap();
        assert!(
            clip.performance
                .as_ref()
                .unwrap()
                .plain_text()
                .contains("Siobhan")
        );
    }
    assert_eq!(project.outdated_takes(), 0);
    let reopened = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(reopened, project);
}

#[test]
fn words_keep_their_own_spelling_and_take_the_time_of_what_was_said() {
    let heard = |words: &[(&str, u64, u64)]| -> Vec<Heard> {
        words
            .iter()
            .map(|&(word, start_us, end_us)| Heard {
                word: word.into(),
                start_us,
                end_us,
            })
            .collect()
    };
    let direction = Direction {
        pronunciations: vec![
            rule("Siobhan", "shiv awn", false),
            rule("Louth", "low eth", false),
        ],
        delivery: None,
    };
    let line = Performance::from_text("Ask Siobhan in Louth now.");
    let words = direction.align(
        &line,
        &heard(&[
            ("ask", 0, 100),
            ("shiv", 100, 200),
            ("awn", 200, 400),
            ("in", 400, 500),
            ("Louth", 500, 800),
            ("now", 800, 900),
        ]),
    );
    let text = line.plain_text();
    let timed: Vec<_> = words
        .iter()
        .map(|w| (&text[w.start..w.end], w.timing))
        .collect();
    let at = |start_us, end_us| Timing::Heard { start_us, end_us };
    assert_eq!(
        timed,
        [
            ("Ask", at(0, 100)),
            ("Siobhan", at(100, 400)),
            ("in", at(400, 500)),
            ("Louth", at(500, 800)),
            ("now", at(800, 900)),
        ]
    );
    assert_eq!(
        Direction::default().align(&line, &heard(&[("ask", 0, 9)])),
        align::align(&text, &heard(&[("ask", 0, 9)]))
    );
}

#[test]
fn a_delivery_reaches_only_engines_that_can_follow_it() {
    let (mut project, _) = script(["One. Two.", "Three."]);
    let (name, documentary) = Delivery::presets()[0].clone();
    assert_eq!((documentary.name(), name), ("Documentary", "Documentary"));
    project
        .apply(Command::SetDelivery {
            delivery: documentary.clone(),
        })
        .unwrap();
    let mut line = project.turns[0].performance.clone();
    let loud = Style {
        emotion: Emotion::Excited,
        pitch_semitones: 2.0,
    };
    line.style_range(5, 9, loud).unwrap();
    line.insert_cue(0, Cue::Laugh).unwrap();
    let sent = project.direction(&line, None).sent(&line);

    let follows = Abilities {
        tags: vec!["laugh".into()],
        instruct: true,
    };
    let done = sent.compile(&follows).unwrap();
    assert_eq!(done.unsupported, [] as [std::string::String; 0]);
    let [
        Take::Speak {
            text,
            instruct,
            pitch_semitones,
        },
        Take::Speak {
            instruct: second,
            pitch_semitones: raised,
            ..
        },
    ] = &done.takes[..]
    else {
        panic!("{:?}", done.takes)
    };
    assert_eq!(
        text, "[laugh] One.",
        "the cue stays with the words after it"
    );
    let instruct = instruct.as_ref().unwrap();
    assert!(instruct.starts_with(&documentary.instruction) && instruct.contains("calm"));
    assert!((pitch_semitones + 1.0).abs() < 1e-6);
    let second = second.as_ref().unwrap();
    assert!(second.contains("excited") && !second.contains("calm"));
    assert!((raised - 1.0).abs() < 1e-6, "emphasis adds to the delivery");

    let plain = sent.compile(&Abilities::default()).unwrap();
    assert_eq!(plain.unsupported, [INSTRUCTION, "laugh", "calm", "excited"]);
    assert!(
        plain
            .takes
            .iter()
            .all(|take| matches!(take, Take::Speak { instruct: None, .. }))
    );
}

#[test]
fn the_nearest_delivery_wins_and_changing_it_marks_the_takes_it_would_alter() {
    let (mut project, turns) = script(["One.", "Two."]);
    for turn in &turns {
        render(&mut project, *turn);
    }
    let presets = Delivery::presets();
    let line = &mut project.turns[1].performance;
    line.delivery = Some(Delivery::default());
    render(&mut project, turns[1]);
    let set = Command::SetDelivery {
        delivery: presets[2].1.clone(),
    };
    project.apply(set).unwrap();
    assert!(project.outdated(project.turn_clip(turns[0]).unwrap().1));
    assert!(
        !project.outdated(project.turn_clip(turns[1]).unwrap().1),
        "a line with its own delivery does not follow the project"
    );
    let own = project.turns[1].performance.clone();
    assert_eq!(project.direction(&own, None).sent(&own).delivery, None);
    let first = project.turns[0].performance.clone();
    project.cast[0].delivery.pitch_semitones = 3.0;
    let delivered = project.direction(&first, Some(project.cast[0].id)).delivery;
    assert_eq!(delivered, Some(Delivery::from(project.cast[0].delivery)));

    let mut wild = presets[0].1.clone();
    wild.pitch_semitones = f32::NAN;
    assert!(
        project
            .apply(Command::SetDelivery { delivery: wild })
            .is_err()
    );
}

#[test]
fn projects_from_before_open_without_rules_and_write_the_new_format() {
    let (project, _) = script(["One.", "Two."]);
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 31.into();
    let opened = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(opened.schema_version, SCHEMA_VERSION);
    assert!(opened.pronunciations.is_empty() && opened.delivery.is_plain());
    assert_eq!(opened.turns, project.turns);
}
