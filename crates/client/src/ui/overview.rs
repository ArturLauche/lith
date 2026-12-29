use super::ring::{Ring, RingState};
use super::{App, Message, Tab, style};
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

/// Share of captured frames that may be lost before it is worth mentioning.
const DROP_LIMIT: f64 = 0.02;

impl App {
    pub(super) fn engine(&self) -> Engine {
        match self.shown.state.as_str() {
            "Stopped" => Engine::Stopped,
            "Recording" => Engine::Recording,
            "Recording failed" => Engine::Failed,
            _ => Engine::Starting,
        }
    }

    /// What is wrong with a recorder that is still running, in words for its user.
    pub(super) fn problem(&self) -> Option<String> {
        let shown = &self.shown;
        if self.engine() != Engine::Recording {
            return None;
        }
        if shown.warning && !shown.notice.is_empty() {
            return Some(shown.notice.clone());
        }
        let captured = shown.frames_written + shown.frames_dropped;
        (captured > 600 && shown.frames_dropped as f64 / captured as f64 > DROP_LIMIT).then(|| {
            "Your PC cannot keep up, so clips may stutter. Lower the frame rate or resolution under Recording.".into()
        })
    }

    pub(super) fn engine_color(&self) -> fn(&Theme) -> Color {
        match self.engine() {
            Engine::Stopped => style::muted,
            Engine::Failed => style::failure,
            _ if self.problem().is_some() => style::warning,
            _ => style::accent,
        }
    }

    pub(super) fn overview(&self) -> Element<'_, Message> {
        let width = self.content_width();
        let mut heading = row![
            text("Latest clips")
                .size(24)
                .font(style::STRONG)
                .width(Length::Fill)
        ]
        .align_y(Alignment::Center);
        if !self.clips.is_empty() {
            heading = heading.push(
                style::action("Show all", style::secondary).on_press(Message::Navigate(Tab::Clips)),
            );
        }
        column![
            self.replay_panel(width),
            column![heading, self.latest(width)].spacing(style::GROUP),
        ]
        .spacing(26)
        .into()
    }

    /// The newest clip large, with the ones before it around it.
    fn latest(&self, width: f32) -> Element<'_, Message> {
        const GAP: f32 = super::clips::GAP;
        if self.clips.is_empty() {
            return container(
                row![
                    style::cairn(132.0),
                    column![
                        style::section(if self.loading {
                            "Looking for clips…"
                        } else {
                            "Your first clip goes here"
                        }),
                        style::note("Turn on replay, play, and press Save when something happens."),
                    ]
                    .spacing(6)
                ]
                .spacing(28)
                .align_y(Alignment::Center),
            )
            .center_x(Length::Fill)
            .padding(28)
            .style(style::surface)
            .into();
        }
        let cards = |from: usize, count: usize, width: f32| {
            row(self
                .clips
                .iter()
                .skip(from)
                .take(count)
                .map(|clip| self.clip_card(clip, width)))
            .spacing(GAP)
        };
        if self.clips.len() >= 5 && width >= 760.0 {
            // Two rows of small pictures are exactly as tall as the large one.
            let large = (width - GAP * 2.0 / 9.0) / 2.0;
            let small = (width - large - 2.0 * GAP) / 2.0;
            return row![
                cards(0, 1, large),
                column![cards(1, 2, small), cards(3, 2, small)].spacing(GAP)
            ]
            .spacing(GAP)
            .into();
        }
        let columns = ((width / 300.0) as usize).clamp(2, 4);
        cards(0, columns, super::clips::card_width(width, columns)).into()
    }

    /// Headline and explanation for the current state.
    fn replay_words(&self, target: u64) -> (&'static str, String) {
        let shown = &self.shown;
        let span = style::span(target);
        let available = shown.available_seconds as u64;
        match self.engine() {
            Engine::Stopped if shown.warning && !shown.notice.is_empty() => {
                ("Instant replay is off", shown.notice.clone())
            }
            Engine::Stopped => (
                "Instant replay is off",
                format!("Turn it on and keep playing. Lith always has the last {span} ready."),
            ),
            Engine::Starting => (
                "Turning on instant replay",
                if shown.state.starts_with("Requesting screen") {
                    "Choose what to record in the window your desktop opened.".into()
                } else {
                    "Preparing to record. This takes a moment.".into()
                },
            ),
            Engine::Recording if shown.exporting => (
                "Saving your replay",
                "Recording continues meanwhile.".into(),
            ),
            Engine::Recording => (
                "Instant replay is on",
                self.problem().unwrap_or_else(|| {
                    if available + 2 >= target {
                        format!("Ready to save the last {span}.")
                    } else if available > 0 {
                        format!("{} ready so far, up to {span}.", capitalized(available))
                    } else {
                        "Recording the first seconds.".into()
                    }
                }),
            ),
            Engine::Failed if available > 0 => (
                "Recording stopped",
                format!(
                    "{}. You can still save the footage in the ring.",
                    shown.notice.trim_end_matches('.')
                ),
            ),
            Engine::Failed => ("Recording stopped", shown.notice.clone()),
        }
    }

    fn replay_panel(&self, width: f32) -> Element<'_, Message> {
        let engine = self.engine();
        let shown = &self.shown;
        let wide = width >= 680.0;
        let ready = shown.available_seconds > 0.0;
        let target = u64::from(if engine != Engine::Stopped && shown.target_seconds > 0 {
            shown.target_seconds
        } else {
            self.prefs.settings.duration
        });
        let shortcut = if shown.shortcut_hint.is_empty() {
            "Ctrl+S"
        } else {
            &shown.shortcut_hint
        };
        let (label, hint, on_press) = match engine {
            Engine::Stopped => ("Turn on", "Ctrl+R", self.ready.then_some(Message::Start)),
            Engine::Starting => ("Starting", "", None),
            _ if shown.exporting => ("Saving", "", None),
            _ => ("Save", shortcut, ready.then_some(Message::Save)),
        };
        let ring = Ring {
            available: shown.available_seconds as f32,
            target: target as f32,
            state: match engine {
                Engine::Stopped => RingState::Off,
                Engine::Starting => RingState::Starting,
                Engine::Recording => RingState::Live,
                Engine::Failed => RingState::Failed,
            },
            // It holds still behind a game, and for people who prefer that.
            turning_since: self
                .turning
                .filter(|_| self.focused && !self.form.reduce_motion),
            label: label.into(),
            hint: hint.into(),
            on_press,
        }
        .view(236.0);

        let (headline, detail) = self.replay_words(target);
        let trouble = engine == Engine::Failed
            || self.problem().is_some()
            || (engine == Engine::Stopped && shown.warning);
        let mut explanation = row![].spacing(10);
        if trouble {
            explanation = explanation.push(style::icon(style::WARNING, 22.0, style::panel_live));
        }
        let explanation = explanation.push(
            text(detail)
                .size(17)
                .style(|theme| text::Style {
                    color: Some(style::on_container_muted(theme)),
                })
                .wrapping(text::Wrapping::WordOrGlyph),
        );

        let mut controls = row![].spacing(style::NEAR);
        if engine == Engine::Recording {
            let recording = shown.recording_seconds;
            controls = controls.push(style::tip(
                match recording {
                    Some(seconds) => style::action(
                        format!("Stop recording {}", style::clock(seconds as f64)),
                        style::on_air,
                    ),
                    None => style::action("Record everything", style::on_hero),
                }
                .on_press(Message::ContinuousRecording(recording.is_none())),
                if recording.is_some() {
                    "Finish this recording and save it as a clip"
                } else {
                    "Keep recording to one long clip until you stop it"
                },
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        if engine != Engine::Stopped {
            controls = controls.push(
                style::action(
                    match engine {
                        Engine::Failed => "Discard footage",
                        Engine::Starting => "Cancel",
                        _ => "Turn off",
                    },
                    style::on_hero,
                )
                .on_press(Message::Stop),
            );
        }
        let words = column![
            text(headline)
                .size(if wide { style::HEADLINE } else { 30.0 })
                .font(style::STRONG)
                .line_height(1.1),
            explanation,
            self.inputs(),
            // Keeps its place while there is nothing to control.
            container(controls).height(style::CONTROL),
        ]
        .spacing(16)
        .width(Length::Fill);
        let body: Element<'_, Message> = if wide {
            row![ring, words]
                .spacing(38)
                .align_y(Alignment::Center)
                .into()
        } else {
            column![container(ring).center_x(Length::Fill), words]
                .spacing(20)
                .into()
        };
        container(body)
            .padding(if wide {
                iced::Padding::from([24, 34]).left(28)
            } else {
                iced::Padding::new(20.0)
            })
            .width(Length::Fill)
            .style(style::hero)
            .into()
    }

    /// What is being recorded: picture, sound and microphone.
    fn inputs(&self) -> Element<'_, Message> {
        let settings = &self.prefs.settings;
        let shown = &self.shown;
        let stopped = self.engine() == Engine::Stopped;
        let size = if !stopped && !shown.source.is_empty() {
            // The pixel format after the size only matters in Diagnostics.
            shown.source.split(' ').next().unwrap_or_default().into()
        } else {
            settings
                .width
                .zip(settings.height)
                .map_or_else(|| "Full screen".into(), |(w, h)| format!("{w}×{h}"))
        };
        let fps = if stopped || shown.target_fps == 0 {
            settings.fps
        } else {
            shown.target_fps
        };
        #[cfg(target_os = "linux")]
        let some =
            settings.linux_audio_mode == crate::recorder::LinuxAudioMode::SelectedApplications;
        #[cfg(not(target_os = "linux"))]
        let some = false;
        let (sound_icon, sound) = match (settings.audio, some) {
            (true, false) => (style::SPEAKER, "Desktop sound"),
            (true, true) => (style::SPEAKER, "Chosen apps"),
            (false, _) => (style::SPEAKER_OFF, "No desktop sound"),
        };
        row![
            style::labelled_icon(
                style::SCREEN,
                format!("{size}, {fps} FPS"),
                style::on_container
            ),
            style::labelled_icon(sound_icon, sound, style::on_container),
            self.microphone_control(),
        ]
        .spacing(22)
        .align_y(Alignment::Center)
        .wrap()
        .vertical_spacing(8)
        .into()
    }

    /// The microphone's real state, and a way to change it.
    fn microphone_control(&self) -> Element<'_, Message> {
        let microphone = &self.prefs.settings.microphone;
        if !microphone.enabled {
            return button(style::labelled_icon(
                style::MICROPHONE_OFF,
                "Microphone off",
                style::on_container,
            ))
            .padding([8, 14])
            .style(style::on_hero)
            .on_press(Message::Navigate(Tab::Recording))
            .into();
        }
        let (muted, label, ready) = if self.engine() == Engine::Stopped {
            let label = if microphone.muted {
                "Microphone starts muted"
            } else {
                "Microphone on"
            };
            (microphone.muted, label, self.ready && !self.saving)
        } else {
            match self.shown.microphone_mute {
                MicrophoneMuteStatus::Confirmed(true) => (true, "Microphone muted", true),
                MicrophoneMuteStatus::Confirmed(false) => (false, "Microphone on", true),
                // Until the recorder confirms a change, the old state is still recorded.
                MicrophoneMuteStatus::Pending(true) => (false, "Muting microphone…", false),
                MicrophoneMuteStatus::Pending(false) => (true, "Unmuting microphone…", false),
                MicrophoneMuteStatus::Unavailable => (true, "Microphone unavailable", false),
            }
        };
        let content = style::labelled_icon(
            if muted {
                style::MICROPHONE_OFF
            } else {
                style::MICROPHONE
            },
            label,
            if muted {
                style::panel_live
            } else {
                style::on_container
            },
        );
        style::tip(
            button(content)
                .padding([8, 14])
                .style(style::on_hero)
                .on_press_maybe(ready.then_some(Message::MicrophoneMute(!muted))),
            if muted { "Unmute" } else { "Mute" },
            iced::widget::tooltip::Position::Bottom,
        )
    }
}

/// A length of time that starts a sentence.
fn capitalized(seconds: u64) -> String {
    let span = style::span(seconds);
    if span == "minute" {
        "1 minute".into()
    } else {
        span
    }
}
