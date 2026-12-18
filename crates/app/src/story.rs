//! The story panel: scenes in order, each with the lines spoken in it, beside the timeline. A line
//! is one sound clip with speech: its timed words when the take has word timings, otherwise its
//! script or name, untimed but still a place to jump to. Clicking a word or line selects the clip
//! and seeks; while playing, the word under the playhead is lit.

use crate::style;
use crate::timeline::ClipRef;
use cueframe_core::{Media, Micros, Project, TrackKind};
use iced::widget::{Row, button, column, container, row, scrollable, text};
use iced::{Element, Length};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start_us: Micros,
    pub end_us: Micros,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Timed(Vec<Word>),
    /// No word timings: the script or the media's name.
    Untimed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub clip: ClipRef,
    pub speaker: Option<String>,
    pub start_us: Micros,
    pub said: Said,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// The scene, or `None` for lines outside every scene.
    pub scene: Option<(Uuid, String)>,
    pub start_us: Micros,
    pub end_us: Micros,
    pub lines: Vec<Line>,
}

/// Every speech line in timeline order, under the scene its start falls in.
pub fn outline(project: &Project) -> Vec<Section> {
    let mut lines: Vec<Line> = project
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Narration | TrackKind::Recording))
        .filter(|t| t.kind.media() == Media::Audio)
        .flat_map(|track| track.clips.iter().map(move |clip| (track, clip)))
        .map(|(track, clip)| {
            let speaker = clip
                .speaker_id
                .or(track.speaker_id)
                .and_then(|id| project.cast.iter().find(|s| s.id == id))
                .map(|s| s.name.clone());
            let said = match project.spoken(clip) {
                Some(spoken) => Said::Timed(
                    spoken
                        .words
                        .iter()
                        .map(|w| Word {
                            text: spoken.text[w.start..w.end].to_owned(),
                            start_us: w.start_us,
                            end_us: w.end_us,
                        })
                        .collect(),
                ),
                None => Said::Untimed(clip.performance.as_ref().map_or_else(
                    || {
                        project
                            .asset(clip.asset_id)
                            .map_or_else(|| "Missing media".to_owned(), |a| a.name.clone())
                    },
                    cueframe_core::Performance::plain_text,
                )),
            };
            Line {
                clip: ClipRef {
                    track: track.id,
                    clip: clip.id,
                },
                speaker,
                start_us: clip.start_us,
                said,
            }
        })
        .filter(|line| !matches!(&line.said, Said::Timed(words) if words.is_empty()))
        .collect();
    lines.sort_by_key(|l| l.start_us);
    let mut sections: Vec<Section> = project
        .scenes
        .iter()
        .map(|s| Section {
            scene: Some((s.id, s.name.clone())),
            start_us: s.start_us,
            end_us: s.end_us,
            lines: Vec::new(),
        })
        .collect();
    let mut outside: Vec<Line> = Vec::new();
    for line in lines {
        match sections
            .iter_mut()
            .find(|s| (s.start_us..s.end_us).contains(&line.start_us))
        {
            Some(section) => section.lines.push(line),
            None => outside.push(line),
        }
    }
    if !outside.is_empty() {
        sections.push(Section {
            scene: None,
            start_us: outside[0].start_us,
            end_us: outside.last().map_or(0, |l| l.start_us),
            lines: outside,
        });
        sections.sort_by_key(|s| s.start_us);
    }
    sections
}

/// The word being spoken at `at`, by line and word index.
pub fn current(sections: &[Section], at: Micros) -> Option<(ClipRef, usize)> {
    sections
        .iter()
        .flat_map(|s| &s.lines)
        .find_map(|line| match &line.said {
            Said::Timed(words) => words
                .iter()
                .position(|w| at >= w.start_us && at < w.end_us)
                .map(|i| (line.clip, i)),
            Said::Untimed(_) => None,
        })
}

/// The panel. `jump` selects a clip and seeks.
pub fn view<'a, M: Clone + 'a>(
    sections: &[Section],
    playhead: Micros,
    selected: Option<ClipRef>,
    jump: impl Fn(ClipRef, Micros) -> M,
    close: M,
) -> Element<'a, M> {
    let lit = current(sections, playhead);
    let mut body = column![].spacing(18);
    if sections.is_empty() {
        body = body.push(style::label(
            "Scenes and spoken lines appear here once the project has narration or recordings.",
        ));
    }
    for section in sections {
        let title = section
            .scene
            .as_ref()
            .map_or("Outside scenes", |s| s.1.as_str());
        let mut part = column![
            button(
                row![
                    text(title.to_owned())
                        .size(14)
                        .font(style::BOLD)
                        .width(Length::Fill),
                    style::label(style::time(section.end_us.saturating_sub(section.start_us))),
                ]
                .spacing(8)
            )
            .style(style::ghost)
            .padding([2, 0])
            .on_press_maybe(
                section
                    .lines
                    .first()
                    .map(|l| jump(l.clip, section.start_us))
            ),
        ]
        .spacing(8);
        for line in &section.lines {
            let chosen = selected == Some(line.clip);
            let words: Element<'a, M> = match &line.said {
                Said::Timed(words) => words
                    .iter()
                    .enumerate()
                    .fold(Row::new().spacing(2), |row, (i, word)| {
                        let now = lit == Some((line.clip, i));
                        row.push(
                            button(text(word.text.clone()).size(13))
                                .padding([1, 3])
                                .style(style::chip(now))
                                .on_press(jump(line.clip, word.start_us)),
                        )
                    })
                    .wrap()
                    .into(),
                Said::Untimed(said) => button(
                    column![
                        text(said.chars().take(400).collect::<String>()).size(13),
                        style::label("Untimed"),
                    ]
                    .spacing(2),
                )
                .style(style::ghost)
                .on_press(jump(line.clip, line.start_us))
                .into(),
            };
            let who = line
                .speaker
                .clone()
                .unwrap_or_else(|| "Unassigned".to_owned());
            part = part.push(
                container(
                    column![
                        style::label(format!("{who} · {}", style::time(line.start_us))),
                        words
                    ]
                    .spacing(4),
                )
                .padding(8)
                .style(if chosen { style::card } else { style::panel }),
            );
        }
        body = body.push(part);
    }
    container(
        column![
            row![
                style::heading("Story"),
                iced::widget::Space::new().width(Length::Fill),
                button(text("Hide").size(12))
                    .style(style::ghost)
                    .on_press(close),
            ],
            scrollable(body).height(Length::Fill),
        ]
        .spacing(12),
    )
    .padding(16)
    .width(300)
    .height(Length::Fill)
    .style(style::panel)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::align::{Alignment, Heard, align};
    use cueframe_core::{Asset, AssetKind, Clip, Command, Speaker};

    const S: Micros = 1_000_000;

    #[test]
    fn lines_sit_under_their_scenes_and_the_current_word_follows_the_playhead() {
        let mut project = Project::new("Story");
        let speaker = Speaker::new("Ava".into(), None);
        let ava = speaker.id;
        project.set_speaker(speaker).unwrap();
        let (timed, untimed) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, name) in [(timed, "Intro take"), (untimed, "Field recording")] {
            project
                .add_asset(Asset {
                    id,
                    name: name.into(),
                    kind: AssetKind::Audio,
                    file: format!("{id}.wav"),
                    duration_us: Some(4 * S),
                    sound: None,
                })
                .unwrap();
        }
        let text = "hello there".to_owned();
        let words = align(
            &text,
            &[
                Heard {
                    word: "hello".into(),
                    start_us: 0,
                    end_us: S / 2,
                },
                Heard {
                    word: "there".into(),
                    start_us: S,
                    end_us: 3 * S / 2,
                },
            ],
        );
        project
            .set_alignment(
                timed,
                Alignment {
                    text,
                    fingerprint: "f".into(),
                    words,
                },
            )
            .unwrap();
        let narration = project.tracks[1].id;
        let recording = project.tracks[3].id;
        let mut line = Clip::new(timed, 5 * S, 0, 2 * S);
        line.speaker_id = Some(ava);
        let first = project.insert_clip(narration, Media::Audio, line).unwrap();
        project
            .insert_clip(
                recording,
                Media::Audio,
                Clip::new(untimed, 20 * S, 0, 4 * S),
            )
            .unwrap();
        project
            .apply(Command::AddScene {
                name: "Opening".into(),
                start_us: 0,
                end_us: 10 * S,
                id: None,
            })
            .unwrap();

        let sections = outline(&project);
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].scene.as_ref().unwrap().1, "Opening");
        assert_eq!(sections[0].lines[0].speaker.as_deref(), Some("Ava"));
        assert_eq!(
            sections[0].lines[0].said,
            Said::Timed(vec![
                Word {
                    text: "hello".into(),
                    start_us: 5 * S,
                    end_us: 5 * S + S / 2
                },
                Word {
                    text: "there".into(),
                    start_us: 6 * S,
                    end_us: 6 * S + S / 2
                },
            ])
        );
        assert_eq!(
            sections[1].scene, None,
            "lines outside scenes stay reachable"
        );
        assert_eq!(
            sections[1].lines[0].said,
            Said::Untimed("Field recording".into())
        );
        let clip = ClipRef {
            track: narration,
            clip: first,
        };
        assert_eq!(current(&sections, 6 * S + 1), Some((clip, 1)));
        assert_eq!(current(&sections, 5 * S + 3 * S / 4), None, "between words");
    }
}
