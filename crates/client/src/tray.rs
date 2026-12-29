//! The tray icon that keeps Lith reachable while its window is closed.
use crate::backend::Command;
use crate::status::{Board, Request, Status};
use ksni::menu::{MenuItem, StandardItem};
use std::sync::Arc;
use tokio::sync::mpsc;

/// The parts of the status that the tray shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    label: String,
    stopped: bool,
    failed: bool,
    live: bool,
    can_save: bool,
    recording: bool,
    problem: bool,
    microphone: bool,
}

impl From<&Status> for View {
    fn from(status: &Status) -> Self {
        let live = status.state == "Recording";
        let stopped = status.state == "Stopped";
        let failed = status.state == "Recording failed";
        let ready = status.available_seconds as u64;
        Self {
            label: if live {
                format!(
                    "Instant replay is on, {}:{:02} ready",
                    ready / 60,
                    ready % 60
                )
            } else if stopped {
                "Instant replay is off".into()
            } else {
                status.state.clone()
            },
            stopped,
            failed,
            live,
            can_save: status.available_seconds > 0.0 && !status.exporting,
            recording: status.recording_seconds.is_some(),
            problem: failed || status.warning,
            microphone: status.microphone,
        }
    }
}

pub struct Tray {
    pub view: View,
    pub board: Arc<Board>,
    pub sender: mpsc::UnboundedSender<Command>,
}

impl Tray {
    fn request(&self, request: Request) {
        self.board.lock().requests.push(request);
    }

    fn item(
        label: &str,
        enabled: bool,
        activate: impl Fn(&mut Self) + Send + 'static,
    ) -> MenuItem<Self> {
        StandardItem {
            label: label.into(),
            enabled,
            activate: Box::new(activate),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "org.lith.Client".into()
    }

    fn title(&self) -> String {
        "Lith".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 44].map(|size| icon(size, &self.view)).into()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Lith".into(),
            description: self.view.label.clone(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.request(Request::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let view = &self.view;
        let send = |command: fn() -> Command| {
            move |tray: &mut Self| {
                let _ = tray.sender.send(command());
            }
        };
        vec![
            Self::item(&view.label, false, |_| {}),
            MenuItem::Separator,
            Self::item("Open Lith", true, |tray| tray.request(Request::Show)),
            Self::item("Save replay", view.can_save, send(|| Command::Save(None))),
            if view.stopped {
                Self::item("Turn on instant replay", true, send(|| Command::Start))
            } else if view.failed {
                Self::item("Discard footage", true, send(|| Command::Stop))
            } else {
                Self::item("Turn off instant replay", true, send(|| Command::Stop))
            },
            if view.recording {
                Self::item(
                    "Stop recording",
                    true,
                    send(|| Command::SetRecording(false)),
                )
            } else {
                Self::item(
                    "Record everything",
                    view.live,
                    send(|| Command::SetRecording(true)),
                )
            },
            // The settings stay as they are, so say that this is not for good.
            if view.microphone {
                Self::item(
                    "Turn microphone off for now",
                    true,
                    send(|| Command::SetMicrophone(false)),
                )
            } else {
                Self::item(
                    "Turn microphone on for now",
                    true,
                    send(|| Command::SetMicrophone(true)),
                )
            },
            MenuItem::Separator,
            Self::item("Quit Lith", true, |tray| {
                if tray.board.lock().window_lost {
                    let _ = tray.sender.send(Command::Shutdown);
                } else {
                    tray.request(Request::Quit);
                }
            }),
        ]
    }

    fn watcher_online(&self) {
        let mut status = self.board.lock();
        status.tray = true;
        status.tray_lost = None;
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.board.lock().tray_lost = Some(std::time::Instant::now());
        true
    }
}

/// A ring when stopped, a ring with a dot while running and a full disc for a problem.
fn icon(size: i32, view: &View) -> ksni::Icon {
    let [red, green, blue] = if view.problem {
        [0xe5, 0x8a, 0x8a]
    } else if view.stopped {
        [0x92, 0x90, 0x98]
    } else {
        [0xc6, 0xb5, 0xed]
    };
    let scale = size as f32 / 22.0;
    let center = (size - 1) as f32 / 2.0;
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let radius = (x as f32 - center).hypot(y as f32 - center);
            let disc = |edge: f32| (edge * scale - radius + 0.5).clamp(0.0, 1.0);
            let alpha = if view.problem {
                disc(8.0)
            } else {
                let dot = if view.stopped { 0.0 } else { disc(4.0) };
                (disc(8.0) - disc(6.0)).max(dot)
            };
            data.extend([(alpha * 255.0) as u8, red, green, blue]);
        }
    }
    ksni::Icon {
        width: size,
        height: size,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;

    fn labels(status: Status) -> Vec<(String, bool)> {
        let (sender, _receiver) = mpsc::unbounded_channel();
        let tray = Tray {
            view: View::from(&status),
            board: Arc::new(Board::new(status)),
            sender,
        };
        tray.menu()
            .into_iter()
            .filter_map(|item| match item {
                MenuItem::Standard(item) => Some((item.label, item.enabled)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn menu_offers_only_what_the_recorder_can_do() {
        let stopped = labels(Status {
            state: "Stopped".into(),
            ..Status::default()
        });
        assert!(stopped.contains(&("Turn on instant replay".into(), true)));
        assert!(stopped.contains(&("Save replay".into(), false)));
        assert!(stopped.contains(&("Record everything".into(), false)));

        let live = labels(Status {
            state: "Recording".into(),
            available_seconds: 65.0,
            recording_seconds: Some(3),
            ..Status::default()
        });
        assert_eq!(live[0], ("Instant replay is on, 1:05 ready".into(), false));
        assert!(live.contains(&("Turn off instant replay".into(), true)));
        assert!(live.contains(&("Save replay".into(), true)));
        assert!(live.contains(&("Stop recording".into(), true)));
    }
}
