use super::{App, Field, Message, style};
use crate::desktop::Behavior;
use crate::recorder::{AudioTrackMode, BUFFER_BYTES};
use iced::widget::{column, row, text};
use iced::{Alignment, Element, Length};

const PRESETS: [(&str, &str); 3] = [("Compact", "3000"), ("Balanced", "6000"), ("High", "12000")];

/// Seconds of video that fit the buffer when the requested length does not.
fn history_limit(seconds: &str, kilobits: &str) -> Option<u64> {
    let seconds: u64 = seconds.parse().ok()?;
    let bytes_per_second = kilobits.parse::<u64>().ok().filter(|rate| *rate > 0)? * 125;
    let fits = BUFFER_BYTES / bytes_per_second;
    (fits < seconds).then_some(fits)
}

/// Picker over an asynchronously listed set of devices.
fn devices<'a, T>(
    list: &'a Option<Result<Vec<T>, String>>,
    is_selected: impl Fn(&T) -> bool,
    on_selected: impl Fn(T) -> Message + 'a,
    refresh: Message,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
{
    let picker: Element<'a, Message> = match list {
        Some(Ok(devices)) => style::select(
            devices.as_slice(),
            devices.iter().find(|device| is_selected(device)),
            on_selected,
        )
        .placeholder("Select a device")
        .width(Length::Fill)
        .into(),
        Some(Err(error)) => style::note(format!("Could not list devices: {error}"))
            .width(Length::Fill)
            .into(),
        None => style::note("Finding devices…").width(Length::Fill).into(),
    };
    row![
        picker,
        style::action("Refresh", style::secondary).on_press(refresh)
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

impl App {
    fn field(&self, label: &str, value: &str, key: Field) -> Element<'_, Message> {
        style::input(label, value)
            .on_input(move |value| Message::Field(key, value))
            .into()
    }

    fn save_button(&self) -> Element<'_, Message> {
        style::action(
            if self.saving {
                "Saving…"
            } else {
                "Save settings"
            },
            style::primary,
        )
        .on_press_maybe((!self.saving).then_some(Message::Apply))
        .into()
    }

    /// The negotiated source, with a way to ask for another screen where the desktop remembers one.
    fn capture_source(&self) -> Element<'_, Message> {
        let source = text(if self.shown.source.is_empty() {
            "—"
        } else {
            &self.shown.source
        })
        .size(style::SMALL);
        #[cfg(windows)]
        return source.into();
        #[cfg(unix)]
        column![
            source,
            style::action("Choose a different screen", style::secondary)
                .on_press(Message::ForgetScreen),
        ]
        .spacing(8)
        .into()
    }

    pub(super) fn recording_view(&self) -> Element<'_, Message> {
        let form = &self.form;
        let wide = self.wide();
        let quality = row(PRESETS.map(|(name, bitrate)| {
            style::action(
                name,
                if form.bitrate == bitrate {
                    style::chosen
                } else {
                    style::secondary
                },
            )
            .on_press(Message::Field(Field::Bitrate, bitrate.into()))
            .into()
        }))
        .spacing(8);
        let length_hint = match history_limit(&form.duration, &form.bitrate) {
            Some(fits) => format!(
                "At {} kbps the {} buffer holds about {fits} seconds, so clips end up shorter than requested. Lower the bitrate for more history.",
                form.bitrate,
                style::size(BUFFER_BYTES),
            ),
            None => "Seconds of gameplay kept ready to save, from 2 to 600.".into(),
        };
        let mut basics = column![
            style::section("Capture"),
            style::setting(
                "Capture source",
                if cfg!(windows) {
                    "Lith records the primary display."
                } else {
                    "Your desktop asks once which screen to share, and Lith remembers it."
                },
                self.capture_source(),
                wide,
            ),
            style::setting(
                "Quality",
                "Higher quality uses more storage per second.",
                quality,
                wide
            ),
            style::setting(
                "Replay length",
                length_hint,
                self.field("Seconds", &form.duration, Field::Duration),
                wide,
            ),
            style::setting(
                "Desktop audio",
                "Everything you hear, or selected applications under Advanced.",
                style::check(form.audio, "Record desktop audio").on_toggle(Message::Audio),
                wide,
            ),
            style::setting(
                "Microphone",
                "",
                style::check(form.microphone.enabled, "Record microphone")
                    .on_toggle(Message::Microphone),
                wide,
            ),
        ];
        if form.microphone.enabled {
            basics = basics
                .push(style::setting(
                    "Microphone device",
                    "",
                    self.microphone_picker(),
                    wide,
                ))
                .push(style::setting(
                    "Start muted",
                    "You can unmute from Overview while recording.",
                    style::check(form.microphone.muted, "Mute microphone on next start")
                        .on_toggle(Message::MicrophoneMute),
                    wide,
                ));
        }

        let mut advanced = column![
            style::section("Advanced"),
            style::setting(
                "Frame rate",
                "1 to 120 frames per second.",
                self.field("FPS", &form.fps, Field::Fps),
                wide,
            ),
            style::setting(
                "Bitrate",
                "500 to 100000 kbps. Quality presets set this value.",
                self.field("kbps", &form.bitrate, Field::Bitrate),
                wide,
            ),
            style::setting(
                "Resolution",
                "Source, or a size such as 1920x1080.",
                self.field(
                    "Source or WIDTHxHEIGHT",
                    &form.resolution,
                    Field::Resolution
                ),
                wide,
            ),
            style::setting(
                "Encoder",
                "Auto prefers your graphics card.",
                style::select(
                    if cfg!(windows) {
                        &["Auto", "Software", "NVENC"][..]
                    } else {
                        &["Auto", "Software", "VAAPI", "NVENC"][..]
                    },
                    Some(form.encoder.as_str()),
                    |value| Message::Field(Field::Encoder, value.into()),
                )
                .width(Length::Fill),
                wide,
            ),
            style::setting(
                "Audio tracks",
                "Separate tracks can be mixed later in Studio.",
                style::select(
                    [
                        AudioTrackMode::Mixed,
                        AudioTrackMode::Separate,
                        AudioTrackMode::MixedAndSeparate,
                    ],
                    Some(form.audio_tracks),
                    Message::AudioTracks,
                )
                .width(Length::Fill),
                wide,
            ),
        ];
        if form.microphone.enabled {
            advanced = advanced.push(style::setting(
                "Microphone volume",
                "0 to 100 percent.",
                self.field("0–100", &form.microphone_volume, Field::MicrophoneVolume),
                wide,
            ));
        }
        column![
            style::header(
                "Recording",
                "Changes apply the next time the buffer starts.",
                self.save_button(),
            ),
            basics,
            self.desktop_audio(advanced),
        ]
        .spacing(28)
        .into()
    }

    #[cfg(windows)]
    fn microphone_picker(&self) -> Element<'_, Message> {
        devices(
            &self.microphone_devices,
            |device| device.id == self.form.microphone.source,
            |device| Message::Field(Field::MicrophoneSource, device.id),
            Message::RefreshMicrophones,
        )
    }

    #[cfg(unix)]
    fn microphone_picker(&self) -> Element<'_, Message> {
        let picker = devices(
            &self.pulse_microphones,
            |source| source.id == self.form.microphone.source,
            |source| Message::Field(Field::MicrophoneSource, source.id),
            Message::RefreshPulseMicrophones,
        );
        if matches!(self.pulse_microphones, Some(Err(_))) {
            // Listing can fail without pactl; a known source name still works.
            column![
                picker,
                self.field(
                    "PulseAudio microphone source",
                    &self.form.microphone.source,
                    Field::MicrophoneSource,
                )
            ]
            .spacing(8)
            .into()
        } else {
            picker
        }
    }

    #[cfg(windows)]
    fn desktop_audio<'a>(
        &'a self,
        advanced: iced::widget::Column<'a, Message>,
    ) -> iced::widget::Column<'a, Message> {
        advanced.push(style::setting(
            "Playback device",
            "The device whose sound is recorded.",
            devices(
                &self.audio_devices,
                |device| device.id == self.form.audio_source,
                |device| Message::Field(Field::AudioSource, device.id),
                Message::RefreshAudio,
            ),
            self.wide(),
        ))
    }

    #[cfg(unix)]
    fn desktop_audio<'a>(
        &'a self,
        advanced: iced::widget::Column<'a, Message>,
    ) -> iced::widget::Column<'a, Message> {
        use crate::recorder::LinuxAudioMode;
        let form = &self.form;
        let wide = self.wide();
        let selected_only = form.linux_audio_mode == LinuxAudioMode::SelectedApplications;
        let advanced = advanced.push(style::setting(
            "Desktop audio mode",
            "Record the whole desktop or only the applications you pick.",
            style::select(
                ["Monitor", "Selected applications"],
                Some(if selected_only {
                    "Selected applications"
                } else {
                    "Monitor"
                }),
                |mode| Message::LinuxAudioMode(mode.into()),
            )
            .width(Length::Fill),
            wide,
        ));
        if !selected_only {
            return advanced.push(style::setting(
                "Monitor source",
                "PulseAudio source name. @DEFAULT_MONITOR@ follows the default output.",
                self.field("PulseAudio source", &form.audio_source, Field::AudioSource),
                wide,
            ));
        }

        let mut list = column![].spacing(10);
        match &self.audio_applications {
            Some(Ok(applications)) => {
                if applications.is_empty() {
                    list = list.push(style::note("No application is playing audio right now."));
                }
                for application in applications {
                    if application.stable {
                        let id = application.id.clone();
                        list = list.push(
                            style::check(
                                form.selected_audio_applications.contains(&id),
                                format!("{} · {id}", application.name),
                            )
                            .on_toggle(move |included| {
                                Message::AudioApplication(id.clone(), included)
                            }),
                        );
                    } else {
                        list = list.push(style::note(format!(
                            "{} · no stable application ID",
                            application.name
                        )));
                    }
                }
            }
            Some(Err(error)) => {
                list = list.push(style::note(format!(
                    "Could not discover playback apps: {error}"
                )));
            }
            None => list = list.push(style::note("Discovering playback applications…")),
        }
        for id in &form.selected_audio_applications {
            let label = match &self.audio_applications {
                Some(Ok(applications))
                    if applications
                        .iter()
                        .any(|application| application.stable && application.id == *id) =>
                {
                    continue;
                }
                Some(Ok(_)) => format!("Not running · {id}"),
                _ => format!("Not verified · {id}"),
            };
            list = list.push(
                row![
                    style::note(label).width(Length::Fill),
                    style::action("Clear", style::link)
                        .padding(0)
                        .on_press(Message::ClearAudioApplication(id.clone())),
                ]
                .spacing(8),
            );
        }
        list = list.push(
            style::action("Refresh", style::secondary).on_press(Message::RefreshApplications),
        );
        advanced.push(style::setting(
            "Recorded applications",
            if form.selected_audio_applications.is_empty() {
                "No application is selected, so recordings will contain silence."
            } else {
                "Only these applications are recorded; there is no monitor fallback."
            },
            list,
            wide,
        ))
    }

    pub(super) fn settings_view(&self) -> Element<'_, Message> {
        let form = &self.form;
        let wide = self.wide();
        let binding = if cfg!(windows) || self.shown.shortcut_hint.is_empty() {
            self.shown.shortcut.clone()
        } else {
            format!(
                "Bound to {}. {}",
                self.shown.shortcut_hint, self.shown.shortcut
            )
        };
        let storage = column![
            style::section("Storage"),
            style::setting(
                "Clip folder",
                "Saved replays and exports go here.",
                self.field("Folder path", &form.output, Field::Output),
                wide,
            ),
            style::setting(
                "Clip name prefix",
                "Letters, digits, underscores or hyphens.",
                self.field("Prefix", &form.prefix, Field::Prefix),
                wide,
            ),
            style::setting(
                "Export presets",
                "Smart Export sizes in MB, separated by commas.",
                self.field("8, 10, 25", &form.export_presets, Field::ExportPresets),
                wide,
            ),
            style::setting(
                "Live buffer",
                "Kept outside the clip folder. Exports need additional space.",
                text(format!(
                    "{} of {}",
                    style::size(self.shown.buffer_bytes),
                    style::size(BUFFER_BYTES)
                ))
                .size(style::SMALL),
                wide,
            ),
        ];
        let mut shortcuts = column![
            style::section("Shortcuts"),
            style::setting(
                "Save replay",
                binding,
                self.field("Ctrl+Shift+F9", &form.shortcut, Field::Shortcut),
                wide,
            ),
            style::setting(
                "Inside Lith",
                "Ctrl+1 to 6 switches pages. Ctrl+R starts or stops the buffer on Overview. Ctrl+S saves a replay, or your settings on Recording and Settings. Ctrl+F searches clips.",
                row![],
                wide,
            ),
        ];
        if cfg!(unix) {
            shortcuts = shortcuts.push(style::setting(
                "Command line",
                "Works with any desktop's own shortcut settings.",
                text("lith-client save").size(style::SMALL),
                wide,
            ));
        }
        let behavior = form.behavior;
        let mut feedback = column![
            style::check(behavior.sound, "Play a short sound")
                .on_toggle(move |sound| Message::Behavior(Behavior { sound, ..behavior })),
        ]
        .spacing(10);
        let mut startup = column![].spacing(10);
        if cfg!(target_os = "linux") {
            feedback = feedback.push(
                style::check(behavior.notify, "Show a notification")
                    .on_toggle(move |notify| Message::Behavior(Behavior { notify, ..behavior })),
            );
            startup = startup.push(
                style::check(behavior.start_at_login, "Open Lith at login").on_toggle(
                    move |start_at_login| {
                        Message::Behavior(Behavior {
                            start_at_login,
                            ..behavior
                        })
                    },
                ),
            );
        }
        startup = startup.push(
            style::check(behavior.start_buffer, "Start the buffer when Lith opens").on_toggle(
                move |start_buffer| {
                    Message::Behavior(Behavior {
                        start_buffer,
                        ..behavior
                    })
                },
            ),
        );
        let background = column![
            style::section("Background"),
            style::setting(
                "Startup",
                if cfg!(target_os = "linux") {
                    "At login, Lith opens in the tray without its window."
                } else {
                    ""
                },
                startup,
                wide,
            ),
            style::setting(
                "When a replay is saved",
                "The sound is also heard in recordings of desktop audio.",
                feedback,
                wide,
            ),
        ];
        let appearance = column![
            style::section("Appearance"),
            style::setting(
                "Theme",
                "",
                style::select(
                    ["System", "Dark", "Light"],
                    Some(form.mode.as_str()),
                    |mode| Message::Mode(mode.into()),
                )
                .width(Length::Fill),
                wide,
            ),
            style::setting(
                "Accent",
                "",
                style::select(
                    ["Lavender", "Blue", "Teal"],
                    Some(form.accent.as_str()),
                    |accent| Message::Accent(accent.into()),
                )
                .width(Length::Fill),
                wide,
            ),
        ];
        column![
            style::header(
                "Settings",
                "Storage, shortcuts, background and appearance.",
                self.save_button(),
            ),
            storage,
            shortcuts,
            background,
            appearance,
        ]
        .spacing(28)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_limited_only_beyond_the_buffer_budget() {
        assert_eq!(history_limit("600", "6000"), None);
        // 512 MiB at 1.5 MB per second.
        assert_eq!(history_limit("600", "12000"), Some(357));
        assert_eq!(history_limit("357", "12000"), None);
        assert_eq!(history_limit("x", "12000"), None);
        assert_eq!(history_limit("30", "0"), None);
    }
}
