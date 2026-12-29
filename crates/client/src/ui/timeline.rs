//! Studio's timeline: film, sound, titles and music over one ruler, edited by dragging.

use super::{Message, style};
use crate::studio::Project;
use crate::studio::creative::Overlay;
use iced::alignment::Vertical;
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Image, Path, Stroke, Text};
use iced::widget::image::Handle;
use iced::widget::text::Alignment;
use iced::widget::{column, stack};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

pub const RULER: f32 = 30.0;
pub const FILM: f32 = 66.0;
pub const SOUND: f32 = 46.0;
pub const TITLE: f32 = 34.0;
pub const LANE_GAP: f32 = 8.0;
/// Space before zero, so that the first handle and the playhead can be grabbed.
const EDGE: f32 = 16.0;
const HANDLE: f32 = 13.0;
/// The shortest part or title that dragging can leave.
const SHORTEST: u64 = 100_000_000;
/// The last frame lies just before the end.
pub const LAST_FRAME: u64 = 34_000_000;

/// What the inspector shows and the keys act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected {
    Part(usize),
    Sound(u32),
    Overlay(usize),
    Music,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneKind {
    Film,
    Sound(u32),
    Overlay(usize),
    Music,
}

pub struct Lane {
    pub kind: LaneKind,
    pub top: f32,
    pub height: f32,
}

/// The project's lanes from top to bottom.
pub fn lanes(project: &Project) -> Vec<Lane> {
    let sound = project
        .audio_tracks
        .iter()
        .map(|track| (LaneKind::Sound(track.stream), SOUND));
    let overlays =
        (0..project.creative.overlays.len()).map(|index| (LaneKind::Overlay(index), TITLE));
    let music = project
        .creative
        .background_audio
        .iter()
        .map(|_| (LaneKind::Music, TITLE));
    let mut top = RULER;
    overlays
        .chain([(LaneKind::Film, FILM)])
        .chain(sound)
        .chain(music)
        .map(|(kind, height)| {
            let lane = Lane { kind, top, height };
            top += height + LANE_GAP;
            lane
        })
        .collect()
}

pub fn height(project: &Project) -> f32 {
    lanes(project)
        .last()
        .map_or(RULER, |lane| lane.top + lane.height + LANE_GAP)
}

#[derive(Clone, Copy)]
pub struct Timeline<'a> {
    pub project: &'a Project,
    /// Pictures spread evenly over the source clip.
    pub film: &'a [Handle],
    /// Loudness of each sound track over the source, 0 to 1.
    pub waves: &'a [(u32, Vec<f32>)],
    pub selected: Selected,
    pub playhead: u64,
    pub editable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    Playhead,
    /// A new start or end of a part, in time of the source.
    TrimStart(usize, u64),
    TrimEnd(usize, u64),
    /// A block's new start and end; `grip` is where in it the pointer holds.
    Move {
        target: Selected,
        start: u64,
        end: u64,
        grip: u64,
    },
    Start {
        target: Selected,
        start: u64,
        end: u64,
    },
    End {
        target: Selected,
        start: u64,
        end: u64,
    },
}

impl<'a> Timeline<'a> {
    pub fn view(self, width: f32) -> Element<'a, Message> {
        let height = height(self.project);
        // Pictures are drawn above shapes, so handles need a layer of their own.
        stack![
            canvas::Canvas::new(Media(self)).width(width).height(height),
            canvas::Canvas::new(self).width(width).height(height),
        ]
        .into()
    }

    fn duration(&self) -> u64 {
        self.project.timeline_duration_ns().max(1)
    }

    fn scale(&self, width: f32) -> f64 {
        f64::from(width - 2.0 * EDGE) / self.duration() as f64
    }

    fn x(&self, time: u64, width: f32) -> f32 {
        EDGE + (time as f64 * self.scale(width)) as f32
    }

    fn time(&self, x: f32, width: f32) -> u64 {
        (f64::from(x - EDGE) / self.scale(width)).max(0.0) as u64
    }

    /// Start and end of a block that is not part of the film.
    fn block(&self, target: Selected) -> Option<(u64, u64)> {
        let creative = &self.project.creative;
        match target {
            Selected::Overlay(index) => creative.overlays.get(index).map(|overlay| match overlay {
                Overlay::Image(image) => (image.start_ns, image.end_ns),
                Overlay::Text(text) => (text.start_ns, text.end_ns),
            }),
            Selected::Music => creative.background_audio.as_ref().map(|audio| {
                let length = audio.source_out_ns - audio.source_in_ns;
                (audio.position_ns, audio.position_ns + length)
            }),
            _ => None,
        }
    }

    /// What the pointer would pick up at a position.
    fn grab(&self, at: Point, width: f32) -> (Drag, Option<Selected>) {
        let time = self.time(at.x, width);
        let lane = lanes(self.project)
            .into_iter()
            .find(|lane| (lane.top..lane.top + lane.height).contains(&at.y));
        let Some(lane) = lane else {
            return (Drag::Playhead, None);
        };
        let near = |edge: u64, inward: f32| {
            let offset = (at.x - self.x(edge, width)) * inward;
            (-6.0..HANDLE + 3.0).contains(&offset)
        };
        match lane.kind {
            LaneKind::Sound(stream) => (Drag::Playhead, Some(Selected::Sound(stream))),
            LaneKind::Film => {
                let clips = &self.project.clips;
                if let Selected::Part(index) = self.selected
                    && self.editable
                    && let Some(clip) = clips.get(index)
                {
                    let end = clip.position_ns + clip.source_out_ns - clip.source_in_ns;
                    if near(clip.position_ns, 1.0) {
                        return (Drag::TrimStart(index, clip.source_in_ns), None);
                    }
                    if near(end, -1.0) {
                        return (Drag::TrimEnd(index, clip.source_out_ns), None);
                    }
                }
                let part = clips.iter().position(|clip| {
                    let end = clip.position_ns + clip.source_out_ns - clip.source_in_ns;
                    (clip.position_ns..end).contains(&time)
                });
                (Drag::Playhead, part.map(Selected::Part))
            }
            LaneKind::Overlay(_) | LaneKind::Music => {
                let target = match lane.kind {
                    LaneKind::Overlay(index) => Selected::Overlay(index),
                    _ => Selected::Music,
                };
                let Some((start, end)) = self.block(target) else {
                    return (Drag::Playhead, None);
                };
                let drag = if !self.editable {
                    Drag::Playhead
                } else if near(start, 1.0) {
                    Drag::Start { target, start, end }
                } else if near(end, -1.0) {
                    Drag::End { target, start, end }
                } else if (start..end).contains(&time) {
                    let grip = time - start;
                    Drag::Move {
                        target,
                        start,
                        end,
                        grip,
                    }
                } else {
                    return (Drag::Playhead, None);
                };
                (drag, Some(target))
            }
        }
    }

    fn moved(&self, drag: Drag, x: f32, width: f32) -> Drag {
        let limit = self.duration();
        // Beyond the left edge a part can still be extended, so time may be negative here.
        let time = (f64::from(x - EDGE) / self.scale(width)) as i64;
        let inside = |time: i64| time.clamp(0, limit as i64) as u64;
        match drag {
            Drag::Playhead => Drag::Playhead,
            Drag::TrimStart(index, start) => {
                let Some(clip) = self.project.clips.get(index) else {
                    return drag;
                };
                let source = clip.source_in_ns as i64 + time - clip.position_ns as i64;
                let last = (clip.source_out_ns - SHORTEST.min(clip.source_out_ns)) as i64;
                let _ = start;
                Drag::TrimStart(index, source.clamp(0, last.max(0)) as u64)
            }
            Drag::TrimEnd(index, _) => {
                let Some(clip) = self.project.clips.get(index) else {
                    return drag;
                };
                let source = clip.source_in_ns as i64 + time - clip.position_ns as i64;
                let first = (clip.source_in_ns + SHORTEST).min(self.project.duration_ns) as i64;
                Drag::TrimEnd(
                    index,
                    source.clamp(first, self.project.duration_ns as i64) as u64,
                )
            }
            Drag::Move {
                target,
                start,
                end,
                grip,
            } => {
                let length = end - start;
                let start =
                    (time - grip as i64).clamp(0, limit.saturating_sub(length) as i64) as u64;
                Drag::Move {
                    target,
                    start,
                    end: start + length,
                    grip,
                }
            }
            Drag::Start { target, end, .. } => Drag::Start {
                target,
                start: inside(time).min(end.saturating_sub(SHORTEST)),
                end,
            },
            Drag::End { target, start, .. } => Drag::End {
                target,
                start,
                end: inside(time)
                    .max(start + SHORTEST)
                    .min(limit.max(start + SHORTEST)),
            },
        }
    }

    /// Where a part is drawn, following its handle while that is dragged.
    fn part(&self, index: usize, drag: Option<Drag>, width: f32) -> Option<(f32, f32)> {
        let clip = self.project.clips.get(index)?;
        let place = |source: u64| {
            let offset = source as f64 - clip.source_in_ns as f64 + clip.position_ns as f64;
            EDGE + (offset * self.scale(width)) as f32
        };
        let (start, end) = match drag {
            Some(Drag::TrimStart(part, start)) if part == index => (start, clip.source_out_ns),
            Some(Drag::TrimEnd(part, end)) if part == index => (clip.source_in_ns, end),
            _ => (clip.source_in_ns, clip.source_out_ns),
        };
        Some((place(start), place(end)))
    }
}

fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Path {
    Path::rounded_rectangle(
        Point::new(x, y),
        Size::new(width.max(0.0), height),
        radius.min(width.max(0.0) / 2.0).into(),
    )
}

fn label(content: String, position: Point, align_x: Alignment, color: Color) -> Text {
    Text {
        content,
        position,
        align_x,
        align_y: Vertical::Center,
        color,
        size: style::TINY.into(),
        font: style::MEDIUM,
        ..Text::default()
    }
}

/// Everything under the handles: film frames and sound.
struct Media<'a>(Timeline<'a>);

impl<M> canvas::Program<M> for Media<'_> {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let line = &self.0;
        let mut frame = Frame::new(renderer, bounds.size());
        let background = theme.extended_palette().background;
        let width = bounds.width;
        let duration = line.project.duration_ns.max(1) as f64;
        for lane in lanes(line.project) {
            if matches!(lane.kind, LaneKind::Overlay(_) | LaneKind::Music) {
                frame.fill(
                    &rounded(
                        EDGE,
                        lane.top,
                        width - 2.0 * EDGE,
                        lane.height,
                        style::RADIUS,
                    ),
                    background.base.color.scale_alpha(0.5),
                );
                continue;
            }
            for (index, clip) in line.project.clips.iter().enumerate() {
                let Some((left, right)) = line.part(index, None, width) else {
                    continue;
                };
                // A hairline of air between parts.
                let (left, right) = (left + 1.0, right - 1.0);
                let area = Rectangle::new(
                    Point::new(left, lane.top),
                    Size::new((right - left).max(1.0), lane.height),
                );
                let span = (clip.source_out_ns - clip.source_in_ns) as f64;
                let source = |x: f32| {
                    clip.source_in_ns as f64 + f64::from((x - left) / (right - left)) * span
                };
                let shape = rounded(left, lane.top, area.width, lane.height, style::RADIUS);
                match lane.kind {
                    LaneKind::Film => {
                        frame.fill(&shape, background.strong.color);
                        if line.film.is_empty() {
                            continue;
                        }
                        frame.with_clip(area, |frame| {
                            let tile = lane.height * 16.0 / 9.0;
                            let mut x = left;
                            while x < right {
                                let at = source((x + tile / 2.0).min(right)) / duration;
                                let picture = (at * line.film.len() as f64) as usize;
                                let picture = &line.film[picture.min(line.film.len() - 1)];
                                let mut picture = Image::new(picture.clone());
                                // Applied to the clip region, which rounds the whole part.
                                picture.border_radius = style::RADIUS.into();
                                frame.draw_image(
                                    Rectangle::new(
                                        Point::new(x, lane.top),
                                        Size::new(tile, lane.height),
                                    ),
                                    picture,
                                );
                                x += tile;
                            }
                        });
                    }
                    LaneKind::Sound(stream) => {
                        let track = line
                            .project
                            .audio_tracks
                            .iter()
                            .find(|track| track.stream == stream);
                        let muted = track.is_none_or(|track| track.muted || track.volume == 0);
                        let volume = track.map_or(1.0, |track| f32::from(track.volume) / 100.0);
                        let (fill, ink) = if muted {
                            (
                                background.neutral.color,
                                style::muted(theme).scale_alpha(0.4),
                            )
                        } else {
                            (style::accent(theme).scale_alpha(0.2), style::accent(theme))
                        };
                        frame.fill(&shape, fill);
                        let Some((_, peaks)) = line
                            .waves
                            .iter()
                            .find(|(wave, peaks)| *wave == stream && !peaks.is_empty())
                        else {
                            continue;
                        };
                        let mut x = left + 6.0;
                        while x < right - 6.0 {
                            let from = (source(x) / duration * peaks.len() as f64) as usize;
                            let to = (source(x + 5.0) / duration * peaks.len() as f64) as usize;
                            let last = peaks.len();
                            let peak = peaks[from.min(last - 1)
                                ..to.clamp(from + 1, last.max(from + 1)).min(last)]
                                .iter()
                                .fold(0.0_f32, |loudest, peak| loudest.max(*peak));
                            let size = (peak * volume * (lane.height - 12.0))
                                .clamp(3.0, lane.height - 10.0);
                            let y = lane.top + (lane.height - size) / 2.0;
                            frame.fill(&rounded(x, y, 3.0, size, 1.5), ink);
                            x += 5.0;
                        }
                    }
                    _ => {}
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

impl canvas::Program<Message> for Timeline<'_> {
    type State = Option<Drag>;

    fn update(
        &self,
        drag: &mut Option<Drag>,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let (grabbed, select) = self.grab(at, bounds.width);
                *drag = Some(grabbed);
                let message = match (grabbed, select) {
                    (Drag::Playhead, select) => {
                        Message::StudioScrub(self.time(at.x, bounds.width), select)
                    }
                    (_, Some(target)) => Message::StudioSelect(target),
                    _ => return Some(canvas::Action::request_redraw().and_capture()),
                };
                Some(canvas::Action::publish(message).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let grabbed = (*drag)?;
                let x = cursor.position()?.x - bounds.x;
                let moved = self.moved(grabbed, x, bounds.width);
                *drag = Some(moved);
                Some(if moved == Drag::Playhead {
                    let time = self.time(x, bounds.width);
                    canvas::Action::publish(Message::StudioScrub(time, None)).and_capture()
                } else {
                    canvas::Action::request_redraw().and_capture()
                })
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let message = match drag.take()? {
                    Drag::Playhead => Message::StudioSeekReleased,
                    Drag::TrimStart(index, start) => {
                        let end = self.project.clips.get(index)?.source_out_ns;
                        Message::StudioTrim(index, start, end)
                    }
                    Drag::TrimEnd(index, end) => {
                        let start = self.project.clips.get(index)?.source_in_ns;
                        Message::StudioTrim(index, start, end)
                    }
                    Drag::Move {
                        target, start, end, ..
                    }
                    | Drag::Start { target, start, end }
                    | Drag::End { target, start, end } => Message::StudioSpan(target, start, end),
                };
                Some(canvas::Action::publish(message).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        drag: &Option<Drag>,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let (accent, muted) = (style::accent(theme), style::muted(theme));
        let text = theme.palette().text;
        let width = bounds.width;

        // The ruler, with a small mark between two times.
        let step = tick_step(self.duration() as f64 / 1e9, width);
        for tick in 0.. {
            let at = (f64::from(tick) * step / 2.0 * 1e9) as u64;
            if at > self.duration() {
                break;
            }
            let x = self.x(at, width);
            let hidden = (x - self.x(self.playhead, width)).abs() < 24.0;
            if tick % 2 == 0 && hidden {
                // The playhead lies over this time.
            } else if tick % 2 == 0 {
                let words = style::clock(at as f64 / 1e9);
                let align = if tick == 0 {
                    Alignment::Left
                } else {
                    Alignment::Center
                };
                frame.fill_text(label(words, Point::new(x, 12.0), align, muted));
            } else {
                frame.fill(
                    &Path::circle(Point::new(x, 12.0), 1.5),
                    muted.scale_alpha(0.6),
                );
            }
        }

        for lane in lanes(self.project) {
            let (target, words, color) = match lane.kind {
                LaneKind::Film => continue,
                LaneKind::Sound(stream) => {
                    if self.selected == Selected::Sound(stream) {
                        let outline = rounded(
                            EDGE,
                            lane.top + 1.0,
                            width - 2.0 * EDGE,
                            lane.height - 2.0,
                            style::RADIUS,
                        );
                        frame.stroke(
                            &outline,
                            Stroke::default().with_width(2.0).with_color(accent),
                        );
                    }
                    continue;
                }
                LaneKind::Overlay(index) => match &self.project.creative.overlays[index] {
                    Overlay::Text(title) => (
                        Selected::Overlay(index),
                        title.text.replace('\n', " "),
                        style::TITLE_TRACK,
                    ),
                    Overlay::Image(image) => (
                        Selected::Overlay(index),
                        file_name(&image.path),
                        style::PICTURE_TRACK,
                    ),
                },
                LaneKind::Music => (
                    Selected::Music,
                    self.project
                        .creative
                        .background_audio
                        .as_ref()
                        .map_or_else(String::new, |audio| file_name(&audio.path)),
                    style::MUSIC_TRACK,
                ),
            };
            let span = match *drag {
                Some(
                    Drag::Move {
                        target: held,
                        start,
                        end,
                        ..
                    }
                    | Drag::Start {
                        target: held,
                        start,
                        end,
                    }
                    | Drag::End {
                        target: held,
                        start,
                        end,
                    },
                ) if held == target => Some((start, end)),
                _ => self.block(target),
            };
            let Some((start, end)) = span else {
                continue;
            };
            let (left, right) = (self.x(start, width), self.x(end, width));
            frame.fill(
                &rounded(left, lane.top, right - left, lane.height, style::RADIUS),
                color,
            );
            let dark = Color::from_rgb8(0x24, 0x18, 0x3d);
            let selected = self.selected == target;
            if selected {
                frame.stroke(
                    &rounded(
                        left + 1.0,
                        lane.top + 1.0,
                        right - left - 2.0,
                        lane.height - 2.0,
                        13.0,
                    ),
                    Stroke::default().with_width(2.5).with_color(text),
                );
                for x in [left + 6.0, right - 9.0] {
                    frame.fill(
                        &rounded(x, lane.top + lane.height / 2.0 - 7.0, 3.0, 14.0, 1.5),
                        dark.scale_alpha(0.7),
                    );
                }
            }
            let inside = Rectangle::new(
                Point::new(left + 16.0, lane.top),
                Size::new((right - left - 32.0).max(0.0), lane.height),
            );
            frame.with_clip(inside, |frame| {
                let mut words = label(
                    words,
                    Point::new(left + 16.0, lane.top + lane.height / 2.0),
                    Alignment::Left,
                    dark,
                );
                words.max_width = f32::INFINITY;
                frame.fill_text(words);
            });
        }

        self.draw_part_handles(&mut frame, *drag, theme, width);

        // The playhead goes over everything it cuts through.
        if !matches!(drag, Some(Drag::TrimStart(..) | Drag::TrimEnd(..))) {
            let x = self.x(self.playhead.min(self.duration()), width);
            frame.fill(
                &rounded(x - 1.25, 16.0, 2.5, bounds.height - 16.0, 1.25),
                text,
            );
            // A drop, pointing at the frame under it.
            let head = Path::new(|path| {
                path.move_to(Point::new(x, 30.0));
                path.quadratic_curve_to(Point::new(x - 9.0, 20.0), Point::new(x - 8.0, 11.0));
                path.quadratic_curve_to(Point::new(x - 7.0, 3.0), Point::new(x, 3.0));
                path.quadratic_curve_to(Point::new(x + 7.0, 3.0), Point::new(x + 8.0, 11.0));
                path.quadratic_curve_to(Point::new(x + 9.0, 20.0), Point::new(x, 30.0));
                path.close();
            });
            frame.fill(&head, text);
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        drag: &Option<Drag>,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let drag_or_hover = drag.or_else(|| {
            let at = cursor.position_in(bounds)?;
            Some(self.grab(at, bounds.width).0)
        });
        match (drag_or_hover, drag) {
            (
                Some(
                    Drag::TrimStart(..) | Drag::TrimEnd(..) | Drag::Start { .. } | Drag::End { .. },
                ),
                _,
            ) => mouse::Interaction::ResizingHorizontally,
            (Some(Drag::Move { .. }), Some(_)) => mouse::Interaction::Grabbing,
            (Some(Drag::Move { .. }), None) => mouse::Interaction::Grab,
            (Some(Drag::Playhead), _) => mouse::Interaction::Pointer,
            (None, _) => mouse::Interaction::default(),
        }
    }
}

impl Timeline<'_> {
    /// The frame around the selected part, with a handle at each end.
    fn draw_part_handles(&self, frame: &mut Frame, drag: Option<Drag>, theme: &Theme, width: f32) {
        let Selected::Part(index) = self.selected else {
            return;
        };
        let Some(film) = lanes(self.project)
            .into_iter()
            .find(|lane| lane.kind == LaneKind::Film)
        else {
            return;
        };
        let (Some((left, right)), Some((old_left, old_right))) =
            (self.part(index, drag, width), self.part(index, None, width))
        else {
            return;
        };
        let accent = style::accent(theme);
        let backdrop = theme.extended_palette().background.weakest.color;
        // What the drag would cut away, or bring back.
        for (from, to, cut) in [
            (old_left, left, left > old_left),
            (right, old_right, right < old_right),
            (left, old_left, false),
            (old_right, right, false),
        ] {
            if to > from {
                let shade = if cut {
                    backdrop.scale_alpha(0.78)
                } else {
                    accent.scale_alpha(0.3)
                };
                frame.fill_rectangle(
                    Point::new(from, film.top),
                    Size::new(to - from, film.height),
                    shade,
                );
            }
        }
        frame.stroke(
            &rounded(
                left + 1.5,
                film.top + 1.5,
                right - left - 3.0,
                film.height - 3.0,
                13.0,
            ),
            Stroke::default().with_width(3.0).with_color(accent),
        );
        if self.editable {
            let grip = style::on_accent(theme);
            for x in [left, right - HANDLE] {
                frame.fill(&rounded(x, film.top, HANDLE, film.height, 6.5), accent);
                frame.fill(
                    &rounded(
                        x + HANDLE / 2.0 - 1.5,
                        film.top + film.height / 2.0 - 10.0,
                        3.0,
                        20.0,
                        1.5,
                    ),
                    grip,
                );
            }
        }
        if let Some(Drag::TrimStart(_, at) | Drag::TrimEnd(_, at)) = drag {
            let edge = if matches!(drag, Some(Drag::TrimStart(..))) {
                left
            } else {
                right
            };
            let x = edge.clamp(44.0, (width - 44.0).max(44.0));
            frame.fill(&rounded(x - 38.0, 1.0, 76.0, 24.0, 12.0), accent);
            let words = precise(at as f64 / 1e9);
            let color = style::on_accent(theme);
            frame.fill_text(label(words, Point::new(x, 13.0), Alignment::Center, color));
        }
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

/// Seconds between two times on the ruler, at least 80 pixels apart.
fn tick_step(duration: f64, width: f32) -> f64 {
    let most = f64::from(width / 80.0).max(1.0);
    [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0]
        .into_iter()
        .find(|step| duration / step <= most)
        .unwrap_or(600.0)
}

/// A position in a clip to a hundredth of a second.
pub fn precise(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}.{:02}",
        hundredths / 6000,
        hundredths / 100 % 60,
        hundredths % 100
    )
}

/// Loudness per column of FFmpeg's waveform picture, whose bars are centered on its middle row.
pub fn peaks(pixels: &[u8], width: usize, height: usize) -> Vec<f32> {
    (0..width)
        .map(|x| {
            let drawn = (0..height)
                .filter(|y| pixels[(y * width + x) * 4 + 3] > 0)
                .count();
            drawn as f32 / height as f32
        })
        .collect()
}

/// Titles and pictures over the video, dragged to where they should be.
pub struct Placement<'a> {
    pub project: &'a Project,
    pub playhead: u64,
    pub selected: Selected,
    /// Width and height of the source video.
    pub video: (u32, u32),
    /// Pictures that were loaded for overlays, with their width and height.
    pub pictures: &'a std::collections::HashMap<std::path::PathBuf, (Handle, u32, u32)>,
    /// Whether the video underneath already shows the overlays.
    pub rendered: bool,
    pub editable: bool,
}

/// The held overlay and where in it the pointer holds.
#[derive(Default)]
pub struct Hold(Option<(usize, iced::Vector)>);

impl<'a> Placement<'a> {
    pub fn view(self) -> Element<'a, Message> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// The video's own area inside the black stage.
    fn picture(&self, size: Size) -> Rectangle {
        let ratio = self.video.0.max(1) as f32 / self.video.1.max(1) as f32;
        let (width, height) = if size.width / size.height > ratio {
            (size.height * ratio, size.height)
        } else {
            (size.width, size.width / ratio)
        };
        Rectangle::new(
            Point::new((size.width - width) / 2.0, (size.height - height) / 2.0),
            Size::new(width, height),
        )
    }

    /// Where an overlay lies, if it is shown at the playhead.
    fn area(&self, index: usize, video: Rectangle) -> Option<Rectangle> {
        let (start, end, x, y, size) = match self.project.creative.overlays.get(index)? {
            Overlay::Text(title) => {
                let scale = video.height / self.video.1.max(1) as f32;
                let font = f32::from(title.font_size) * scale;
                let lines = title.text.lines();
                let longest = lines
                    .clone()
                    .map(|line| line.chars().count())
                    .max()
                    .unwrap_or(1);
                // The desktop's font decides the exact width; this is close enough to hold on to.
                let size = Size::new(
                    longest as f32 * font * 0.5 + 6.0,
                    lines.count().max(1) as f32 * font * 1.25,
                );
                (title.start_ns, title.end_ns, title.x, title.y, size)
            }
            Overlay::Image(image) => {
                let width = f32::from(image.width) / 10_000.0 * video.width;
                let ratio = self
                    .pictures
                    .get(&image.path)
                    .map_or(1.0, |(_, width, height)| {
                        *height as f32 / (*width).max(1) as f32
                    });
                (
                    image.start_ns,
                    image.end_ns,
                    image.x,
                    image.y,
                    Size::new(width, width * ratio),
                )
            }
        };
        (start..=end).contains(&self.playhead).then(|| {
            let place = |value: u16, length: f32| f32::from(value) / 10_000.0 * length;
            Rectangle::new(
                Point::new(
                    video.x + place(x, video.width),
                    video.y + place(y, video.height),
                ),
                size,
            )
        })
    }
}

impl canvas::Program<Message> for Placement<'_> {
    type State = Hold;

    fn update(
        &self,
        hold: &mut Hold,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let video = self.picture(bounds.size());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                // The overlay drawn last is on top.
                let (index, area) = (0..self.project.creative.overlays.len())
                    .rev()
                    .filter_map(|index| Some((index, self.area(index, video)?)))
                    .find(|(_, area)| area.expand(6.0).contains(at))?;
                if self.editable {
                    hold.0 = Some((index, at - area.position()));
                }
                let select = Message::StudioSelect(Selected::Overlay(index));
                Some(canvas::Action::publish(select).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (index, grip) = hold.0?;
                let at = cursor.position()? - iced::Vector::new(bounds.x, bounds.y) - grip;
                let part = |value: f32, length: f32| {
                    ((value / length).clamp(0.0, 0.98) * 10_000.0).round() as u16
                };
                let (x, y) = (
                    part(at.x - video.x, video.width),
                    part(at.y - video.y, video.height),
                );
                Some(canvas::Action::publish(Message::StudioPlace(index, x, y)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                hold.0.take()?;
                Some(canvas::Action::capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &Hold,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let video = self.picture(bounds.size());
        frame.with_clip(video, |frame| {
            for (index, overlay) in self.project.creative.overlays.iter().enumerate() {
                let Some(area) = self.area(index, video) else {
                    continue;
                };
                match overlay {
                    _ if self.rendered => {}
                    Overlay::Text(title) => frame.fill_text(Text {
                        content: title.text.clone(),
                        position: area.position(),
                        color: Color::WHITE,
                        size: (f32::from(title.font_size) * video.height
                            / self.video.1.max(1) as f32)
                            .into(),
                        ..Text::default()
                    }),
                    Overlay::Image(image) => {
                        if let Some((picture, ..)) = self.pictures.get(&image.path) {
                            let picture = Image::new(picture.clone())
                                .opacity(f32::from(image.opacity) / 100.0);
                            frame.draw_image(area, picture);
                        }
                    }
                }
                if self.selected == Selected::Overlay(index) {
                    frame.stroke(
                        &Path::rounded_rectangle(
                            area.expand(4.0).position(),
                            area.expand(4.0).size(),
                            8.0.into(),
                        ),
                        Stroke::default()
                            .with_width(2.5)
                            .with_color(style::accent(theme)),
                    );
                }
            }
        });
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        hold: &Hold,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if hold.0.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let video = self.picture(bounds.size());
        let over = cursor.position_in(bounds).is_some_and(|at| {
            (0..self.project.creative.overlays.len())
                .filter_map(|index| self.area(index, video))
                .any(|area| area.expand(6.0).contains(at))
        });
        if over {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Names of the lanes, lined up with the timeline beside them.
pub fn heads<'a>(
    project: &'a Project,
    head: impl Fn(LaneKind) -> Element<'a, Message>,
) -> Element<'a, Message> {
    let mut names = column![iced::widget::space().height(RULER - LANE_GAP)].spacing(LANE_GAP);
    for lane in lanes(project) {
        names = names.push(
            iced::widget::container(head(lane.kind))
                .width(Length::Fill)
                .center_y(lane.height),
        );
    }
    names.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio::TimelineClip;
    use crate::studio::creative::{Creative, TextOverlay};

    const S: u64 = 1_000_000_000;

    fn project() -> Project {
        let clip = |position_ns, source_in_ns, source_out_ns| TimelineClip {
            position_ns,
            source_in_ns,
            source_out_ns,
        };
        Project {
            version: 1,
            media: "clip.mp4".into(),
            duration_ns: 30 * S,
            clips: vec![clip(0, 5 * S, 9 * S), clip(4 * S, 12 * S, 18 * S)],
            master_volume: 100,
            audio_tracks: Vec::new(),
            creative: Creative {
                overlays: vec![Overlay::Text(TextOverlay {
                    text: "Clutch".into(),
                    start_ns: S,
                    end_ns: 3 * S,
                    x: 0,
                    y: 0,
                    font_size: 40,
                })],
                background_audio: None,
            },
        }
    }

    fn line(project: &Project, selected: Selected) -> Timeline<'_> {
        Timeline {
            project,
            film: &[],
            waves: &[],
            selected,
            playhead: 0,
            editable: true,
        }
    }

    #[test]
    fn handles_trim_only_the_selected_part_within_its_source() {
        let project = project();
        let line = line(&project, Selected::Part(1));
        // Ten seconds over 1000 pixels.
        let width = 1000.0 + 2.0 * EDGE;
        let film = lanes(&project)[1].top + 10.0;
        let at = |time| Point::new(line.x(time, width), film);
        assert_eq!(line.grab(at(4 * S), width).0, Drag::TrimStart(1, 12 * S));
        assert_eq!(line.grab(at(10 * S), width).0, Drag::TrimEnd(1, 18 * S));
        assert_eq!(
            line.grab(at(2 * S), width),
            (Drag::Playhead, Some(Selected::Part(0)))
        );
        // Dragging left brings back hidden footage, also beyond the timeline's own start.
        let start = Drag::TrimStart(1, 12 * S);
        let close = |drag, expected: u64| match drag {
            Drag::TrimStart(1, at) | Drag::TrimEnd(1, at) => at.abs_diff(expected) < S / 1000,
            _ => false,
        };
        assert!(close(
            line.moved(start, line.x(3 * S, width), width),
            11 * S
        ));
        assert!(close(line.moved(start, -5000.0, width), 0));
        assert!(close(line.moved(start, 9000.0, width), 18 * S - SHORTEST));
        let end = Drag::TrimEnd(1, 18 * S);
        assert!(close(line.moved(end, 9000.0, width), 30 * S));
        assert!(close(line.moved(end, 0.0, width), 12 * S + SHORTEST));
    }

    #[test]
    fn titles_move_and_stretch_inside_the_video() {
        let project = project();
        let target = Selected::Overlay(0);
        let line = line(&project, target);
        let width = 1000.0 + 2.0 * EDGE;
        let y = lanes(&project)[0].top + 5.0;
        let (held, select) = line.grab(Point::new(line.x(2 * S, width), y), width);
        assert_eq!(select, Some(target));
        let Drag::Move { start, end, .. } = line.moved(held, 9000.0, width) else {
            panic!("{held:?}");
        };
        assert_eq!((start, end), (8 * S, 10 * S));
        let (held, _) = line.grab(Point::new(line.x(3 * S, width), y), width);
        let Drag::End { start, end, .. } = line.moved(held, 0.0, width) else {
            panic!("{held:?}");
        };
        assert_eq!((start, end), (S, S + SHORTEST));
    }

    #[test]
    fn overlays_are_placed_on_the_video_not_on_its_black_borders() {
        let project = project();
        let placement = Placement {
            project: &project,
            playhead: 2 * S,
            selected: Selected::Part(0),
            video: (1000, 1000),
            pictures: &Default::default(),
            rendered: false,
            editable: true,
        };
        let video = placement.picture(Size::new(1600.0, 900.0));
        assert_eq!((video.x, video.y, video.width), (350.0, 0.0, 900.0));
        assert_eq!(placement.area(0, video).unwrap().x, 350.0);
        let hidden = Placement {
            playhead: 5 * S,
            ..placement
        };
        assert!(hidden.area(0, video).is_none());
    }

    #[test]
    fn times_and_peaks_read_well() {
        assert_eq!(precise(65.129), "1:05.13");
        let mut pixels = vec![0; 2 * 4 * 4];
        for y in 1..3 {
            pixels[(y * 2 + 1) * 4 + 3] = 255;
        }
        assert_eq!(peaks(&pixels, 2, 4), [0.0, 0.5]);
    }
}
