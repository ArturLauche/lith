use super::{App, Message, Tab, clip_name, style};
use crate::recorder::MicrophoneMuteStatus;
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Color, Element, Length, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Engine {
    Stopped,
    Starting,
    Recording,
    Failed,
}

impl Engine {
    pub(super) fn color(self) -> fn(&Theme) -> Color {
        match self {
            Self::Stopped => style::muted,
            Self::Starting => style::accent,
            Self::Recording => style::success,
            Self::Failed => style::failure,
        }
    }
}

impl App {
    pub(super) fn engine(&self) -> Engine {
        match self.shown.state.as_str() {
            "Stopped" => Engine::Stopped,
            "Recording" => Engine::Recording,
            "Recording failed" => Engine::Failed,
            _ => Engine::Starting,
        }
    }

    /// Whether the running recorder last reported something other than routine progress.
    pub(super) fn warned(&self) -> bool {
        self.engine() == Engine::Recording && is_warning(&self.shown.notice)
    }

    pub(super) fn overview(&self) -> Element<'_, Message> {
        let engine = self.engine();
        let warned = self.warned();
        let color = if warned {
            style::warning
        } else {
            engine.color()
        };
        let status = row![
            style::dot(color),
            text(match engine {
                Engine::Stopped => "Engine idle",
                Engine::Starting => "Engine starting",
                Engine::Recording if warned => "Engine warning",
                Engine::Recording => "Engine online",
                Engine::Failed => "Engine failed",
            })
            .size(style::SMALL)
            .style(move |theme| text::Style {
                color: Some(color(theme)),
            }),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let width = self.content_width();
        let columns = if width < 640.0 { 2 } else { 3 };
        let card = super::clips::card_width(width, columns);
        let recent: Element<'_, Message> = if self.clips.is_empty() {
            style::note(if self.loading {
                "Loading recent clips…"
            } else {
                "No saved clips yet. Save a replay and it appears here."
            })
            .into()
        } else {
            row(self
                .clips
                .iter()
                .take(columns)
                .map(|clip| self.clip_card(clip, card)))
            .spacing(super::clips::GAP)
            .into()
        };
        let used: u64 = self.clips.iter().map(|clip| clip.size).sum();

        let mut page = column![
            style::header("Overview", "Your moments, ready when you are.", status),
            self.hero(engine, width),
        ]
        .spacing(28);
        if let Some(path) = &self.shown.last_export {
            page = page.push(
                row![
                    style::note(format!("Last saved · {}", clip_name(path))),
                    style::action("Open", style::link)
                        .padding(0)
                        .on_press(Message::Open(path.clone())),
                ]
                .spacing(12),
            );
        }
        page.push(
            column![
                row![
                    style::section("Recent clips").width(Length::Fill),
                    style::action("View library →", style::link)
                        .padding(0)
                        .on_press(Message::Navigate(Tab::Clips)),
                ]
                .align_y(Alignment::Center),
                recent,
            ]
            .spacing(16),
        )
        .push(
            column![
                style::line(),
                row![
                    style::note("All recordings are stored locally.").width(Length::Fill),
                    style::note(format!("Storage: {} used", style::size(used))),
                ],
            ]
            .spacing(12),
        )
        .into()
    }

    fn hero(&self, engine: Engine, width: f32) -> Element<'_, Message> {
        let settings = &self.prefs.settings;
        let stopped = engine == Engine::Stopped;
        let available = self.shown.available_seconds;
        let ready = available > 0.0;
        let target = if self.shown.target_seconds > 0 {
            self.shown.target_seconds
        } else {
            settings.duration
        };
        let warned = self.warned();
        let color = if warned {
            style::warning
        } else {
            engine.color()
        };

        let fps = if stopped || self.shown.target_fps == 0 {
            settings.fps
        } else {
            self.shown.target_fps
        };
        let source = if !stopped && !self.shown.source.is_empty() {
            self.shown.source.clone()
        } else {
            settings
                .width
                .zip(settings.height)
                .map_or_else(|| "Source size".into(), |(w, h)| format!("{w}×{h}"))
        };
        let encoder = if stopped || self.shown.encoder.is_empty() {
            &settings.encoder
        } else {
            &self.shown.encoder
        };
        let audio = if stopped || self.shown.audio.is_empty() {
            match (settings.audio, settings.microphone.enabled) {
                (true, true) => "Desktop + Microphone",
                (true, false) => "Desktop",
                (false, true) => "Microphone",
                (false, false) => "Off",
            }
            .into()
        } else {
            self.shown
                .audio
                .replace(" · @DEFAULT_MONITOR@", "")
                .replace(" · @DEFAULT_SOURCE@", "")
        };
        let spec = |value: String| {
            text(value)
                .size(12)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph)
        };
        let microphone = if !settings.microphone.enabled {
            style::check(false, "Microphone off · enable it in Recording")
        } else if stopped {
            style::check(settings.microphone.muted, "Mute microphone on next start")
                .on_toggle(Message::MicrophoneMute)
        } else {
            match self.shown.microphone_mute {
                MicrophoneMuteStatus::Confirmed(muted) => {
                    style::check(muted, "Mute microphone").on_toggle(Message::MicrophoneMute)
                }
                MicrophoneMuteStatus::Pending(true) => {
                    style::check(false, "Mute microphone · applying mute…")
                }
                MicrophoneMuteStatus::Pending(false) => {
                    style::check(false, "Mute microphone · applying unmute…")
                }
                MicrophoneMuteStatus::Unavailable => {
                    style::check(false, "Microphone mute unavailable")
                }
            }
        };
        let replay = column![
            row![
                style::dot(color),
                text(match engine {
                    Engine::Stopped => "Instant replay stopped",
                    Engine::Recording if warned => "Running with a warning, shown below",
                    Engine::Recording if ready => "Instant replay active",
                    Engine::Recording => "Filling the replay buffer…",
                    Engine::Starting => &self.shown.state,
                    Engine::Failed if ready => "Recording failed · the buffer can still be saved",
                    Engine::Failed => "Recording failed",
                })
                .style(move |theme| text::Style {
                    color: Some(color(theme)),
                }),
            ]
            .spacing(9)
            .align_y(Alignment::Center),
            column![
                text(style::clock(available)).size(46).font(style::STRONG),
                style::note(format!(
                    "Rolling replay buffer · {} target",
                    style::clock(target.into())
                )),
            ],
            style::progress(0.0..=target.max(1) as f32, available as f32),
            row![
                spec(format!("{source} · {fps} FPS")),
                spec(format!("{encoder} encoder")),
                spec(format!("Audio: {audio}")),
            ]
            .spacing(16),
            microphone,
        ]
        .spacing(16)
        .width(Length::Fill);

        let wide_button = |label: String, look: fn(&Theme, button::Status) -> button::Style| {
            button(text(label).width(Length::Fill).center())
                .padding([13, 14])
                .style(look)
        };
        let mut actions = column![].spacing(12);
        actions = actions.push(if stopped {
            wide_button("Start buffer".into(), style::primary)
                .on_press_maybe(self.ready.then_some(Message::Start))
        } else if self.shown.exporting {
            wide_button("Saving…".into(), style::primary)
        } else {
            wide_button("Save replay".into(), style::primary)
                .on_press_maybe(ready.then_some(Message::Save))
        });
        if !stopped {
            let recording = self.shown.recording_seconds;
            let label = recording.map_or("Start recording".into(), |seconds| {
                format!("Stop recording · {}", style::clock(seconds as f64))
            });
            actions = actions.push(
                wide_button(label, style::secondary).on_press_maybe(
                    (engine == Engine::Recording)
                        .then_some(Message::ContinuousRecording(recording.is_none())),
                ),
            );
            actions = actions.push(
                wide_button(
                    match engine {
                        Engine::Failed => "Discard buffer",
                        Engine::Starting => "Cancel",
                        _ => "Stop buffer",
                    }
                    .into(),
                    style::secondary,
                )
                .on_press(Message::Stop),
            );
        }
        actions = actions.push(
            container(style::note(if stopped {
                "Ctrl+R"
            } else if self.shown.shortcut_hint.is_empty() {
                "Ctrl+S in Lith"
            } else {
                &self.shown.shortcut_hint
            }))
            .center_x(Length::Fill),
        );

        let body: Element<'_, Message> = if width >= 720.0 {
            row![
                replay,
                container(style::vertical_line()).height(190),
                container(actions).width(250),
            ]
            .spacing(28)
            .align_y(Alignment::Center)
            .into()
        } else {
            column![replay, actions].spacing(20).into()
        };
        container(body).padding(28).style(style::surface).into()
    }
}

/// shortcut: notices carry no severity, so anything unrecognized counts as a warning. Replace this
/// once `Status` says how serious a notice is.
fn is_warning(notice: &str) -> bool {
    let routine = [
        "Saved ",
        "Recovered ",
        "Finishing recording",
        "Lith will ask for a screen",
        "Export already in progress",
    ];
    !notice.is_empty()
        && (notice.contains("; categorization failed")
            || !routine.iter().any(|start| notice.starts_with(start)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_routine_notices_leave_the_engine_looking_healthy() {
        assert!(!is_warning(""));
        assert!(!is_warning("Saved /clips/a.mp4"));
        assert!(!is_warning("Finishing recording…"));
        assert!(is_warning(
            "Saved /clips/a.mp4; categorization failed: denied"
        ));
        assert!(is_warning(
            "Recording resumed with Software after an interruption"
        ));
    }
}
