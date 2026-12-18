//! Scene transitions: how one scene hands over to the next. A transition sits on a scene's
//! start and spans half its length on each side of the boundary, so nothing on the timeline
//! moves; short scenes shorten it instead.
use crate::{EditError, Micros, Project, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MIN_US: Micros = 100_000;
pub const MAX_US: Micros = 2_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The pictures blend into each other.
    Dissolve,
    /// The picture fades to black and back up.
    FadeBlack,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Dissolve, Self::FadeBlack];

    pub fn name(self) -> &'static str {
        match self {
            Self::Dissolve => "Dissolve",
            Self::FadeBlack => "Fade through black",
        }
    }
}

/// Entering a scene: a plain cut when a scene has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: Kind,
    /// Asked-for length; [`Window`] has the length that fits.
    pub duration_us: Micros,
    /// Also fade sound that ends or starts at the boundary.
    #[serde(default)]
    pub audio: bool,
}

impl Transition {
    pub(crate) fn validate(&self) -> Result<(), EditError> {
        if !(MIN_US..=MAX_US).contains(&self.duration_us) {
            return invalid("Make a transition 0.1 to 2 seconds long.");
        }
        Ok(())
    }
}

/// A transition as it plays: centred on `at_us`, `half_us` each side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Window {
    pub scene: Uuid,
    pub at_us: Micros,
    pub half_us: Micros,
    pub kind: Kind,
    pub audio: bool,
}

impl Window {
    pub fn start_us(&self) -> Micros {
        self.at_us - self.half_us
    }

    pub fn end_us(&self) -> Micros {
        self.at_us + self.half_us
    }

    pub fn contains(&self, t: Micros) -> bool {
        (self.start_us()..self.end_us()).contains(&t)
    }

    /// How much of the outgoing and incoming picture shows at `t`, in thousandths. They add
    /// up to 1000 in a dissolve; a fade shows one at a time over black.
    pub fn weights(&self, t: Micros) -> (u16, u16) {
        let span = (2 * self.half_us).max(1);
        let into = t.clamp(self.start_us(), self.end_us()) - self.start_us();
        let incoming = (into * 1000 / span) as u16;
        match self.kind {
            Kind::Dissolve => (1000 - incoming, incoming),
            Kind::FadeBlack if t < self.at_us => (
                ((self.at_us - t.max(self.start_us())) * 1000 / self.half_us.max(1)) as u16,
                0,
            ),
            Kind::FadeBlack => (
                0,
                ((t - self.at_us).min(self.half_us) * 1000 / self.half_us.max(1)) as u16,
            ),
        }
    }
}

impl Project {
    /// Every scene transition as it plays, earliest first. Each takes at most half of the
    /// scene it enters and half of what plays before it, so neighbours never overlap.
    pub fn transitions(&self) -> Vec<Window> {
        self.scenes
            .iter()
            .enumerate()
            .filter_map(|(i, scene)| {
                let transition = scene.transition?;
                let before = match i.checked_sub(1).map(|j| &self.scenes[j]) {
                    Some(previous) if previous.end_us == scene.start_us => {
                        previous.end_us - previous.start_us
                    }
                    _ => scene.start_us,
                };
                let half = (transition.duration_us / 2)
                    .min((scene.end_us - scene.start_us) / 2)
                    .min(before / 2);
                (half > 0).then_some(Window {
                    scene: scene.id,
                    at_us: scene.start_us,
                    half_us: half,
                    kind: transition.kind,
                    audio: transition.audio,
                })
            })
            .collect()
    }

    /// The transition playing at `t`, if any.
    pub fn transition_at(&self, t: Micros) -> Option<Window> {
        self.transitions().into_iter().find(|w| w.contains(t))
    }

    pub(crate) fn set_transition(
        &mut self,
        scene: Uuid,
        transition: Option<Transition>,
    ) -> Result<(), EditError> {
        if let Some(transition) = &transition {
            transition.validate()?;
        }
        let index = self
            .scenes
            .iter()
            .position(|s| s.id == scene)
            .ok_or(EditError::SceneNotFound(scene))?;
        self.scenes[index].transition = transition;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Command;

    const S: Micros = 1_000_000;

    #[test]
    fn transitions_centre_on_the_boundary_and_short_scenes_shorten_them() {
        let mut project = Project::new("Transitions");
        let mut scene = |name: &str, start, end| {
            project
                .apply(Command::AddScene {
                    name: name.into(),
                    start_us: start,
                    end_us: end,
                    id: None,
                })
                .unwrap()
                .created[0]
        };
        let (_, b, c) = (
            scene("A", 0, 4 * S),
            scene("B", 4 * S, 5 * S),
            scene("C", 5 * S, 9 * S),
        );
        let dissolve = Transition {
            kind: Kind::Dissolve,
            duration_us: 2 * S,
            audio: true,
        };
        let before = project.clone();
        for id in [b, c] {
            project
                .apply(Command::SceneTransition {
                    scene: id,
                    transition: Some(dissolve),
                })
                .unwrap();
        }
        // B is one second long, so both transitions touching it shrink to half a second each.
        let windows = project.transitions();
        assert_eq!(
            windows
                .iter()
                .map(|w| (w.at_us, w.half_us))
                .collect::<Vec<_>>(),
            vec![(4 * S, S / 2), (5 * S, S / 2)]
        );
        assert!(
            windows[0].end_us() <= windows[1].start_us(),
            "neighbours never overlap"
        );
        // Nothing moved.
        assert_eq!(project.tracks, before.tracks);
        assert_eq!(project.duration_us(), before.duration_us());

        // A dissolve hands over evenly; a fade goes through black at the boundary.
        let w = windows[0];
        assert_eq!(w.weights(w.start_us()), (1000, 0));
        assert_eq!(w.weights(w.at_us), (500, 500));
        assert_eq!(w.weights(w.end_us()), (0, 1000));
        let fade = Window {
            kind: Kind::FadeBlack,
            ..w
        };
        assert_eq!(fade.weights(w.at_us - S / 4), (500, 0));
        assert_eq!(fade.weights(w.at_us), (0, 0));
        assert_eq!(fade.weights(w.at_us + S / 4), (0, 500));
        assert_eq!(project.transition_at(4 * S + S / 4), Some(w));
        assert_eq!(project.transition_at(3 * S), None);

        let long = Transition {
            duration_us: 3 * S,
            ..dissolve
        };
        assert!(
            project
                .apply(Command::SceneTransition {
                    scene: b,
                    transition: Some(long)
                })
                .is_err()
        );
        project
            .apply(Command::SceneTransition {
                scene: b,
                transition: None,
            })
            .unwrap();
        assert_eq!(project.transitions().len(), 1);
        let reopened = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(reopened.transitions(), project.transitions());
    }
}
