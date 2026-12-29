use super::{App, Field, Message, style};
use crate::desktop::Behavior;
use crate::recorder::{AudioTrackMode, BUFFER_BYTES};
use iced::widget::{column, container, row, text};
use iced::{Alignment, Element, Length};

const PRESETS: [(&str, &str); 3] = [("Compact", "3000"), ("Balanced", "6000"), ("High", "12000")];
const LENGTHS: &[&str] = &["15", "30", "60", "120", "300", "600"];
const RESOLUTIONS: &[&str] = &["Source", "2560x1440", "1920x1080", "1280x720"];

/// An encoder's stored name, shown in words.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Encoder(&'static str);

const ENCODERS: &[Encoder] = if cfg!(windows) {
    &[Encoder("Auto"), Encoder("NVENC"), Encoder("Software")]
} else {
    &[
        Encoder("Auto"),
        Encoder("VAAPI"),
        Encoder("NVENC"),
        Encoder("Software"),
    ]
};

impl std::fmt::Display for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.0 {
            "VAAPI" => "AMD or Intel graphics (VAAPI)",
            "NVENC" => "NVIDIA graphics (NVENC)",
            "Software" => "Processor",
            _ => "Automatic",
        })
    }
}

/// A stored value with the words shown for it.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    value: String,
    words: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

/// Picker over common values that also shows a custom one.
fn choice<'a>(
    values: &[&str],
    current: &str,
    words: impl Fn(&str) -> String,
    field: Field,
) -> Element<'a, Message> {
    let mut options: Vec<_> = values.iter().map(|value| value.to_string()).collect();
    if !options
        .iter()
        .any(|value| value.eq_ignore_ascii_case(current))
    {
        options.insert(0, current.to_owned());
    }
    let options: Vec<_> = options
        .into_iter()
        .map(|value| Choice {
            words: words(&value),
            value,
        })
        .collect();
    let selected = options
        .iter()
        .find(|choice| choice.value.eq_ignore_ascii_case(current))
        .cloned();
    style::select(options, selected, move |choice: Choice| {
        Message::Field(field, choice.value)
    })
    .width(Length::Fill)
    .into()
}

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
        .placeholder("Choose a device")
        .width(Length::Fill)
        .into(),
        Some(Err(error)) => style::note(format!("Could not list devices: {error}"))
            .width(Length::Fill)
            .into(),
        None => style::note("Finding devices…").width(Length::Fill).into(),
    };
    row![
        picker,
        style::icon_button(style::REFRESH, "Look again", style::muted, Some(refresh))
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

    /// The clip folder, with the desktop's own window to choose it where there is one.
    fn folder_field(&self) -> Element<'_, Message> {
        let field = self.field("Folder path", &self.form.output, Field::Output);
        #[cfg(target_os = "linux")]
        return row![
            field,
            style::icon_button(
                style::FOLDER,
                "Choose a folder",
                style::body,
                Some(Message::PickFolder)
            )
        ]
        .spacing(4)
        .align_y(Alignment::Center)
        .into();
        #[cfg(not(target_os = "linux"))]
        field
    }

    /// A bar that appears while a page holds changes that are not saved yet.
    pub(super) fn unsaved_bar(&self) -> Option<Element<'_, Message>> {
        if !self.ready || self.form == super::Form::from(&self.prefs) {
            return None;
        }
        let problem = self.form.preferences().err();
        let words = text(match &problem {
            Some(problem) => problem.clone(),
            None if self.engine() != super::overview::Engine::Stopped
                && self
                    .form
                    .preferences()
                    .is_ok_and(|prefs| prefs.settings != self.prefs.settings) =>
            {
                "Recording changes start the next time you turn on instant replay.".into()
            }
            None => "You have unsaved changes.".into(),
        })
        .size(style::SMALL)
        .width(Length::Fill)
        .style(move |theme| text::Style {
            color: Some(if problem.is_some() {
                style::panel_live(theme)
            } else {
                style::on_container(theme)
            }),
        });
        let valid = self.form.preferences().is_ok();
        Some(
            container(
                row![
                    words,
                    style::action("Discard", style::on_hero).on_press(Message::DiscardChanges),
                    style::action(
                        if self.saving {
                            "Saving…"
                        } else {
                            "Save changes"
                        },
                        style::primary
                    )
                    .on_press_maybe((valid && !self.saving).then_some(Message::Apply)),
                ]
                .spacing(style::NEAR)
                .align_y(Alignment::Center),
            )
            .padding(iced::Padding::from([8, 8]).left(22))
            .style(style::floating)
            .into(),
        )
    }

    /// The screen being recorded, with a way to pick another where the desktop remembers one.
    fn capture_source(&self) -> Element<'_, Message> {
        #[cfg(windows)]
        return style::note("Main display").into();
        #[cfg(unix)]
        style::action("Choose another screen", style::secondary)
            .on_press(Message::ForgetScreen)
            .into()
    }

    pub(super) fn recording_view(&self) -> Element<'_, Message> {
        let form = &self.form;
        let wide = self.wide();
        let replay = [
            style::setting(
                "Replay length",
                match history_limit(&form.duration, &form.bitrate) {
                    Some(fits) => format!(
                        "At this quality only about {} fit. Choose a lower quality to keep more.",
                        style::span(fits)
                    ),
                    None => "How far back a saved replay goes.".into(),
                },
                choice(
                    LENGTHS,
                    &form.duration,
                    |seconds| {
                        seconds.parse().map_or_else(
                            |_| seconds.to_owned(),
                            |seconds: u64| match seconds {
                                60 => "1 minute".into(),
                                seconds => style::span(seconds),
                            },
                        )
                    },
                    Field::Duration,
                ),
                wide,
            ),
            style::setting(
                "Quality",
                "Higher quality looks better in fast games and makes larger files.",
                style::segments(
                    PRESETS.map(|(name, bitrate)| (name, bitrate.to_owned())),
                    &form.bitrate,
                    |bitrate| Message::Field(Field::Bitrate, bitrate),
                ),
                wide,
            ),
            style::setting(
                "Frame rate",
                "60 looks smoother. 30 is easier on slower PCs.",
                style::segments(
                    [("30", "30"), ("60", "60"), ("120", "120")]
                        .map(|(name, fps)| (name, fps.to_owned())),
                    &form.fps,
                    |fps| Message::Field(Field::Fps, fps),
                ),
                wide,
            ),
            style::setting(
                "Screen",
                if cfg!(windows) {
                    "Lith records your main display."
                } else {
                    "Your desktop asks once which screen to share, and Lith remembers it."
                },
                self.capture_source(),
                wide,
            ),
        ];

        let mut sound = vec![style::switch(
            "Record desktop sound",
            "Games, music and voices you hear.",
            form.audio,
            Message::Audio,
        )];
        if form.audio {
            sound.extend(self.sound_source(wide));
        }
        sound.push(style::switch(
            "Record my microphone",
            "",
            form.microphone.enabled,
            Message::Microphone,
        ));
        if form.microphone.enabled {
            sound.push(style::setting(
                "Microphone",
                "",
                self.microphone_picker(),
                wide,
            ));
            let volume = form.microphone_volume.parse::<u8>().unwrap_or(100).min(100);
            sound.push(style::setting(
                "Microphone volume",
                "Changes the recording only.",
                row![
                    style::slide(0..=100, volume, |volume: u8| {
                        Message::Field(Field::MicrophoneVolume, volume.to_string())
                    }),
                    style::note(format!("{volume}%")).width(38),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                wide,
            ));
            sound.push(style::switch(
                "Start with the microphone muted",
                "You can unmute it on Overview at any time.",
                form.microphone.muted,
                Message::MicrophoneMute,
            ));
        }
        if form.audio && form.microphone.enabled {
            sound.push(style::setting(
                "Sound tracks",
                "Separate tracks let you change each volume later in Studio.",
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
            ));
        }

        let mut page = column![
            style::title("Recording"),
            style::group("Replay", replay),
            style::group("Sound", sound),
        ]
        .spacing(28);
        page = page.push(
            iced::widget::button(
                row![
                    style::section("Advanced").width(Length::Fill),
                    style::icon(
                        if self.advanced {
                            style::DOWN
                        } else {
                            style::RIGHT
                        },
                        style::ICON,
                        style::muted
                    ),
                ]
                .align_y(Alignment::Center),
            )
            .padding([6, 0])
            .style(style::plain)
            .on_press(Message::Advanced(!self.advanced)),
        );
        if self.advanced {
            let video = [
                style::setting(
                    "Record with",
                    "Automatic uses your graphics card when it can, which costs games the least.",
                    style::select(
                        ENCODERS,
                        ENCODERS
                            .iter()
                            .find(|encoder| encoder.0 == form.encoder)
                            .copied(),
                        |encoder: Encoder| Message::Field(Field::Encoder, encoder.0.into()),
                    )
                    .width(Length::Fill),
                    wide,
                ),
                style::setting(
                    "Resolution",
                    "A smaller picture makes smaller files.",
                    choice(
                        RESOLUTIONS,
                        &form.resolution,
                        |size| {
                            if size.eq_ignore_ascii_case("source") {
                                "Same as the screen".into()
                            } else {
                                size.replace('x', " × ")
                            }
                        },
                        Field::Resolution,
                    ),
                    wide,
                ),
                style::setting(
                    "Custom resolution",
                    "Width and height, such as 1600x900, or Source.",
                    self.field("Source", &form.resolution, Field::Resolution),
                    wide,
                ),
                style::setting(
                    "Exact replay length",
                    "2 to 600 seconds.",
                    self.field("Seconds", &form.duration, Field::Duration),
                    wide,
                ),
                style::setting(
                    "Exact frame rate",
                    "1 to 120 frames per second.",
                    self.field("Frames per second", &form.fps, Field::Fps),
                    wide,
                ),
                style::setting(
                    "Bitrate",
                    "500 to 100000 kbps. The quality choices above set 3000, 6000 and 12000.",
                    self.field("kbps", &form.bitrate, Field::Bitrate),
                    wide,
                ),
            ];
            page = page.push(style::group("", video));
        }
        page.into()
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

    /// Which sounds are recorded, once desktop sound is on.
    #[cfg(windows)]
    fn sound_source(&self, wide: bool) -> Vec<Element<'_, Message>> {
        vec![style::setting(
            "Speakers or headphones",
            "Lith records what this device plays.",
            devices(
                &self.audio_devices,
                |device| device.id == self.form.audio_source,
                |device| Message::Field(Field::AudioSource, device.id),
                Message::RefreshAudio,
            ),
            wide,
        )]
    }

    /// Which sounds are recorded, once desktop sound is on.
    #[cfg(unix)]
    fn sound_source(&self, wide: bool) -> Vec<Element<'_, Message>> {
        use crate::recorder::LinuxAudioMode;
        let form = &self.form;
        let selected_only = form.linux_audio_mode == LinuxAudioMode::SelectedApplications;
        let mode = style::setting(
            "Which sounds",
            "Choose apps to keep music or voice chat out of your clips.",
            style::segments(
                [("Everything", false), ("Chosen apps", true)],
                &selected_only,
                |selected| {
                    Message::LinuxAudioMode(
                        if selected {
                            "Selected applications"
                        } else {
                            "Monitor"
                        }
                        .into(),
                    )
                },
            ),
            wide,
        );
        if !selected_only {
            let mut items = vec![mode];
            if self.advanced {
                items.push(style::setting(
                    "Sound source",
                    "@DEFAULT_MONITOR@ follows your current speakers. PulseAudio source names work too.",
                    self.field("PulseAudio source", &form.audio_source, Field::AudioSource),
                    wide,
                ));
            }
            return items;
        }

        let mut list = column![].spacing(10);
        match &self.audio_applications {
            Some(Ok(applications)) => {
                if applications.is_empty() {
                    list = list.push(style::note(
                        "Start the app you want and let it play something, then look again.",
                    ));
                }
                for application in applications {
                    if application.stable {
                        let id = application.id.clone();
                        list = list.push(
                            style::check(
                                form.selected_audio_applications.contains(&id),
                                application.name.clone(),
                            )
                            .on_toggle(move |included| {
                                Message::AudioApplication(id.clone(), included)
                            }),
                        );
                    } else {
                        list = list.push(style::note(format!(
                            "{} cannot be recognized again, so it cannot be chosen",
                            application.name
                        )));
                    }
                }
            }
            Some(Err(error)) => {
                list = list.push(style::note(format!("Could not list apps: {error}")));
            }
            None => list = list.push(style::note("Looking for apps that play sound…")),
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
                _ => format!("{id}, not playing now"),
            };
            list = list.push(
                row![
                    style::note(label).width(Length::Fill),
                    style::text_link("Remove").on_press(Message::ClearAudioApplication(id.clone())),
                ]
                .spacing(8),
            );
        }
        list = list.push(
            style::action("Look again", style::secondary).on_press(Message::RefreshApplications),
        );
        vec![
            mode,
            style::setting(
                "Apps to record",
                if form.selected_audio_applications.is_empty() {
                    "Choose at least one app, or clips will have no desktop sound."
                } else {
                    "Only these apps are recorded."
                },
                container(list).width(Length::Fill),
                wide,
            ),
        ]
    }

    pub(super) fn settings_view(&self) -> Element<'_, Message> {
        let form = &self.form;
        let wide = self.wide();
        let clips = [
            style::setting(
                "Clip folder",
                "Replays and exports are saved here.",
                self.folder_field(),
                wide,
            ),
            style::setting(
                "File names start with",
                "Letters, digits, hyphens or underscores.",
                self.field("lith", &form.prefix, Field::Prefix),
                wide,
            ),
            style::setting(
                "Sizes for smaller copies",
                "In MB, separated by commas.",
                self.field("8, 10, 25", &form.export_presets, Field::ExportPresets),
                wide,
            ),
        ];

        let mut shortcuts = vec![
            style::setting(
                "Save a replay from anywhere",
                if cfg!(windows) || self.shown.shortcut_hint.is_empty() {
                    if cfg!(windows) {
                        "Works while instant replay is on.".into()
                    } else {
                        "Your desktop may ask you to confirm it when instant replay turns on."
                            .to_owned()
                    }
                } else {
                    format!("Your desktop assigned {}.", self.shown.shortcut_hint)
                },
                self.field("Ctrl+Shift+F9", &form.shortcut, Field::Shortcut),
                wide,
            ),
            style::fact(
                "Inside Lith",
                "Ctrl+1 to Ctrl+6 change pages. Ctrl+R turns instant replay on or off on Overview. Ctrl+S saves a replay, or your changes on this page.",
            ),
        ];
        if cfg!(unix) {
            shortcuts.push(style::setting(
                "Shortcut does not work?",
                "Add one in your desktop's keyboard settings that runs this command.",
                row![
                    text("lith-client save").size(style::SMALL),
                    style::action("Copy", style::secondary).on_press(Message::CopyCommand),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                wide,
            ));
        }

        let behavior = form.behavior;
        let with = move |change: fn(&mut Behavior, bool)| {
            move |on| {
                let mut behavior = behavior;
                change(&mut behavior, on);
                Message::Behavior(behavior)
            }
        };
        let mut startup = Vec::new();
        if cfg!(target_os = "linux") {
            startup.push(style::switch(
                "Open Lith at login",
                "It starts in the tray, without a window.",
                behavior.start_at_login,
                with(|behavior, on| behavior.start_at_login = on),
            ));
        }
        startup.push(style::switch(
            "Turn on instant replay when Lith opens",
            "",
            behavior.start_buffer,
            with(|behavior, on| behavior.start_buffer = on),
        ));
        startup.push(style::switch(
            "Play a sound when a replay is saved",
            "It can be heard in recordings of desktop sound.",
            behavior.sound,
            with(|behavior, on| behavior.sound = on),
        ));
        if cfg!(target_os = "linux") {
            startup.push(style::switch(
                "Show a notification when a replay is saved",
                "",
                behavior.notify,
                with(|behavior, on| behavior.notify = on),
            ));
        }

        let appearance = [
            style::setting(
                "Theme",
                "",
                style::segments(
                    ["System", "Dark", "Light"].map(|mode| (mode, mode.to_owned())),
                    &form.mode,
                    Message::Mode,
                ),
                wide,
            ),
            style::setting(
                "Accent color",
                "",
                style::segments(
                    ["Lavender", "Blue", "Teal"].map(|accent| (accent, accent.to_owned())),
                    &form.accent,
                    Message::Accent,
                ),
                wide,
            ),
            style::switch(
                "Reduce motion",
                "Keeps the recording light steady instead of blinking.",
                form.reduce_motion,
                Message::ReduceMotion,
            ),
        ];
        column![
            style::title("Settings"),
            style::group("Clips", clips),
            style::group("Shortcuts", shortcuts),
            style::group("Startup and alerts", startup),
            style::group("Appearance", appearance),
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
