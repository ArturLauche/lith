//! The recorder's light, and the thin line that shows how much of a replay is ready.

use super::motion::{Glide, SMOOTH, mix};
use super::{Message, style};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Event, Frame, Geometry, Path};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, window};
use std::time::{Duration, Instant};

/// Saving waits up to five seconds for footage that is still being written, so the line may be
/// this far ahead of what is confirmed, and then waits too.
const AHEAD: f32 = 5.0;
const THICK: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fill {
    /// Nothing is recorded and nothing is kept.
    Empty,
    /// Footage confirmed at a moment, still growing.
    Growing { seconds: f32, at: Instant },
    /// Footage that no longer grows.
    Still { seconds: f32 },
    /// Footage of a replay that was turned off: the line runs out with the time left to save it.
    Leaving { until: Instant, total: f32 },
}

pub struct Meter {
    pub fill: Fill,
    /// Seconds that a full line stands for.
    pub capacity: f32,
    /// Behind another window the line moves less often.
    pub focused: bool,
}

impl Meter {
    pub fn view<'a>(self) -> Element<'a, Message> {
        Canvas::new(self).width(Length::Fill).height(THICK).into()
    }

    /// The filled part at a moment, and how fast it changes per second.
    fn part(&self, now: Instant) -> (f32, f32) {
        let capacity = self.capacity.max(1.0);
        match self.fill {
            Fill::Empty => (0.0, 0.0),
            Fill::Still { seconds } => ((seconds / capacity).min(1.0), 0.0),
            Fill::Growing { seconds, at } => {
                let ahead = now.saturating_duration_since(at).as_secs_f32();
                let part = (seconds + ahead.min(AHEAD)) / capacity;
                if part >= 1.0 || ahead >= AHEAD {
                    (part.min(1.0), 0.0)
                } else {
                    (part, 1.0 / capacity)
                }
            }
            Fill::Leaving { until, total } => {
                let left = until.saturating_duration_since(now).as_secs_f32();
                let part = (left / total.max(1.0)).min(1.0);
                (
                    part,
                    if left > 0.0 {
                        1.0 / total.max(1.0)
                    } else {
                        0.0
                    },
                )
            }
        }
    }

    /// When the line would look different again, or never.
    fn next(&self, now: Instant, width: f32) -> Option<Instant> {
        let (_, speed) = self.part(now);
        (speed > 0.0).then(|| {
            let half_pixel = 0.5 / (width.max(1.0) * speed);
            let slowest = if self.focused { 0.016 } else { 1.0 };
            now + Duration::from_secs_f32(half_pixel.max(slowest))
        })
    }
}

impl<M> canvas::Program<M> for Meter {
    type State = Glide;

    fn update(
        &self,
        shown: &mut Glide,
        event: &Event,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let (part, _) = self.part(*now);
        // A new confirmation, or turning off, is a distance to travel. Growing is followed as is.
        if (shown.value - part).abs() * bounds.width > 1.5 {
            if shown.toward(part, SMOOTH / 2.0, *now) {
                return Some(canvas::Action::request_redraw());
            }
        } else {
            *shown = Glide::new(part);
        }
        self.next(*now, bounds.width)
            .map(canvas::Action::request_redraw_at)
    }

    fn draw(
        &self,
        shown: &Glide,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let line = |frame: &mut Frame, width: f32, fill: canvas::Fill| {
            let size = Size::new(width, bounds.height);
            let shape = Path::rounded_rectangle(Point::ORIGIN, size, (bounds.height / 2.0).into());
            frame.fill(&shape, fill);
        };
        let ink = style::on_container(theme);
        line(&mut frame, bounds.width, ink.scale_alpha(0.13).into());
        let width = bounds.width * shown.value.clamp(0.0, 1.0);
        if width >= 1.0 {
            let color = match self.fill {
                Fill::Leaving { .. } => ink.scale_alpha(0.45),
                _ => style::panel_accent(theme),
            };
            // The newest footage is the most vivid.
            let shade = canvas::gradient::Linear::new(Point::ORIGIN, Point::new(width, 0.0))
                .add_stop(0.0, color.scale_alpha(0.55))
                .add_stop(1.0, color);
            line(&mut frame, width.max(bounds.height), shade.into());
        }
        vec![frame.into_geometry()]
    }
}

/// A round light whose color changes gently with the recorder's state.
pub struct Light {
    pub color: fn(&Theme) -> Color,
    /// Filled while something is recorded, a ring otherwise.
    pub lit: bool,
}

#[derive(Default)]
pub struct LightState {
    lit: Option<Glide>,
}

impl Light {
    pub fn view<'a>(self, size: f32) -> Element<'a, Message> {
        Canvas::new(self).width(size).height(size).into()
    }
}

impl<M> canvas::Program<M> for Light {
    type State = LightState;

    fn update(
        &self,
        state: &mut LightState,
        event: &Event,
        _: Rectangle,
        _: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        let Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        let target = if self.lit { 1.0 } else { 0.0 };
        state
            .lit
            .get_or_insert(Glide::new(target))
            .toward(target, SMOOTH, *now)
            .then(canvas::Action::request_redraw)
    }

    fn draw(
        &self,
        state: &LightState,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let lit = state
            .lit
            .map_or(if self.lit { 1.0 } else { 0.0 }, |lit| lit.value);
        let radius = bounds.width / 2.0;
        let color = mix(
            style::on_container(theme).scale_alpha(0.4),
            (self.color)(theme),
            lit,
        );
        let ring = Path::circle(frame.center(), radius - 1.25);
        let edge = canvas::Stroke::default().with_width(2.5).with_color(color);
        frame.stroke(&ring, edge);
        frame.fill(&Path::circle(frame.center(), radius * lit), color);
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_grows_smoothly_but_never_far_past_what_is_confirmed() {
        let at = Instant::now();
        let later = |seconds: f32| at + Duration::from_secs_f32(seconds);
        let meter = |seconds| Meter {
            fill: Fill::Growing { seconds, at },
            capacity: 30.0,
            focused: true,
        };
        assert_eq!(meter(12.0).part(at).0, 0.4);
        assert_eq!(meter(12.0).part(later(1.5)).0, 0.45);
        // The recorder stopped confirming: the line waits and draws nothing more.
        assert_eq!(meter(12.0).part(later(60.0)).0, 17.0 / 30.0);
        assert!(meter(12.0).next(later(60.0), 800.0).is_none());
        // It needs no frames once it is full, and few while it grows slowly.
        assert_eq!(meter(29.0).part(later(2.0)), (1.0, 0.0));
        assert!(meter(29.0).next(later(2.0), 800.0).is_none());
        let slow = Meter {
            capacity: 600.0,
            ..meter(12.0)
        };
        assert!(slow.next(at, 800.0).unwrap() >= later(0.3));
        let covered = Meter {
            focused: false,
            ..meter(12.0)
        };
        assert_eq!(covered.next(at, 800.0), Some(later(1.0)));
    }

    #[test]
    fn kept_footage_runs_out_with_its_time() {
        let now = Instant::now();
        let until = now + Duration::from_secs(60);
        let meter = Meter {
            fill: Fill::Leaving { until, total: 60.0 },
            capacity: 30.0,
            focused: true,
        };
        assert_eq!(meter.part(now).0, 1.0);
        assert_eq!(meter.part(now + Duration::from_secs(45)).0, 0.25);
        assert_eq!(meter.part(until), (0.0, 0.0));
        assert!(meter.next(until, 800.0).is_none());
    }
}
