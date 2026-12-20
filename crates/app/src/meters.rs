use crate::{Message, Studio, style};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element};
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Default)]
pub struct Peak([AtomicU32; 2]);
impl Peak {
    pub fn post(&self, frame: [f32; 2]) {
        for (slot, level) in self.0.iter().zip(frame) {
            if level.is_finite() {
                slot.fetch_max(level.abs().to_bits(), Ordering::Relaxed);
            }
        }
    }
    fn read(&self) -> [f32; 2] {
        self.0
            .each_ref()
            .map(|slot| f32::from_bits(slot.swap(0, Ordering::Relaxed)))
    }
}

#[derive(Default)]
pub struct Meter {
    pub peak: Arc<Peak>,
    pub current: [f32; 2],
    /// How far the rack's compressor and limiter turn the sound down, in dB.
    pub reduced: Arc<Peak>,
    pub reduction: [f32; 2],
    held: f32,
}
impl Meter {
    fn refresh(&mut self) {
        self.reduction = self.reduced.read();
        self.current = self.peak.read();
        self.held = self.held.max(self.current[0]).max(self.current[1]);
    }
}

#[derive(Default)]
pub struct Levels {
    pub master: Meter,
    pub tracks: Vec<(Uuid, Meter)>,
    refreshed: Option<Instant>,
}
impl Levels {
    pub fn track(&self, id: Uuid) -> Option<&Meter> {
        let (_, meter) = self.tracks.iter().find(|(track, _)| *track == id)?;
        Some(meter)
    }

    pub fn refresh(&mut self) {
        if self
            .refreshed
            .is_some_and(|time| time.elapsed() < Duration::from_millis(50))
        {
            return;
        }
        self.refreshed = Some(Instant::now());
        self.master.refresh();
        for (_, meter) in &mut self.tracks {
            meter.refresh();
        }
    }

    pub fn reset(&mut self) {
        self.master.held = 0.;
        for (_, meter) in &mut self.tracks {
            meter.held = 0.;
        }
    }
}

fn db(value: f32) -> String {
    if value > 0. {
        format!("{:.1}", 20. * value.log10())
    } else {
        "−∞".into()
    }
}

impl Studio {
    pub fn meter(&self, id: Option<Uuid>) -> Element<'_, Message> {
        let meter = self.playing.as_ref().and_then(|playing| match id {
            Some(id) => playing.levels.track(id),
            None => Some(&playing.levels.master),
        });
        let [left, right] = meter.map_or([0., 0.], |meter| meter.current);
        let held = meter.map_or(0., |meter| meter.held);
        let width = if id.is_some() { 55. } else { 60. };
        let bar = |value: f32| {
            let fraction = ((20. * value.log10() + 60.) / 60.).clamp(0., 1.);
            let color = if value >= 1. {
                style::DANGER
            } else if value > 0.8 {
                style::WARNING
            } else {
                style::ACCENT
            };
            container(
                container(Space::new())
                    .height(4)
                    .width(width * fraction)
                    .style(move |_| iced::widget::container::Style {
                        background: Some(color.into()),
                        ..iced::widget::container::Style::default()
                    }),
            )
            .width(width)
            .height(4)
            .style(|_| iced::widget::container::Style {
                background: Some(style::LINE.into()),
                ..iced::widget::container::Style::default()
            })
        };
        let bars = column![bar(left), bar(right)].spacing(2);
        let monitor = self
            .solo
            .and_then(|id| self.shown().track(id).ok())
            .map_or("Full mix", |track| &track.name);
        let info = format!(
            "{monitor} · L {} / R {} dBFS · held {} dBFS · click to reset",
            db(left),
            db(right),
            db(held)
        );
        let reset = button(bars)
            .padding(3)
            .style(style::nav(false))
            .on_press(Message::ResetPeaks);
        let reset = iced::widget::tooltip(
            reset,
            text(info).size(12),
            iced::widget::tooltip::Position::Top,
        )
        .style(style::card);
        let mut controls = row![reset].align_y(Alignment::Center).spacing(3);
        if id.is_none() {
            controls = controls.push(
                button(text(format!("{} dBFS", db(left.max(right)))).size(11))
                    .width(79)
                    .style(style::ghost)
                    .on_press(Message::ShowAnalysis),
            );
        }
        controls
            .push(
                text(if held >= 1. { "!" } else { " " })
                    .size(12)
                    .color(style::DANGER)
                    .width(6),
            )
            .into()
    }

    pub fn seek_finding(&mut self, time: u64) {
        let scope = self.delivery_request().scope.track();
        self.seek(time);
        self.page = crate::Page::Editor;
        self.selected = self
            .session
            .project()
            .tracks
            .iter()
            .filter(|track| {
                !track.muted
                    && track.kind.media() == crate::Media::Audio
                    && scope.is_none_or(|id| id == track.id)
            })
            .flat_map(|track| track.clips.iter().map(move |clip| (track, clip)))
            .filter(|(_, clip)| clip.start_us <= time && time < clip.end_us())
            .max_by(|(a, x), (b, y)| {
                let level = |track: &cueframe_core::Track, clip: &cueframe_core::Clip| {
                    let peak = self
                        .audio
                        .get(&clip.asset_id)
                        .and_then(|pcm| pcm.peaks.get((clip.source_at(time) / 10_000) as usize))
                        .copied()
                        .unwrap_or_default();
                    peak * 10_f32.powf((track.gain_db + clip.gain_db) / 20.)
                };
                level(a, x).total_cmp(&level(b, y))
            })
            .map(|(track, clip)| crate::ClipRef {
                track: track.id,
                clip: clip.id,
            });
        self.track_editor = None;
    }
}

#[cfg(test)]
mod tests {
    #[global_allocator]
    static ALLOCATOR: nice_assert_no_alloc::AllocDisabler = nice_assert_no_alloc::AllocDisabler;
    use super::*;
    #[test]
    fn invalid_samples_do_not_stick_and_overload_is_latched() {
        let mut meter = Meter::default();
        meter.peak.post([f32::NAN, f32::INFINITY]);
        meter.refresh();
        assert_eq!(meter.current, [0., 0.]);
        meter.peak.post([-0.5, 1.25]);
        meter.refresh();
        assert_eq!(db(meter.current[0]), "-6.0");
        meter.refresh();
        assert_eq!(meter.current, [0., 0.]);
        assert_eq!(meter.held, 1.25);
    }
}
