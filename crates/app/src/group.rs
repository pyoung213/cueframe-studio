//! Several clips chosen at once. `selected` is the one clip whose details and controls show; with
//! two or more chosen it is empty, so nothing that edits a single clip is offered.

use crate::timeline::ClipRef;
use crate::{Message, Studio, style};
use cueframe_core::{ClipAt, Command};
use iced::widget::{Space, button, container, row, text};
use iced::{Alignment, Element, Length};

impl Studio {
    /// Every chosen clip, however many.
    pub(super) fn chosen(&self) -> Vec<ClipRef> {
        match self.selected {
            Some(at) => vec![at],
            None => self.group.clone(),
        }
    }

    pub(super) fn choose(&mut self, mut clips: Vec<ClipRef>) {
        self.drawing = None;
        self.scene = None;
        self.story_pick = None;
        self.selected = None;
        self.group.clear();
        if clips.len() == 1 {
            self.selected = clips.pop();
        } else {
            self.group = clips;
        }
    }

    pub(super) fn toggle_clip(&mut self, at: ClipRef) {
        let mut clips = self.chosen();
        if let Some(index) = clips.iter().position(|seen| seen.clip == at.clip) {
            clips.remove(index);
        } else {
            clips.push(at);
        }
        self.choose(clips);
    }

    pub(super) fn add_clips(&mut self, more: Vec<ClipRef>) {
        let mut clips = self.chosen();
        clips.extend(more.into_iter().filter(|at| !self.chosen().contains(at)));
        self.choose(clips);
    }

    /// Moves or copies clips as one edit. A refusal leaves the selection as it was.
    pub(super) fn shift_clips(
        &mut self,
        clips: Vec<cueframe_core::ClipMove>,
        by_us: i64,
        copy: bool,
    ) {
        let mut landed: Vec<ClipRef> = clips
            .iter()
            .map(|item| ClipRef {
                track: item.to,
                clip: item.clip,
            })
            .collect();
        let command = if copy {
            let ids = Vec::new();
            Command::DuplicateClips { clips, by_us, ids }
        } else {
            Command::MoveClips { clips, by_us }
        };
        if let Some(result) = self.command(command) {
            // Copies come back in the order they were named.
            for (at, made) in landed.iter_mut().zip(result.created) {
                at.clip = made;
            }
            self.choose(landed);
        }
    }

    pub(super) fn delete_chosen(&mut self) {
        let clips: Vec<ClipAt> = self
            .chosen()
            .into_iter()
            .map(|at| ClipAt {
                track: at.track,
                clip: at.clip,
            })
            .collect();
        if !clips.is_empty() && self.command(Command::DeleteClips { clips }).is_some() {
            self.choose(Vec::new());
        }
    }

    /// Drops the group when one clip, a scene or a track is chosen instead, and forgets clips
    /// that are gone.
    pub(super) fn tidy_group(&mut self) {
        if self.group.is_empty() {
            return;
        }
        if self.selected.is_some() || self.scene.is_some() || self.track_editor.is_some() {
            self.group.clear();
            return;
        }
        if self.group.iter().any(|at| self.clip(*at).is_none()) {
            let mut group = self.group.clone();
            group.retain(|at| self.clip(*at).is_some());
            self.choose(group);
        }
    }

    /// What can be done with the chosen clips, in place of one clip's controls.
    pub(super) fn group_strip(&self) -> Option<Element<'_, Message>> {
        if self.group.is_empty() || self.review.is_some() {
            return None;
        }
        let copy = if cfg!(target_os = "macos") {
            "Option"
        } else {
            "Alt"
        };
        let tools = row![
            text(format!("{} clips selected", self.group.len())).size(style::SMALL),
            style::label(format!(
                "Drag to move them together, or hold {copy} to copy"
            )),
            Space::new().width(Length::Fill),
            button(text("Delete clips").size(style::SMALL))
                .padding([6, 10])
                .style(style::ghost)
                .on_press(Message::Delete),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        Some(container(tools).padding([6, 12]).width(Length::Fill).into())
    }
}

#[cfg(test)]
mod tests {
    use crate::desk::{Desk, S, finished_cut};
    use crate::{Message, Studio};
    use cueframe_core::{Command, Project};
    use iced::keyboard::{Modifiers, key::Named};
    use iced::{Size, Vector};

    fn starts(studio: &Studio, track: usize) -> Vec<u64> {
        let clips = &studio.session.project().tracks[track].clips;
        clips.iter().map(|clip| clip.start_us / 10_000).collect()
    }

    fn desk() -> Desk {
        let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
        desk.click("Snapping · N");
        desk
    }

    #[test]
    fn clips_on_two_tracks_move_together_and_undo_once() {
        let mut desk = desk();
        // The closing picture is linked to the music under it; only the picture is chosen.
        let project = desk.studio.session.project();
        let at = |track: usize, clip: usize| cueframe_core::ClipAt {
            track: project.tracks[track].id,
            clip: project.tracks[track].clips[clip].id,
        };
        let clips = vec![at(0, 1), at(2, 0)];
        desk.studio.command(Command::Link { clips }).unwrap();
        let before = desk.studio.session.project().clone();

        let line = desk.lane_point(1, 14 * S, 45.0);
        desk.click_at(line);
        assert!(desk.studio.selected.is_some());
        desk.hold(Modifiers::SHIFT);
        let picture = desk.lane_point(0, 12 * S, 45.0);
        desk.click_at(picture);
        desk.hold(Modifiers::empty());
        assert_eq!(desk.studio.group.len(), 2);
        assert!(desk.studio.selected.is_none());
        // Nothing that edits one clip is offered.
        for act in [
            crate::palette::Act::Split,
            crate::palette::Act::TrimStart,
            crate::palette::Act::Automation,
            crate::palette::Act::RenameClip,
        ] {
            assert!(!desk.studio.applies(act), "{act:?}");
        }
        desk.at("Delete clips");

        desk.drag(line, &[line + Vector::new(80.0, 0.0)]);
        assert_eq!(starts(&desk.studio, 1), [100, 700, 1500]);
        assert_eq!(starts(&desk.studio, 0), [0, 900]);
        assert_eq!(starts(&desk.studio, 2), [200], "linked sound moves once");
        assert_eq!(desk.studio.group.len(), 2);
        desk.apply(vec![Message::Undo]);
        assert_eq!(desk.studio.session.project().tracks, before.tracks);

        // A drop on another clip is refused whole, and the same clips stay chosen.
        let chosen = desk.studio.group.clone();
        desk.drag(line, &[line - Vector::new(200.0, 0.0)]);
        assert_eq!(desk.studio.session.project().tracks, before.tracks);
        assert!(desk.studio.notice.take().is_some());
        assert_eq!(desk.studio.group, chosen);
        desk.key(Named::Backspace);
        assert_eq!(starts(&desk.studio, 1), [100, 700]);
        assert!(starts(&desk.studio, 2).is_empty() && desk.studio.group.is_empty());
    }

    #[test]
    fn a_rectangle_chooses_while_scrolled_and_an_alt_drag_copies() {
        let mut desk = desk();
        desk.studio.scale.scroll = 200.0;
        // From the gap before the second line, down and across to the third.
        let gap = desk.lane_point(1, 6 * S, 30.0);
        let end = desk.lane_point(1, 13 * S + S / 2, 50.0);
        desk.drag(gap, &[gap + Vector::new(30.0, 4.0), end]);
        assert_eq!(desk.studio.group.len(), 2);
        assert_eq!(desk.studio.playhead, 0, "drawing one never seeks");
        desk.click_at(gap);
        assert!(desk.studio.group.is_empty() && desk.studio.playhead == 6 * S);

        desk.drag(gap, &[gap + Vector::new(30.0, 4.0), end]);
        let line = desk.lane_point(1, 14 * S, 45.0);
        desk.hold(Modifiers::ALT);
        // Both lines again, 12 s later.
        let far = desk.studio.scale.span(12 * S);
        desk.drag(line, &[line + Vector::new(far, 0.0)]);
        desk.hold(Modifiers::empty());
        assert_eq!(starts(&desk.studio, 1), [100, 700, 1300, 1900, 2500]);
        let clips = &desk.studio.session.project().tracks[1].clips;
        assert_eq!(clips[1].performance, clips[3].performance);
        assert_ne!(clips[1].id, clips[3].id);
        let copies: Vec<_> = desk.studio.group.iter().map(|at| at.clip).collect();
        assert_eq!(copies, [clips[3].id, clips[4].id], "the copies are chosen");
        desk.apply(vec![Message::Undo]);
        assert_eq!(starts(&desk.studio, 1).len(), 3);
        assert!(desk.studio.group.is_empty(), "copies that are gone");

        desk.drag(gap, &[gap + Vector::new(30.0, 4.0), end]);
        desk.key(Named::Escape);
        assert_eq!(desk.studio.group, []);
        let mut empty = Desk::new(Project::new("Empty"), Size::new(900.0, 650.0));
        let place = empty.lane_point(1, S, 30.0);
        empty.drag(place, &[place + Vector::new(90.0, 30.0)]);
        assert!(empty.studio.group.is_empty() && empty.studio.selected.is_none());
    }
}
