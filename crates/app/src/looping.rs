//! Playing the same stretch again and again: the marked range, or one clip. It only changes what
//! is heard in the editor; exports never read it.

use crate::Studio;
use cueframe_core::Micros;
use uuid::Uuid;

/// The shortest stretch worth repeating.
const SHORTEST: Micros = 100_000;

/// What repeats. A clip keeps repeating when something else is selected, and the stretch follows
/// the clip or the marks as they are edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    Marks,
    Clip(Uuid),
}

impl Studio {
    fn stretch(&self, what: Loop) -> Option<(Micros, Micros)> {
        let project = self.shown();
        let (start, end) = match what {
            Loop::Marks => self.marked_range()?,
            Loop::Clip(id) => {
                let mut clips = project.tracks.iter().flat_map(|track| &track.clips);
                let clip = clips.find(|clip| clip.id == id)?;
                (clip.start_us, clip.end_us())
            }
        };
        let end = end.min(project.duration_us());
        (end >= start + SHORTEST).then_some((start, end))
    }

    /// The stretch that repeats now.
    pub(super) fn loop_range(&self) -> Option<(Micros, Micros)> {
        self.stretch(self.looping?)
    }

    /// The stretch playback should repeat. A preview of one line or change plays once.
    pub(super) fn playing_loop(&self) -> Option<(Micros, Micros)> {
        let once = self.preview_until.is_some() || self.bank.playing.is_some();
        self.loop_range().filter(|_| !once)
    }

    pub(super) fn toggle_loop(&mut self) {
        if self.looping.take().is_some() {
            return;
        }
        let clip = self.selected.map(|at| Loop::Clip(at.clip));
        self.looping = [Some(Loop::Marks), clip]
            .into_iter()
            .flatten()
            .find(|what| self.stretch(*what).is_some());
        if self.looping.is_none() {
            self.notice = Some(
                "Nothing to loop. Select a clip, or mark a stretch of at least 0.1 s with I and O."
                    .into(),
            );
        }
    }

    /// After any change: prefers marks once there are some, turns the loop off when what it
    /// repeated is gone, and has playback pick up the new stretch.
    pub(super) fn follow_loop(&mut self) {
        if let Some(what) = self.looping {
            if self.stretch(Loop::Marks).is_some() {
                self.looping = Some(Loop::Marks);
            } else if self.stretch(what).is_none() {
                self.looping = None;
                self.notice = Some("Loop turned off: what it repeated is gone.".into());
            }
        }
        let wanted = self.playing_loop();
        if self
            .playing
            .as_ref()
            .is_some_and(|playing| playing.looped != wanted)
        {
            self.restart();
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::desk::{Desk, S, finished_cut};
    use crate::{Message, palette::Act};
    use iced::Size;

    #[test]
    fn the_loop_follows_its_stretch_and_says_when_it_cannot() {
        let mut desk = Desk::new(finished_cut(), Size::new(1280.0, 800.0));
        desk.typed("l");
        assert!(desk.studio.loop_range().is_none());
        assert!(desk.studio.notice.take().is_some(), "nothing to repeat");

        // A clip keeps repeating while another is worked on, and follows its own edits.
        let line = desk.lane_point(1, 8 * S, 45.0);
        desk.click_at(line);
        desk.click("Loop · L");
        assert_eq!(desk.studio.loop_range(), Some((7 * S, 11 * S)));
        let music = desk.lane_point(2, 2 * S, 45.0);
        desk.click_at(music);
        let edge = desk.lane_point(1, 11 * S, 20.0) - iced::Vector::new(2.0, 0.0);
        desk.drag(edge, &[edge - iced::Vector::new(42.0, 0.0)]);
        let (start, end) = desk.studio.loop_range().unwrap();
        assert!(start == 7 * S && end < 10 * S + S / 10, "{end}");

        // Marks win once there are two, and a line played once is not repeated.
        for (at, act) in [(2 * S, Act::MarkIn), (3 * S, Act::MarkOut)] {
            desk.studio.seek(at);
            desk.apply(vec![Message::Act(act)]);
        }
        assert_eq!(desk.studio.loop_range(), Some((2 * S, 3 * S)));
        assert_eq!(desk.studio.playing_loop(), Some((2 * S, 3 * S)));
        desk.studio.preview_until = Some(5 * S);
        assert_eq!(desk.studio.playing_loop(), None);
        desk.studio.preview_until = None;

        // Losing the stretch turns the loop off and says so.
        desk.typed("x");
        assert!(desk.studio.looping.is_none());
        assert!(desk.studio.notice.take().is_some());
        desk.click_at(line);
        desk.typed("l");
        desk.key(iced::keyboard::key::Named::Backspace);
        assert!(desk.studio.looping.is_none() && desk.studio.notice.is_some());

        // Too short to be anything but a buzz.
        desk.studio.marks = (Some(S), Some(S + 20_000));
        desk.studio.notice = None;
        desk.typed("l");
        assert!(desk.studio.looping.is_none() && desk.studio.notice.is_some());
    }
}
