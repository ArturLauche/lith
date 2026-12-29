//! The replay buffer as the loop it is: footage around a ring, with one button in its middle.

use super::{Message, style};
use iced::alignment::Vertical;
use iced::animation::{Animation, Easing};
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, LineCap, Path, Stroke, Text, path};
use iced::widget::text::Alignment;
use iced::{Color, Element, Point, Radians, Rectangle, Renderer, Theme, Vector};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::time::{Duration, Instant};

pub struct Ring {
    pub available: f32,
    pub target: f32,
    pub state: RingState,
    /// When the ring began to turn, or none to hold it still.
    pub turning_since: Option<Instant>,
    pub label: String,
    pub hint: String,
    pub on_press: Option<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingState {
    Off,
    Starting,
    Live,
    Failed,
}

pub struct Feel {
    hover: Animation<bool>,
    press: Animation<bool>,
    now: Instant,
}

impl Default for Feel {
    fn default() -> Self {
        Self {
            hover: Animation::new(false)
                .duration(Duration::from_millis(260))
                .easing(Easing::EaseOutBack),
            press: Animation::new(false).very_quick(),
            now: Instant::now(),
        }
    }
}

/// How often a turning ring is drawn. It moves slowly, so this looks smooth.
const FRAME: Duration = Duration::from_millis(50);

impl Ring {
    pub fn view<'a>(self, size: f32) -> Element<'a, Message> {
        canvas::Canvas::new(self).width(size).height(size).into()
    }

    /// Cells around the ring. Lith stores two-second pieces, so a cell is one piece until there
    /// would be too many to tell apart.
    fn cells(&self) -> usize {
        let pieces = (self.target / 2.0).ceil().max(3.0);
        (pieces / (pieces / 45.0).ceil()) as usize
    }

    /// Where footage is being written, as a part of one turn. A turn takes the replay's length.
    fn head(&self, now: Instant) -> f32 {
        self.turning_since.map_or(0.0, |since| {
            (now.saturating_duration_since(since).as_secs_f32() / self.target.max(1.0)).fract()
        })
    }

    /// Brightness of the cell at `place`: new footage is bright, the oldest is about to go.
    fn glow(&self, place: f32, head: f32) -> Option<f32> {
        let age = (head - place).rem_euclid(1.0) * self.target;
        (matches!(self.state, RingState::Live | RingState::Failed) && age <= self.available)
            .then(|| 1.0 - 0.62 * age / self.target.max(1.0))
    }
}

/// A stone's outline: a circle that never quite closes on itself the same way.
fn pebble(center: Point, radius: f32, wobble: f32, turn: f32) -> Path {
    let edge = |step: usize| {
        let angle = step as f32 / 72.0 * TAU;
        let reach = radius
            * (1.0
                + wobble * (2.0 * angle - turn).sin()
                + wobble * 0.5 * (3.0 * angle + turn).cos()
                + wobble * 0.3 * (5.0 * angle - turn).cos());
        center + Vector::new(angle.cos() * reach, angle.sin() * reach)
    };
    Path::new(|path| {
        path.move_to(edge(0));
        for step in 1..72 {
            path.line_to(edge(step));
        }
        path.close();
    })
}

fn center_text(content: &str, position: Point, size: f32, strong: bool, color: Color) -> Text {
    Text {
        content: content.to_owned(),
        position,
        color,
        size: size.into(),
        font: if strong { style::STRONG } else { style::MEDIUM },
        align_x: Alignment::Center,
        align_y: Vertical::Center,
        ..Text::default()
    }
}

impl canvas::Program<Message> for Ring {
    type State = Feel;

    fn update(
        &self,
        feel: &mut Feel,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let inside = self.on_press.is_some()
            && cursor
                .position()
                .is_some_and(|at| at.distance(bounds.center()) < bounds.width * 0.36);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if inside => {
                feel.press.go_mut(true, Instant::now());
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if feel.press.value() =>
            {
                feel.press.go_mut(false, Instant::now());
                Some(match self.on_press.clone().filter(|_| inside) {
                    Some(message) => canvas::Action::publish(message).and_capture(),
                    None => canvas::Action::request_redraw(),
                })
            }
            Event::Mouse(_) if feel.hover.value() != inside => {
                feel.hover.go_mut(inside, Instant::now());
                Some(canvas::Action::request_redraw())
            }
            Event::Window(iced::window::Event::RedrawRequested(now)) => {
                feel.now = *now;
                if feel.hover.is_animating(*now) || feel.press.is_animating(*now) {
                    Some(canvas::Action::request_redraw())
                } else {
                    self.turning_since
                        .map(|_| canvas::Action::request_redraw_at(*now + FRAME))
                }
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        feel: &Feel,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let center = frame.center();
        let size = bounds.width;
        let thick = size * 0.066;
        let radius = (size - thick) / 2.0 - 2.0;
        let (ink, accent) = (style::on_container(theme), style::panel_accent(theme));
        let head = self.head(feel.now);
        let count = self.cells();
        let step = TAU / count as f32;
        // Round caps reach past each arc by half its thickness.
        let gap = (thick + size * 0.018) / radius;
        for cell in 0..count {
            let glow = self.glow((cell as f32 + 0.5) / count as f32, head);
            let start = cell as f32 * step - FRAC_PI_2;
            let arc = Path::new(|path| {
                path.arc(path::Arc {
                    center,
                    radius,
                    start_angle: Radians(start + gap / 2.0),
                    end_angle: Radians(start + (step - gap / 2.0).max(gap / 2.0 + 0.004)),
                });
            });
            frame.stroke(
                &arc,
                Stroke::default()
                    .with_width(thick)
                    .with_line_cap(LineCap::Round)
                    .with_color(
                        glow.map_or(ink.scale_alpha(0.12), |glow| accent.scale_alpha(glow)),
                    ),
            );
        }
        if self.state == RingState::Live {
            // The bead that writes: what is behind it is the replay.
            let angle = head * TAU - FRAC_PI_2;
            let at = center + Vector::new(angle.cos() * radius, angle.sin() * radius);
            frame.fill(
                &Path::circle(at, thick * 0.86),
                style::container_color(theme),
            );
            frame.fill(&Path::circle(at, thick * 0.6), style::panel_live(theme));
        }

        let hover = feel.hover.interpolate(0.0, 1.0, feel.now);
        let press = feel.press.interpolate(0.0, 1.0, feel.now);
        let enabled = self.on_press.is_some();
        let stone = size * 0.315 * (1.0 + 0.045 * hover - 0.07 * press);
        let turn = 0.7 + hover * 0.9 + head * TAU;
        let wobble = 0.03 + 0.018 * hover;
        let fill = if enabled {
            accent
        } else {
            ink.scale_alpha(0.14)
        };
        frame.fill(&pebble(center, stone, wobble, turn), fill);
        let text = if enabled {
            style::on_panel_accent(theme)
        } else {
            ink.scale_alpha(0.8)
        };
        let shift = if self.hint.is_empty() {
            0.0
        } else {
            size * 0.038
        };
        frame.fill_text(center_text(
            &self.label,
            center - Vector::new(0.0, shift),
            size * 0.1,
            true,
            text,
        ));
        frame.fill_text(center_text(
            &self.hint,
            center + Vector::new(0.0, size * 0.066),
            size * 0.054,
            false,
            text.scale_alpha(0.78),
        ));
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(&self, feel: &Feel, _: Rectangle, _: mouse::Cursor) -> mouse::Interaction {
        if feel.hover.value() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footage_trails_the_bead_and_fades_until_it_is_overwritten() {
        let ring = |available, target| Ring {
            available,
            target,
            state: RingState::Live,
            turning_since: None,
            label: String::new(),
            hint: String::new(),
            on_press: None,
        };
        assert_eq!(ring(0.0, 30.0).cells(), 15);
        assert_eq!(ring(0.0, 600.0).cells(), 42);
        // A third of the loop is written: the part just behind the bead.
        let third = ring(10.0, 30.0);
        assert!(third.glow(0.45, 0.5).unwrap() > third.glow(0.2, 0.5).unwrap());
        assert_eq!(third.glow(0.1, 0.5), None);
        assert_eq!(third.glow(0.55, 0.5), None);
        // It continues across the top of the ring.
        assert!(third.glow(0.9, 0.05).is_some());
        assert!((0..15).all(|cell| ring(31.0, 30.0).glow(cell as f32 / 15.0, 0.3).is_some()));
    }
}
