//! The story panel: scenes in order, each with the lines spoken in it, beside the timeline. A line
//! is one sound clip with speech: its timed words when the take has word timings, otherwise its
//! script or name, untimed but still a place to jump to. Clicking a word or line selects the clip
//! and seeks; while playing, the word under the playhead is lit.

use crate::style;
use crate::timeline::ClipRef;
use cueframe_core::{Command, Media, Micros, Project, TrackKind};
use iced::widget::{button, column, container, image, rich_text, row, scrollable, span, text};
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
    pub end_us: Micros,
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
                Some(spoken) => Said::Timed(timed_words(&spoken)),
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
                end_us: clip.end_us(),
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
/// What the panel asks the editor to do.
#[derive(Clone, Debug)]
pub enum Action {
    /// Select a clip and seek.
    Jump(ClipRef, Micros),
    /// Pick a word: select its clip, seek to it and offer edits for its sentence and line.
    Pick(ClipRef, usize, Micros),
    /// Play a range with a second of context before it.
    Preview(Micros, Micros),
    Retake(ClipRef, usize),
    Last(usize),
    Phrase(ClipRef, usize, usize),
    Pause(String),
    ApplyPause(cueframe_core::ClipAt, usize, u32),
    Align(Uuid),
    /// Apply a shared timeline command as one undo step.
    Edit(Command),
    /// Select a scene and seek to its start.
    Scene(Uuid, Micros),
    Captions,
    Close,
}

/// The panel. `pick` is the word last clicked, if its clip still exists.
pub fn view<'a>(
    project: &Project,
    playhead: Micros,
    selected: Option<ClipRef>,
    pick: Option<(ClipRef, usize)>,
    thumbnail: impl Fn(Micros) -> Option<image::Handle>,
) -> Element<'a, Action> {
    let sections = outline(project);
    let lit = current(&sections, playhead);
    let mut body = column![].spacing(10);
    if sections.is_empty() {
        body = body.push(style::label(
            "Scenes and spoken lines appear here once the project has narration or recordings.",
        ));
    }
    for section in &sections {
        let title = section
            .scene
            .as_ref()
            .map_or("Outside scenes", |s| s.1.as_str());
        let active = section.start_us <= playhead && playhead < section.end_us;
        let picture: Element<'_, Action> = match thumbnail(section.start_us) {
            Some(handle) => image(handle)
                .width(62)
                .height(36)
                .content_fit(iced::ContentFit::Cover)
                .into(),
            None => iced::widget::Space::new().width(0).height(0).into(),
        };
        let mut part = column![
            button(
                row![
                    picture,
                    text(title.to_owned())
                        .size(13)
                        .font(style::BOLD)
                        .width(Length::Fill),
                    style::label(style::time(section.start_us)),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center)
            )
            .style(style::nav(active))
            .padding([5, 6])
            .on_press_maybe(
                section
                    .scene
                    .as_ref()
                    .map(|scene| Action::Scene(scene.0, section.start_us))
                    .or_else(|| section
                        .lines
                        .first()
                        .map(|l| Action::Jump(l.clip, section.start_us)))
            ),
        ]
        .spacing(8);
        for line in &section.lines {
            let chosen = selected == Some(line.clip);
            let picked = pick.filter(|p| p.0 == line.clip).map(|p| p.1);
            let words = said_view(line, lit, picked);
            let mut transcript = column![].spacing(4);
            if let Some(name) = &line.speaker {
                transcript = transcript.push(style::label(name.clone()));
            }
            transcript = transcript.push(words);
            part = part.push(container(transcript).padding([3, 9]).width(Length::Fill));
            if chosen {
                part = part.push(
                    container(iced::widget::Space::new())
                        .width(Length::Fill)
                        .height(1)
                        .style(|_| container::Style {
                            background: Some(style::ACCENT_DIM.into()),
                            ..Default::default()
                        }),
                );
            }
        }
        body = body.push(part);
    }
    container(
        column![
            header(),
            scrollable(body)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(4)
                        .scroller_width(4)
                        .spacing(6)
                ))
                .height(Length::Fill),
        ]
        .spacing(12),
    )
    .padding(16)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::panel)
    .into()
}

/// The panel's name and what it opens.
fn header() -> Element<'static, Action> {
    row![
        style::heading("Story"),
        iced::widget::Space::new().width(Length::Fill),
        button(text("Captions").size(12))
            .style(style::nav(false))
            .on_press(Action::Captions),
        button(text("Hide").size(12))
            .style(style::nav(false))
            .on_press(Action::Close),
    ]
    .into()
}

fn timed_words(spoken: &cueframe_core::spoken::Spoken) -> Vec<Word> {
    spoken
        .words
        .iter()
        .map(|w| Word {
            text: spoken.text[w.start..w.end].to_owned(),
            start_us: w.start_us,
            end_us: w.end_us,
        })
        .collect()
}

pub fn transcript<'a>(
    clip: ClipRef,
    spoken: &cueframe_core::spoken::Spoken,
    playhead: Micros,
    picked: Option<usize>,
) -> Element<'a, Action> {
    let words = timed_words(spoken);
    let current = words
        .iter()
        .position(|word| (word.start_us..word.end_us).contains(&playhead));
    word_links(clip, &words, current, picked)
}

fn word_links<'a>(
    clip: ClipRef,
    words: &[Word],
    current: Option<usize>,
    picked: Option<usize>,
) -> Element<'a, Action> {
    let spans = words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            let active = current == Some(index) || picked == Some(index);
            span(format!("{} ", word.text))
                .link((index, word.start_us))
                .color(if active { style::ACCENT } else { style::TEXT })
        })
        .collect::<Vec<_>>();
    rich_text(spans)
        .size(15)
        .on_link_click(move |(index, at)| Action::Pick(clip, index, at))
        .into()
}

/// A line's words as links, lit when current or picked, or its untimed text.
fn said_view<'a>(
    line: &Line,
    lit: Option<(ClipRef, usize)>,
    picked: Option<usize>,
) -> Element<'a, Action> {
    match &line.said {
        Said::Timed(words) => word_links(
            line.clip,
            words,
            lit.filter(|(clip, _)| *clip == line.clip)
                .map(|(_, index)| index),
            picked,
        ),
        Said::Untimed(said) => button(
            column![
                text(said.chars().take(400).collect::<String>()).size(13),
                style::label("Untimed"),
            ]
            .spacing(2),
        )
        .style(style::ghost)
        .on_press(Action::Jump(line.clip, line.start_us))
        .into(),
    }
}

/// Edits for the picked word's sentence and its whole line, for the inspector.
pub fn phrase_controls<'a>(
    project: &Project,
    at: ClipRef,
    first: usize,
    last: Option<usize>,
    typed: &str,
) -> Option<Element<'a, Action>> {
    use iced::widget::{slider, text_input};
    let track = project.track(at.track).ok()?;
    let clip = track.clips.iter().find(|clip| clip.id == at.clip)?;
    if track.kind != TrackKind::Narration || clip.link.is_some() {
        return None;
    }
    let spoken = project.spoken(clip)?;
    let limit = spoken.words.len().checked_sub(1)?;
    if first > limit {
        return None;
    }
    let last = last.unwrap_or(first).clamp(first, limit);
    let target = cueframe_core::ClipAt {
        track: at.track,
        clip: at.clip,
    };
    let mut controls = column![].spacing(6);
    if first < limit {
        controls = controls.push(style::label("Selection end")).push(slider(
            first as u32..=limit as u32,
            last as u32,
            |index| Action::Last(index as usize),
        ));
    }
    let selected = spoken
        .text
        .get(spoken.words.get(first)?.start..spoken.words.get(last)?.end)?;
    controls = controls.push(text(format!("“{selected}”")).size(13));
    if let Ok((start, end)) = project.phrase_range(clip, first, last) {
        controls = controls.push(
            row![
                button(text("Retake selection").size(12))
                    .style(style::primary)
                    .on_press(Action::Phrase(at, first, last)),
                button(text(style::time(end - start)).size(12))
                    .style(style::ghost)
                    .on_press(Action::Preview(start, end))
            ]
            .spacing(5),
        );
    } else {
        controls = controls.push(
            button("Estimated · Time words")
                .style(style::ghost)
                .on_press(Action::Align(clip.asset_id)),
        );
    }
    if let Ok((start, end)) = project.pause_after(target, first) {
        let original = ((end - start) / 1000) as u32;
        let value = if typed.is_empty() {
            original.to_string()
        } else {
            typed.to_owned()
        };
        let parsed = value
            .parse::<u32>()
            .ok()
            .filter(|ms| *ms <= 5000 && *ms != original);
        let apply = parsed.map(|ms| Action::ApplyPause(target, first, ms));
        controls = controls
            .push(style::label("Pause after first word · ms"))
            .push(
                row![
                    slider(0..=5000u32, parsed.unwrap_or(original).min(5000), |ms| {
                        Action::Pause(ms.to_string())
                    })
                    .step(10u32),
                    text_input("ms", &value)
                        .size(12)
                        .width(54)
                        .on_input(Action::Pause)
                        .on_submit_maybe(apply.clone()),
                    button(text("Apply").size(12))
                        .style(style::ghost)
                        .on_press_maybe(apply)
                ]
                .spacing(6)
                .align_y(iced::Center),
            );
    }
    Some(controls.into())
}

pub fn picked<'a>(project: &Project, clip: ClipRef, word: usize) -> Option<Element<'a, Action>> {
    let sections = outline(project);
    let order: Vec<&Line> = sections.iter().flat_map(|s| &s.lines).collect();
    let line = order.iter().find(|l| l.clip == clip)?;
    let Said::Timed(words) = &line.said else {
        return None;
    };
    let said = words.get(word)?.text.clone();
    Some(
        column![
            text("Words").size(14).font(style::BOLD),
            style::label(format!("“{said}” and its sentence")),
            edits(project, &order, line, word),
        ]
        .spacing(6)
        .into(),
    )
}

fn edits<'a>(project: &Project, order: &[&Line], line: &Line, word: usize) -> Element<'a, Action> {
    let small = |label: &'static str| button(text(label).size(12)).style(style::ghost);
    let mut panel = column![].spacing(6);
    let clip = project
        .track(line.clip.track)
        .ok()
        .and_then(|t| t.clips.iter().find(|c| c.id == line.clip.clip));
    if let Some(clip) = clip {
        match project.sentence_range(clip, word) {
            Ok((_, _, start, end)) => {
                if project
                    .track(line.clip.track)
                    .is_ok_and(|track| track.kind == cueframe_core::TrackKind::Narration)
                    && clip.link.is_none()
                {
                    panel = panel
                        .push(small("Retake sentence").on_press(Action::Retake(line.clip, word)));
                }
                panel = panel.push(style::label(format!(
                    "Sentence {} – {}",
                    style::time(start),
                    style::time(end)
                )));
                panel = panel.push(
                    row![
                        small("Preview").on_press(Action::Preview(start, end)),
                        small("Delete").on_press(Action::Edit(Command::RippleDelete {
                            start_us: start,
                            end_us: end,
                            tracks: None,
                        })),
                        small("Delete, keep gap").on_press(Action::Edit(Command::LiftRange {
                            start_us: start,
                            end_us: end,
                        })),
                    ]
                    .spacing(4),
                );
            }
            Err(problem) => panel = panel.push(style::label(problem.to_string())),
        }
    }
    let index = order.iter().position(|l| l.clip == line.clip);
    let mover = |to: Option<Micros>| {
        to.map(|to_us| {
            Action::Edit(Command::MoveRange {
                start_us: line.start_us,
                end_us: line.end_us,
                to_us,
            })
        })
    };
    let up = index
        .and_then(|i| i.checked_sub(1))
        .and_then(|i| order.get(i))
        .map(|l| l.start_us);
    let down = index.and_then(|i| order.get(i + 1)).map(|l| l.end_us);
    panel
        .push(
            row![
                small("Move line up").on_press_maybe(mover(up)),
                small("Move line down").on_press_maybe(mover(down)),
            ]
            .spacing(4),
        )
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::align::{Alignment, Heard, align};
    use cueframe_core::{Asset, AssetKind, Clip, Command, Speaker};

    const S: Micros = 1_000_000;

    #[test]
    #[allow(clippy::too_many_lines)]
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
        // Picking a timed word gives the inspector its sentence edits; untimed lines have none.
        assert!(picked(&project, clip, 1).is_some());
        assert!(picked(&project, clip, 9).is_none());
        assert!(
            picked(
                &project,
                ClipRef {
                    track: recording,
                    clip: Uuid::new_v4()
                },
                0
            )
            .is_none()
        );
    }
}
