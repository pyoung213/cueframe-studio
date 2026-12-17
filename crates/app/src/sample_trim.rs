use crate::{new_voice::Message, record::Recording, style};
use iced::widget::canvas::{self, Event, Frame, Geometry};
use iced::{Point, Rectangle, Renderer, Size, Theme, mouse};
use rodio::Source;
use std::{ops::Range, sync::Arc};

pub struct Trim {
    source: Arc<Recording>,
    peaks: Vec<f32>,
    pub range: Range<usize>,
    pub problem: Option<String>,
    pub playback: Option<rodio::MixerDeviceSink>,
}

#[derive(Debug, Clone, Copy)]
pub enum Edge {
    Start,
    End,
}

impl Trim {
    pub fn new(source: Arc<Recording>) -> Self {
        let range = 0..source.samples.len();
        let peaks = source
            .samples
            .chunks(range.len().div_ceil(1400).max(1))
            .map(|chunk| {
                chunk
                    .iter()
                    .fold(0.0_f32, |peak, value| peak.max(value.abs()))
            })
            .collect();
        let problem = source.problem();
        Self {
            source,
            peaks,
            range,
            problem,
            playback: None,
        }
    }

    pub fn seconds(&self, frame: usize) -> f64 {
        frame as f64 / f64::from(self.source.rate)
    }

    pub fn selected(&self) -> Recording {
        self.source.selected(self.range.clone())
    }

    pub fn change(&mut self, edit: Option<(Edge, usize)>) {
        self.playback = None;
        let length = self.source.samples.len();
        match edit {
            None => self.range = 0..length,
            Some((Edge::Start, frame)) => self.range.start = frame.min(self.range.end - 1),
            Some((Edge::End, frame)) => self.range.end = frame.clamp(self.range.start + 1, length),
        }
        self.problem = self.source.range_problem(self.range.clone());
    }

    pub fn toggle_loop(&mut self) -> Result<(), String> {
        if self.playback.take().is_some() {
            return Ok(());
        }
        let mut sink =
            rodio::DeviceSinkBuilder::open_default_sink().map_err(|error| error.to_string())?;
        sink.log_on_drop(false);
        let take = self.selected();
        let audio = rodio::buffer::SamplesBuffer::new(
            std::num::NonZeroU16::MIN,
            take.rate.try_into().map_err(|_| "Invalid sample rate")?,
            take.samples,
        );
        sink.mixer().add(audio.repeat_infinite());
        self.playback = Some(sink);
        Ok(())
    }
}

impl canvas::Program<Message> for &Trim {
    type State = Option<Edge>;

    fn update(
        &self,
        drag: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let frame_at = |x: f32| {
            ((x / bounds.width).clamp(0.0, 1.0) * self.source.samples.len() as f32).round() as usize
        };
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let frame = frame_at(cursor.position_in(bounds)?.x);
                *drag = Some(
                    if frame.abs_diff(self.range.start) <= frame.abs_diff(self.range.end) {
                        Edge::Start
                    } else {
                        Edge::End
                    },
                );
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => Some(
                canvas::Action::publish(Message::Trim(Some((
                    (*drag)?,
                    frame_at(position.x - bounds.x),
                ))))
                .and_capture(),
            ),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                drag.take()?;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &Self::State,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let scale = bounds.width / self.source.samples.len() as f32;
        let start = self.range.start as f32 * scale;
        let end = self.range.end as f32 * scale;
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), style::BACKGROUND);
        frame.fill_rectangle(
            Point::new(start, 0.0),
            Size::new(end - start, bounds.height),
            style::ACCENT_DIM,
        );
        let width = bounds.width / self.peaks.len() as f32;
        for (index, peak) in self.peaks.iter().enumerate() {
            let x = index as f32 * width;
            let height = (peak.min(1.0) * bounds.height * 0.9).max(1.0);
            let color = if (start..end).contains(&x) {
                style::ACCENT
            } else {
                style::MUTED
            };
            frame.fill_rectangle(
                Point::new(x, (bounds.height - height) / 2.0),
                Size::new(width.max(1.0), height),
                color,
            );
        }
        for x in [start, end] {
            let x = (x - 2.0).clamp(0.0, (bounds.width - 4.0).max(0.0));
            frame.fill_rectangle(
                Point::new(x, 0.0),
                Size::new(4.0, bounds.height),
                style::ACCENT,
            );
            frame.fill_rectangle(
                Point::new(x - 2.0, bounds.height / 2.0 - 10.0),
                Size::new(8.0, 20.0),
                style::TEXT,
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_frames_are_validated_and_written() {
        let mut samples = vec![0.0; 32_000];
        samples[5000..10000].fill(0.25);
        samples[9999] = -0.5;
        samples[10000] = 1.0;
        let original = Arc::new(Recording {
            samples,
            rate: 1000,
        });
        let mut trim = Trim::new(original.clone());
        assert!(trim.problem.is_some());
        trim.change(Some((Edge::End, 5000)));
        assert!(trim.problem.as_deref().unwrap().contains("silence"));
        trim.change(Some((Edge::End, 10001)));
        trim.change(Some((Edge::Start, 5000)));
        assert!(trim.problem.as_deref().unwrap().contains("clips"));
        trim.change(Some((Edge::End, 10000)));
        assert_eq!(trim.problem, None);
        let path = std::env::temp_dir().join(format!("trim-{}.wav", uuid::Uuid::new_v4()));
        trim.selected().write_wav(&path).unwrap();
        let decoded = crate::media::voice_sample(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(decoded.rate, original.rate);
        assert_eq!(decoded.samples.len(), 5000);
        for (actual, expected) in decoded.samples.iter().zip(&original.samples[5000..10000]) {
            assert!((actual - expected).abs() < 0.0001);
        }
        trim.change(None);
        assert_eq!(trim.range, 0..32000);
        assert!(trim.problem.is_some());
    }
}
