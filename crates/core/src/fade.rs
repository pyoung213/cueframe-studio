//! A clip's fades, read from and written to its volume curve. Only the chosen edge changes: the
//! rest of the curve keeps every point and shape.

use crate::{Clip, EditError, GainPoint, Micros, Parameter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub length_us: Micros,
    /// The stored bend of the curve's segment: zero is straight.
    pub bend: f32,
}

/// The curve seen from its other end. Reading a bent segment backwards flips its bend.
fn mirrored(points: &[GainPoint]) -> Vec<GainPoint> {
    let (first, last) = (points[0].source_us, points[points.len() - 1].source_us);
    (0..points.len())
        .rev()
        .map(|index| GainPoint {
            source_us: first + last - points[index].source_us,
            level: points[index].level,
            bend: if index == 0 {
                0.0
            } else {
                -points[index - 1].bend
            },
        })
        .collect()
}

/// Whether a curve seen from an edge starts with a fade.
fn fades(points: &[GainPoint]) -> bool {
    points[0].level <= 0.0 && points[1].level > 0.0
}

/// How far from the edge a fade may reach, in source time: just before the next point that is
/// not the fade's own.
fn reach(points: &[GainPoint]) -> Micros {
    let next = if fades(points) && points.len() > 2 {
        2
    } else {
        1
    };
    (points[next].source_us - points[0].source_us).saturating_sub(1)
}

impl Edge {
    fn bend(self, bend: f32) -> f32 {
        match self {
            Self::In => bend,
            Self::Out => -bend,
        }
    }
}

impl Clip {
    fn volume_from(&self, edge: Edge) -> Vec<GainPoint> {
        let points = self.visible_curve(Parameter::Volume, 1.0);
        match edge {
            Edge::In => points,
            Edge::Out => mirrored(&points),
        }
    }

    /// Whether the volume changes over the clip: a fade, or anything drawn.
    pub fn has_volume_shape(&self) -> bool {
        !self.automation.is_empty() || self.fade_in_us + self.fade_out_us > 0
    }

    pub fn fade(&self, edge: Edge) -> Option<Fade> {
        let points = self.volume_from(edge);
        fades(&points).then(|| Fade {
            length_us: self.unscaled(points[1].source_us - points[0].source_us),
            bend: edge.bend(points[0].bend),
        })
    }

    /// The longest fade this edge has room for before the next automation point.
    pub fn longest_fade(&self, edge: Edge) -> Micros {
        self.unscaled(reach(&self.volume_from(edge)))
    }

    /// The volume curve with this edge's fade set, or removed with a length of zero.
    pub fn with_fade(&self, edge: Edge, fade: Fade) -> Result<Vec<GainPoint>, EditError> {
        let longest = self.longest_fade(edge);
        if fade.length_us > longest {
            return Err(EditError::Invalid(format!(
                "This fade can be at most {:.2} s, up to the next volume point.",
                longest as f64 / 1e6
            )));
        }
        let mut points = self.volume_from(edge);
        let start = points[0].source_us;
        let room = reach(&points);
        // The fade's own inner point; a fade across the whole clip ends on the clip's edge.
        let own = fades(&points);
        let knee = if own && points.len() > 2 {
            points.remove(1)
        } else {
            GainPoint {
                level: if own {
                    points[1].level
                } else {
                    points[0].level
                },
                ..points[0]
            }
        };
        if fade.length_us == 0 {
            points[0].level = knee.level;
            points[0].bend = if own { knee.bend } else { points[0].bend };
        } else {
            let at = start + self.scaled(fade.length_us).clamp(1, room.max(1));
            let mut inner = GainPoint {
                source_us: at,
                ..knee
            };
            if !own {
                // Keep hearing what was there past the fade, even part way along a slope.
                inner.level = crate::gain_at(&points, at);
                inner.bend = points[0].restricted_bend(points[1], at, points[1].source_us);
            }
            if inner.level <= 0.0 {
                return crate::invalid("The clip is already silent here, so there is no fade.");
            }
            points[0].level = 0.0;
            points[0].bend = edge
                .bend(fade.bend)
                .clamp(-GainPoint::MAX_BEND, GainPoint::MAX_BEND);
            points.insert(1, inner);
        }
        if points.iter().all(|point| point.level >= 1.0) {
            return Ok(Vec::new());
        }
        Ok(match edge {
            Edge::In => points,
            Edge::Out => {
                // Mirroring keeps the clip's own source times: the ends swap places.
                mirrored(&points)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Media, Project, TrackKind, gain_at};
    use uuid::Uuid;

    const S: Micros = 1_000_000;

    fn clip() -> Clip {
        Clip::new(Uuid::new_v4(), 3 * S, 2 * S, 18 * S)
    }

    fn straight(length_us: Micros) -> Fade {
        Fade {
            length_us,
            bend: 0.0,
        }
    }

    #[test]
    fn each_edge_fades_alone_and_removing_it_restores_the_curve() {
        let mut clip = clip();
        assert_eq!(clip.fade(Edge::Out), None);
        let bent = Fade {
            length_us: 1_800_000,
            bend: 0.5,
        };
        clip.automation = clip.with_fade(Edge::Out, bent).unwrap();
        assert_eq!(clip.fade(Edge::Out), Some(bent));
        assert_eq!(clip.fade(Edge::In), None);
        let heard = |clip: &Clip, at| gain_at(&clip.automation, at);
        assert!(heard(&clip, 18 * S) > 0.999, "before it");
        assert_eq!(heard(&clip, 20 * S), 0.0);
        let middle = heard(&clip, 19_100_000);
        assert!((middle - 0.25).abs() < 1e-3, "bent to fall sooner");

        clip.automation = clip.with_fade(Edge::In, straight(S)).unwrap();
        assert_eq!(clip.fade(Edge::Out), Some(bent), "the other edge is kept");
        clip.automation = clip.with_fade(Edge::Out, straight(0)).unwrap();
        clip.automation = clip.with_fade(Edge::In, straight(0)).unwrap();
        assert_eq!(clip.automation, []);
    }

    #[test]
    fn fades_stop_at_the_next_point_and_keep_interior_shapes() {
        let mut clip = clip();
        let point = |at: Micros, level, bend| GainPoint {
            source_us: at,
            level,
            bend,
        };
        // A dip drawn in the middle, reached along a bent slope.
        clip.automation = vec![
            point(2 * S, 1.0, 0.4),
            point(8 * S, 0.4, 0.0),
            point(20 * S, 0.9, 0.0),
        ];
        let before = clip.automation.clone();
        let faded = clip.with_fade(Edge::In, straight(2 * S)).unwrap();
        for at in [4 * S, 5 * S, 7 * S, 8 * S, 12 * S] {
            assert!(
                (gain_at(&faded, at) - gain_at(&before, at)).abs() < 1e-4,
                "{at}"
            );
        }
        assert!(faded.contains(&before[1]));
        assert!(clip.longest_fade(Edge::In) < 6 * S);
        let refused = clip.with_fade(Edge::In, straight(7 * S)).unwrap_err();
        assert!(refused.to_string().contains("at most 6.00 s"), "{refused}");
        // Nothing to fade where the curve is already silent.
        clip.automation = vec![point(2 * S, 0.0, 0.0), point(20 * S, 0.0, 0.0)];
        assert!(clip.with_fade(Edge::In, straight(S)).is_err());
    }

    #[test]
    fn older_fades_whole_clip_fades_and_speed_are_understood() {
        let mut clip = clip();
        clip.fade_in_us = 2 * S;
        clip.fade_out_us = 3 * S;
        assert_eq!(clip.fade(Edge::In), Some(straight(2 * S)));
        assert_eq!(clip.fade(Edge::Out), Some(straight(3 * S)));
        assert!(clip.longest_fade(Edge::Out) < 16 * S, "stops at the other");

        let mut whole = super::tests::clip();
        whole.fade_in_us = whole.duration_us;
        assert_eq!(whole.fade(Edge::In), Some(straight(18 * S)));
        whole.automation = whole.with_fade(Edge::In, straight(4 * S)).unwrap();
        whole.fade_in_us = 0;
        assert_eq!(whole.fade(Edge::In), Some(straight(4 * S)));
        assert!((gain_at(&whole.automation, 10 * S) - 1.0).abs() < 1e-6);

        let mut fast = super::tests::clip();
        fast.speed = 2.0;
        fast.automation = fast.with_fade(Edge::Out, straight(S)).unwrap();
        assert_eq!(fast.automation[1].source_us, 36 * S, "2 s of source");
        assert_eq!(fast.fade(Edge::Out), Some(straight(S)));
    }

    #[test]
    fn a_split_and_a_saved_project_keep_the_faded_edge() {
        let mut project = Project::new("Fades");
        let asset = crate::Asset {
            id: Uuid::new_v4(),
            name: "Embers".into(),
            kind: crate::AssetKind::Audio,
            file: "embers.wav".into(),
            duration_us: Some(40 * S),
            sound: None,
        };
        let mut clip = clip();
        clip.asset_id = asset.id;
        project.add_asset(asset).unwrap();
        let track = project
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Music)
            .unwrap()
            .id;
        let bent = Fade {
            length_us: 2 * S,
            bend: -0.3,
        };
        let points = clip.with_fade(Edge::Out, bent).unwrap();
        let id = project.insert_clip(track, Media::Audio, clip).unwrap();
        project
            .apply(Command::Automation {
                parameter: Parameter::Volume,
                track,
                clip: id,
                points,
            })
            .unwrap();
        project
            .apply(Command::Split {
                track,
                clip: id,
                at_us: 10 * S,
                right: None,
            })
            .unwrap();
        let project = Project::from_json(&project.to_json().unwrap()).unwrap();
        let clips = &project.track(track).unwrap().clips;
        assert_eq!(clips[0].fade(Edge::Out), None);
        let kept = clips[1].fade(Edge::Out).unwrap();
        assert_eq!(kept.length_us, 2 * S);
        assert!((kept.bend + 0.3).abs() < 1e-5);
    }
}
