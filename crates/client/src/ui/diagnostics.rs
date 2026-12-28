use super::{App, Message, overview::Engine, style};
use crate::recorder::{BUFFER_BYTES, MicrophoneMuteStatus};
use iced::Element;
use iced::Length;
use iced::widget::{column, row, text};

type Section = (&'static str, Vec<(&'static str, String)>);

fn or_dash(value: &str) -> String {
    if value.is_empty() { "—" } else { value }.into()
}

/// Plain-text report without the user's home directory.
fn report(sections: &[Section], log: &[(u64, &str)], home: Option<&str>) -> String {
    let mut report = format!(
        "Lith {} · {} {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for (title, rows) in sections {
        report += &format!("\n{title}\n");
        for (label, value) in rows {
            report += &format!("  {label}: {value}\n");
        }
    }
    report += "\nRecent events (UTC)\n";
    for (time, message) in log {
        let day = time % 86400;
        report += &format!(
            "  {:02}:{:02}:{:02} {message}\n",
            day / 3600,
            day / 60 % 60,
            day % 60
        );
    }
    match home.filter(|home| home.len() > 1) {
        Some(home) => report.replace(home, "~"),
        None => report,
    }
}

impl App {
    fn diagnostic_sections(&self) -> [Section; 3] {
        let shown = &self.shown;
        let microphone = &self.prefs.settings.microphone;
        // Counters are meaningless until a capture has delivered something.
        let captured = shown.frames_written + shown.frames_dropped + shown.frames_skipped > 0;
        let frames = |count: u64| {
            if captured {
                count.to_string()
            } else {
                "—".into()
            }
        };
        [
            (
                "Capture",
                vec![
                    ("State", or_dash(&shown.state)),
                    ("Source", or_dash(&shown.source)),
                    (
                        "Target frame rate",
                        if shown.target_fps == 0 {
                            "—".into()
                        } else {
                            format!("{} FPS", shown.target_fps)
                        },
                    ),
                    ("Encoder", or_dash(&shown.encoder)),
                    (
                        "Continuous recording",
                        shown
                            .recording_seconds
                            .map_or("Off".into(), |seconds| style::clock(seconds as f64)),
                    ),
                    ("Frames written", frames(shown.frames_written)),
                    ("Dropped, encoder busy", frames(shown.frames_dropped)),
                    ("Skipped, encoder stalled", frames(shown.frames_skipped)),
                ],
            ),
            (
                "Replay buffer",
                vec![
                    (
                        "History",
                        if shown.target_seconds == 0 {
                            "—".into()
                        } else {
                            format!(
                                "{:.1} of {} seconds",
                                shown.available_seconds, shown.target_seconds
                            )
                        },
                    ),
                    (
                        "Buffer size",
                        format!(
                            "{} of {}",
                            style::size(shown.buffer_bytes),
                            style::size(BUFFER_BYTES)
                        ),
                    ),
                    (
                        "Free storage",
                        shown.storage_free.map_or("—".into(), style::size),
                    ),
                ],
            ),
            (
                "Inputs",
                vec![
                    ("Audio", or_dash(&shown.audio)),
                    (
                        "Microphone",
                        match shown.microphone_mute {
                            _ if !microphone.enabled => "Off",
                            MicrophoneMuteStatus::Confirmed(true) => "Muted",
                            MicrophoneMuteStatus::Confirmed(false) => "Live",
                            MicrophoneMuteStatus::Pending(true) => "Muting…",
                            MicrophoneMuteStatus::Pending(false) => "Unmuting…",
                            MicrophoneMuteStatus::Unavailable
                                if self.engine() != Engine::Stopped =>
                            {
                                "Unavailable"
                            }
                            MicrophoneMuteStatus::Unavailable if microphone.muted => {
                                "Muted on next start"
                            }
                            MicrophoneMuteStatus::Unavailable => "Live on next start",
                        }
                        .into(),
                    ),
                    ("Save shortcut", or_dash(&shown.shortcut_hint)),
                    ("Shortcut status", or_dash(&shown.shortcut)),
                ],
            ),
        ]
    }

    pub(super) fn diagnostics_report(&self) -> String {
        let log: Vec<_> = self
            .shown
            .log
            .iter()
            .rev()
            .map(|(time, message)| (*time, message.as_str()))
            .collect();
        let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok();
        report(&self.diagnostic_sections(), &log, home.as_deref())
    }

    pub(super) fn diagnostics_view(&self) -> Element<'_, Message> {
        let mut page = column![style::header(
            "Diagnostics",
            "What the recorder is doing right now.",
            style::action("Copy report", style::secondary).on_press(Message::CopyReport),
        )]
        .spacing(28);
        let label_width = if self.wide() { 220 } else { 160 };
        for (title, rows) in self.diagnostic_sections() {
            let mut list = column![style::section(title), style::line()].spacing(10);
            for (label, value) in rows {
                list = list.push(
                    row![
                        style::note(label).width(label_width),
                        text(value)
                            .size(style::SMALL)
                            .width(Length::Fill)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    ]
                    .spacing(16),
                );
            }
            page = page.push(list);
        }
        let mut log = column![style::section("Recent events"), style::line()].spacing(10);
        if self.shown.log.is_empty() {
            log = log.push(style::note("Nothing logged since Lith started."));
        }
        for (time, message) in self.shown.log.iter().rev() {
            log = log.push(
                row![
                    style::note(style::ago(*time)).width(80),
                    text(message)
                        .size(style::SMALL)
                        .width(Length::Fill)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(16),
            );
        }
        page.push(log).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_hides_the_home_directory() {
        let sections = [("Capture", vec![("State", "Stopped".into())])];
        let log = [(3_661, "Saved /home/someone/Videos/Lith/a.mp4")];
        let text = report(&sections, &log, Some("/home/someone"));
        assert!(text.contains("  State: Stopped\n"));
        assert!(text.contains("  01:01:01 Saved ~/Videos/Lith/a.mp4\n"));
        assert!(!text.contains("someone"));
        assert!(report(&sections, &log, Some("/")).contains("/home/someone/"));
    }
}
