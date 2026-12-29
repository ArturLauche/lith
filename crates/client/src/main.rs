#[cfg(any(windows, test))]
mod hotkey;
#[cfg(windows)]
use hotkey::shortcut_task;
mod desktop;
mod encoder;
mod game_detection;
mod platform;
mod recorder;
mod smart_export;
mod studio;
#[cfg(target_os = "linux")]
mod tray;
mod ui;

#[cfg(unix)]
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
#[cfg(unix)]
use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
#[cfg(unix)]
use ashpd::desktop::{PersistMode, Session, SessionPortal};
use desktop::Behavior;
#[cfg(unix)]
use futures_util::StreamExt;
use recorder::session::Recording;
use recorder::{FfmpegRecorder, MicrophoneMuteStatus, Settings};
use std::collections::VecDeque;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

#[derive(Default, Clone)]
pub struct Status {
    pub state: String,
    pub notice: String,
    /// Whether the notice reports a problem rather than routine progress.
    pub warning: bool,
    pub available_seconds: f64,
    pub buffer_bytes: u64,
    pub target_seconds: u32,
    pub encoder: String,
    pub audio: String,
    pub microphone_mute: MicrophoneMuteStatus,
    pub shortcut: String,
    pub shortcut_hint: String,
    pub exporting: bool,
    pub export_revision: u64,
    /// Length of the continuous recording in progress.
    pub recording_seconds: Option<u64>,
    pub last_export: Option<PathBuf>,
    /// Negotiated capture size and pixel format; empty until capture starts.
    pub source: String,
    pub target_fps: u32,
    pub frames_written: u64,
    /// Captured frames discarded because the encoder was busy.
    pub frames_dropped: u64,
    /// Output slots skipped after an encoder stall longer than two seconds.
    pub frames_skipped: u64,
    /// Free bytes on the filesystem that holds the replay buffer.
    pub storage_free: Option<u64>,
    /// Recent notices as Unix seconds and text, oldest first.
    pub log: VecDeque<(u64, String)>,
    /// Whether a tray icon can bring the window back.
    pub tray: bool,
    /// When the desktop's tray went away; it often returns within seconds.
    pub tray_lost: Option<std::time::Instant>,
    /// Set after Quit, while recordings are being finished.
    pub closing: bool,
    /// Asks from the tray or a second launch, waiting for the interface.
    pub requests: Vec<Request>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Bring the window to the front.
    Show,
    /// Open the window only if it is hidden.
    Reveal,
    Start,
    Quit,
}

const LOG_LIMIT: usize = 100;

impl Status {
    /// Show a notice and keep it in the bounded log.
    fn note(&mut self, message: impl Into<String>) {
        self.notice = message.into();
        self.warning = false;
        if self.log.len() == LOG_LIMIT {
            self.log.pop_front();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs());
        self.log.push_back((now, self.notice.clone()));
    }

    /// Show a notice about a problem.
    fn warn(&mut self, message: impl Into<String>) {
        self.note(message);
        self.warning = true;
    }
}

pub enum Command {
    Start(Settings),
    Stop,
    SetMicrophoneMute(bool),
    SetPreferences {
        auto_game_detection: bool,
        behavior: Behavior,
    },
    /// Start or finish a continuous recording of the running buffer.
    SetRecording(bool),
    /// Ask which screen to capture on the next start.
    #[cfg(unix)]
    ForgetScreen,
    Save(Option<oneshot::Sender<Result<PathBuf, String>>>),
    Shutdown,
}

fn main() -> iced::Result {
    let background =
        cfg!(target_os = "linux") && std::env::args().nth(1).as_deref() == Some("--background");
    #[cfg(unix)]
    if !background && std::env::args().nth(1).is_some() {
        let result = match std::env::args().nth(1).as_deref() {
            Some("save") => ask_running(b"save\n"),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "usage: lith-client [save | --background]",
            )),
        };
        match result {
            Ok(message) => println!("{message}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some() {
        eprintln!("Windows replay is controlled from the Lith window");
        std::process::exit(1);
    }
    // One copy runs at a time; opening Lith again brings its window back.
    #[cfg(unix)]
    let Some(lock) = claim_instance() else {
        return Ok(());
    };
    let (sender, receiver) = mpsc::unbounded_channel();
    let status = Arc::new(Mutex::new(Status {
        state: "Stopped".into(),
        shortcut: shortcut_status().into(),
        ..Status::default()
    }));
    let backend_status = status.clone();
    let backend_sender = sender.clone();
    let backend = std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("Tokio runtime");
        if let Err(e) = runtime.block_on(run_backend(
            receiver,
            backend_sender,
            backend_status.clone(),
            background,
        )) {
            backend_status.lock().unwrap().warn(e.to_string());
        }
        // Held until every recording is finished, so a new copy cannot start before that.
        #[cfg(unix)]
        drop(lock);
    });
    let result = ui::run(sender.clone(), status, background);
    let _ = sender.send(Command::Shutdown);
    drop(sender);
    let _ = backend.join();
    result
}

/// Take the lock that only one copy of Lith holds, or show the copy that has it.
#[cfg(unix)]
fn claim_instance() -> Option<Option<std::fs::File>> {
    let open = || {
        let path = recorder::socket_path()?.with_extension("lock");
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
    };
    // Without a runtime directory there is no lock to share, but recording can still work.
    let Ok(lock) = open() else {
        return Some(None);
    };
    // The other copy may be starting, or finishing a recording after Quit.
    for attempt in 0..20 {
        if lock.try_lock().is_ok() {
            return Some(Some(lock));
        }
        if ask_running(b"show\n").is_ok() {
            return None;
        }
        if attempt < 19 {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    eprintln!("Lith is still finishing a recording. Open it again in a moment.");
    if let Ok(runtime) = tokio::runtime::Runtime::new() {
        runtime.block_on(desktop::notify(
            "Lith is still closing",
            "It is finishing a recording. Open it again in a moment.",
        ));
    }
    None
}

#[cfg(unix)]
fn ask_running(request: &[u8; 5]) -> io::Result<String> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let path = recorder::socket_path()?;
        if !path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Lith is not running",
            ));
        }
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        stream.write_all(request).await?;
        let mut response = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(if request == b"save\n" { 70 } else { 3 }),
            stream.read_to_string(&mut response),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "clip request timed out"))??;
        if let Some(message) = response.strip_prefix("OK ") {
            Ok(message.trim().to_string())
        } else {
            Err(io::Error::other(response.trim().to_string()))
        }
    })
}

#[cfg(unix)]
async fn socket_server(
    sender: mpsc::UnboundedSender<Command>,
    mut stop: oneshot::Receiver<()>,
    status: Arc<Mutex<Status>>,
) -> io::Result<()> {
    let path = recorder::socket_path()?;
    if path.exists() {
        match tokio::net::UnixStream::connect(&path).await {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "Lith is already running",
                ));
            }
            Err(e)
                if e.kind() == io::ErrorKind::ConnectionRefused
                    && std::fs::symlink_metadata(&path)?.file_type().is_socket() =>
            {
                std::fs::remove_file(&path)?;
            }
            Err(e) => return Err(e),
        }
    }
    let listener = tokio::net::UnixListener::bind(&path)?;
    struct SocketGuard(PathBuf);
    impl Drop for SocketGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _guard = SocketGuard(path.clone());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    let mut clients = tokio::task::JoinSet::new();
    loop {
        let (mut stream, _) = tokio::select! {
            _ = &mut stop => break,
            _ = clients.join_next(), if !clients.is_empty() => continue,
            connection = listener.accept(), if clients.len() < 8 => connection?,
        };
        let sender = sender.clone();
        let status = status.clone();
        clients.spawn(async move {
            let mut request = [0; 5];
            let response = match tokio::time::timeout(
                std::time::Duration::from_secs(2),
                stream.read_exact(&mut request),
            )
            .await
            {
                Ok(Ok(_)) if &request == b"save\n" => {
                    let (reply, result) = oneshot::channel();
                    if sender.send(Command::Save(Some(reply))).is_err() {
                        "ERR Lith is shutting down\n".to_string()
                    } else {
                        match result.await {
                            Ok(Ok(path)) => format!("OK {}\n", path.display()),
                            Ok(Err(e)) => format!("ERR {e}\n"),
                            Err(_) => "ERR export cancelled\n".into(),
                        }
                    }
                }
                Ok(Ok(_)) if &request == b"show\n" => {
                    let mut status = status.lock().unwrap();
                    if status.closing {
                        "ERR Lith is closing\n".into()
                    } else {
                        status.requests.push(Request::Show);
                        "OK shown\n".into()
                    }
                }
                _ => "ERR unknown command\n".into(),
            };
            let _ = stream.write_all(response.as_bytes()).await;
        });
    }
    while clients.join_next().await.is_some() {}
    Ok(())
}

#[cfg(unix)]
async fn close_session<T: SessionPortal>(session: Session<'_, T>) {
    let _ = tokio::time::timeout(Duration::from_secs(2), session.close()).await;
}

#[cfg(unix)]
async fn shortcut_task(
    sender: mpsc::UnboundedSender<Command>,
    trigger: String,
    mut stop: oneshot::Receiver<()>,
    status: Arc<Mutex<Status>>,
) -> Result<(), String> {
    let (shortcuts, session) = tokio::select! {
        _ = &mut stop => return Ok(()),
        result = async {
            let shortcuts = GlobalShortcuts::new().await?;
            let session = shortcuts.create_session().await?;
            Ok::<_, ashpd::Error>((shortcuts, session))
        } => result.map_err(|e| e.to_string())?,
    };
    let result = tokio::select! {
        _ = &mut stop => Ok(()),
        result = async {
            let mut stream = shortcuts.receive_activated().await.map_err(|e| e.to_string())?;
            let request = shortcuts.bind_shortcuts(
                &session,
                &[NewShortcut::new("save_clip", "Save Lith Replay Clip").preferred_trigger(trigger.as_str())],
                None,
            ).await.map_err(|e| e.to_string())?;
            let response = request.response().map_err(|e| e.to_string())?;
            let binding = response.shortcuts().iter().find(|shortcut| shortcut.id() == "save_clip")
                .ok_or("The desktop did not assign a shortcut")?;
            {
                let mut status = status.lock().unwrap();
                status.shortcut = "Portal shortcut assigned at start".into();
                status.shortcut_hint = binding.trigger_description().into();
            }
            while let Some(event) = stream.next().await {
                if event.shortcut_id() == "save_clip" {
                    let _ = sender.send(Command::Save(None));
                }
            }
            Err("portal stopped sending shortcut events".into())
        } => result,
    };
    close_session(session).await;
    result
}

#[cfg(windows)]
type CaptureSession = ((), FfmpegRecorder);
#[cfg(unix)]
type CaptureSession = (Session<'static, Screencast<'static>>, FfmpegRecorder);
type CaptureResult = Result<Option<CaptureSession>, String>;
type PortalTask = (oneshot::Sender<()>, tokio::task::JoinHandle<()>);

async fn stop_portal(task: Option<PortalTask>) {
    if let Some((cancel, task)) = task {
        drop(cancel);
        let _ = task.await;
    }
}

async fn cancel_start(cancel: oneshot::Sender<()>, task: tokio::task::JoinHandle<CaptureResult>) {
    let _ = cancel.send(());
    if let Ok(Ok(Some((_session, recorder)))) = task.await {
        #[cfg(unix)]
        close_session(_session).await;
        let _ = tokio::task::spawn_blocking(move || drop(recorder)).await;
    }
}

/// The portal's token for the last approved screen, so later starts need no prompt.
#[cfg(unix)]
fn screen_token_path() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .map(|state| state.join("lith").join("screen-token"))
}

#[cfg(unix)]
fn store_screen_token(token: &str) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = screen_token_path().ok_or_else(|| io::Error::other("no state directory"))?;
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("no state directory"))?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".screen-token-{}", std::process::id()));
    let _ = std::fs::remove_file(&temporary);
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .and_then(|mut file| file.write_all(token.as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

#[cfg(unix)]
async fn start_capture(settings: Settings, mut stop: oneshot::Receiver<()>) -> CaptureResult {
    settings.validate().map_err(|e| e.to_string())?;
    let (screencast, session) = tokio::select! {
        _ = &mut stop => return Ok(None),
        result = async {
            let screencast = Screencast::new().await?;
            let session = screencast.create_session().await?;
            Ok::<_, ashpd::Error>((screencast, session))
        } => result.map_err(|e| e.to_string())?,
    };
    let result = tokio::select! {
        _ = &mut stop => Ok(None),
        result = async {
            let token = screen_token_path().and_then(|path| std::fs::read_to_string(path).ok());
            screencast.select_sources(&session, CursorMode::Embedded, SourceType::Monitor.into(), false, token.as_deref(), PersistMode::ExplicitlyRevoked).await.map_err(|e| e.to_string())?.response().map_err(|e| e.to_string())?;
            let response = screencast.start(&session, None).await.map_err(|e| e.to_string())?.response().map_err(|e| format!("Screen capture denied or cancelled: {e}"))?;
            if let Some(Err(error)) = response.restore_token().map(store_screen_token) {
                eprintln!("Lith: screen choice was not saved: {error}");
            }
            let node = response.streams().first().ok_or("No screen was selected")?.pipe_wire_node_id();
            let fd = screencast.open_pipe_wire_remote(&session).await.map_err(|e| e.to_string())?;
            FfmpegRecorder::start(fd, node, settings).map(Some).map_err(|e| e.to_string())
        } => result,
    };
    match result {
        Ok(Some(recorder)) => Ok(Some((session, recorder))),
        result => {
            close_session(session).await;
            result.map(|_| None)
        }
    }
}

#[cfg(windows)]
async fn start_capture(settings: Settings, mut stop: oneshot::Receiver<()>) -> CaptureResult {
    let recorder = tokio::task::spawn_blocking(move || FfmpegRecorder::start(settings))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if stop.try_recv().is_ok() {
        let _ = tokio::task::spawn_blocking(move || drop(recorder)).await;
        return Ok(None);
    }
    Ok(Some(((), recorder)))
}

/// Join a continuous recording in the background. The recorder's segments stay until then.
fn finish_recording(
    recording: Recording,
    recorder: Option<Arc<Mutex<FfmpegRecorder>>>,
    earlier: Option<tokio::task::JoinHandle<()>>,
    status: Arc<Mutex<Status>>,
) -> tokio::task::JoinHandle<()> {
    recording.request_stop();
    {
        let mut status = status.lock().unwrap();
        status.recording_seconds = None;
        status.note("Finishing recording…");
    }
    let finish = move || {
        let result = recording.finish();
        drop(recorder);
        let mut status = status.lock().unwrap();
        match result {
            Ok(clips) => {
                let names = clips
                    .iter()
                    .map(|clip| clip.display().to_string())
                    .collect::<Vec<_>>();
                status.note(format!("Saved {}", names.join(", ")));
                status.last_export = clips.last().cloned();
                status.export_revision = status.export_revision.wrapping_add(1);
            }
            Err(error) => status.warn(format!("Recording failed: {error}")),
        }
    };
    tokio::spawn(async move {
        if let Some(earlier) = earlier {
            let _ = earlier.await;
        }
        let _ = tokio::task::spawn_blocking(finish).await;
    })
}

/// Join recordings that a crashed Lith left in the clip folder.
fn recover_recordings(settings: &Settings, status: Arc<Mutex<Status>>) {
    let (output, prefix) = (settings.output.clone(), settings.filename_prefix.clone());
    tokio::task::spawn_blocking(move || {
        for result in recorder::session::recover(&output, &prefix) {
            let mut status = status.lock().unwrap();
            match result {
                Ok((clip, damaged)) => {
                    match damaged {
                        None => status.note(format!("Recovered {}", clip.display())),
                        Some(folder) => status.warn(format!(
                            "Recovered {} up to a damaged part. The remaining footage is in {}",
                            clip.display(),
                            folder.display()
                        )),
                    }
                    status.export_revision = status.export_revision.wrapping_add(1);
                }
                Err(error) => status.warn(format!("Could not recover a recording: {error}")),
            }
        }
    });
}

fn shortcut_status() -> &'static str {
    if cfg!(windows) {
        "Global binding checked when recording starts"
    } else {
        "Checked when recording starts"
    }
}

/// Say once where Lith went when its window first closes.
async fn explain_hiding() {
    #[cfg(unix)]
    if let Some(marker) = screen_token_path().map(|path| path.with_file_name("tray-explained")) {
        let _ = marker.parent().map(std::fs::create_dir_all);
        if OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
            .is_ok()
        {
            desktop::notify(
                "Lith is still running",
                "Click its tray icon to open it, or right-click to quit.",
            )
            .await;
        }
    }
}

/// Show the tray icon, waiting for a desktop that is still starting.
#[cfg(target_os = "linux")]
async fn start_tray(
    sender: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<Status>>,
    background: bool,
) -> Option<ksni::Handle<tray::Tray>> {
    use ksni::TrayMethods;
    for _ in 0..15 {
        let tray = tray::Tray {
            view: tray::View::from(&*status.lock().unwrap()),
            status: status.clone(),
            sender: sender.clone(),
        };
        if let Ok(handle) = tray.spawn().await {
            status.lock().unwrap().tray = true;
            return Some(handle);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if background {
        // Without a tray icon the window is the only way to reach Lith.
        status.lock().unwrap().requests.push(Request::Reveal);
    }
    None
}

async fn run_backend(
    mut receiver: mpsc::UnboundedReceiver<Command>,
    sender: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<Status>>,
    background: bool,
) -> io::Result<()> {
    #[cfg(unix)]
    let (socket_stop, socket_task) = {
        let socket_sender = sender.clone();
        let socket_status = status.clone();
        let (socket_stop, socket_cancel) = oneshot::channel();
        let socket_task = tokio::spawn(async move {
            if let Err(e) = socket_server(socket_sender, socket_cancel, socket_status.clone()).await
            {
                socket_status
                    .lock()
                    .unwrap()
                    .warn(format!("Clip command unavailable: {e}"));
            }
        });
        (socket_stop, socket_task)
    };
    let mut recorder: Option<Arc<Mutex<FfmpegRecorder>>> = None;
    let mut recording: Option<Recording> = None;
    let mut finishing: Option<tokio::task::JoinHandle<()>> = None;
    let mut auto_game_detection = false;
    let mut behavior = Behavior::default();
    let mut failed = false;
    #[cfg(unix)]
    let mut screencast_session = None;
    let mut shortcut = None;
    let mut starting: Option<(
        oneshot::Sender<()>,
        tokio::task::JoinHandle<CaptureResult>,
        String,
    )> = None;
    let mut export: Option<tokio::task::JoinHandle<()>> = None;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
    #[cfg(unix)]
    {
        match tokio::time::timeout(
            Duration::from_secs(2),
            ashpd::register_host_app("org.lith.Client".try_into().expect("valid app ID")),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("Lith: desktop portal app registration unavailable: {e}"),
            Err(_) => eprintln!("Lith: desktop portal app registration timed out"),
        }
        let portal_status = status.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout(Duration::from_secs(2), GlobalShortcuts::new()).await;
            let mut status = portal_status.lock().unwrap();
            if status.state == "Stopped" && status.shortcut == "Checked when recording starts" {
                status.shortcut = match result {
                    Ok(Ok(_)) => "Portal available · binds when recording starts".into(),
                    Ok(Err(_)) => "Portal unavailable · use the CLI fallback".into(),
                    Err(_) => "Portal check timed out · use the CLI fallback".into(),
                };
            }
        });
    }
    #[cfg(target_os = "linux")]
    let mut tray_task = Some(tokio::spawn(start_tray(
        sender.clone(),
        status.clone(),
        background,
    )));
    #[cfg(not(target_os = "linux"))]
    let _ = background;
    #[cfg(target_os = "linux")]
    let mut tray: Option<ksni::Handle<tray::Tray>> = None;
    #[cfg(target_os = "linux")]
    let mut tray_view = tray::View::default();
    loop {
        tokio::select! {
                    command = receiver.recv() => match command {
                        Some(Command::Start(settings)) => {
                            if recorder.is_some() || starting.is_some() { continue; }
                            failed = false;
                            {
                                let mut status = status.lock().unwrap();
                                status.state = if cfg!(windows) { "Starting Windows capture…" } else { "Requesting screen capture permission…" }.into();
                                status.notice.clear();
                                status.available_seconds = 0.0;
                                status.buffer_bytes = 0;
                                status.target_seconds = settings.duration;
                                status.target_fps = settings.fps;
                                status.source.clear();
                                (status.frames_written, status.frames_dropped, status.frames_skipped) = (0, 0, 0);
                                status.encoder.clear();
                                status.audio.clear();
                                status.microphone_mute = MicrophoneMuteStatus::Unavailable;
                            }
                            recover_recordings(&settings, status.clone());
                            let trigger = settings.shortcut.clone();
                            let (cancel, stop) = oneshot::channel();
                            starting = Some((cancel, tokio::spawn(start_capture(settings, stop)), trigger));
                        }
                        Some(Command::Stop) => {
                            status.lock().unwrap().microphone_mute = MicrophoneMuteStatus::Unavailable;
                            if let Some((cancel, task, _)) = starting.take() {
                                cancel_start(cancel, task).await;
                            }
                                    stop_portal(shortcut.take()).await;
                            #[cfg(unix)]
        stop_portal(screencast_session.take()).await;
                            if let Some(rec) = recorder.take() {
                                let halted = rec.clone();
                                let _ = tokio::task::spawn_blocking(move || halted.lock().unwrap().halt()).await;
                                if let Some(recording) = recording.take() {
                                    finishing = Some(finish_recording(recording, Some(rec), finishing.take(), status.clone()));
                                } else {
                                    // An earlier recording may still be collecting from this buffer.
                                    let earlier = finishing.take();
                                    finishing = Some(tokio::spawn(async move {
                                        if let Some(earlier) = earlier { let _ = earlier.await; }
                                        let _ = tokio::task::spawn_blocking(move || drop(rec)).await;
                                    }));
                                }
                            }
                            failed = false;
                            let mut status = status.lock().unwrap();
                            status.state = "Stopped".into();
                            status.available_seconds = 0.0;
                            status.buffer_bytes = 0;
                            status.target_seconds = 0;
                            status.encoder.clear();
                            status.audio.clear();
                            status.microphone_mute = MicrophoneMuteStatus::Unavailable;
                            status.shortcut = shortcut_status().into();
                            status.shortcut_hint.clear();
                        }
                        Some(Command::SetMicrophoneMute(muted)) => {
                            let result = recorder.as_ref().ok_or_else(|| "Recording has not started".to_owned())
                                .and_then(|rec| rec.lock().unwrap().request_microphone_mute(muted));
                            let mut state = status.lock().unwrap();
                            match result {
                                Ok(()) => {
                                    state.microphone_mute = MicrophoneMuteStatus::Pending(muted);
                                    if state.notice.starts_with("Microphone mute unavailable:") {
                                        state.notice.clear();
                                    }
                                }
                                Err(error) => {
                                    state.microphone_mute = MicrophoneMuteStatus::Unavailable;
                                    state.warn(format!("Microphone mute unavailable: {error}"));
                                }
                            }
                        }
                        Some(Command::SetRecording(true)) => {
                            if recording.is_none() {
                                let active = recorder.as_ref().filter(|_| !failed);
                                match active.map(|rec| rec.lock().unwrap().start_recording()) {
                                    Some(Ok(started)) => recording = Some(started),
                                    Some(Err(error)) => status.lock().unwrap().warn(format!("Could not start recording: {error}")),
                                    None => status.lock().unwrap().note("Turn on instant replay before recording"),
                                }
                            }
                        }
                        Some(Command::SetRecording(false)) => {
                            if let Some(recording) = recording.take() {
                                finishing = Some(finish_recording(recording, None, finishing.take(), status.clone()));
                            }
                        }
                        Some(Command::SetPreferences { auto_game_detection: detect, behavior: chosen }) => {
                            auto_game_detection = detect;
                            behavior = chosen;
                        }
                        #[cfg(unix)]
                        Some(Command::ForgetScreen) => {
                            let result = screen_token_path().map_or(Ok(()), std::fs::remove_file);
                            status.lock().unwrap().note(match result {
                                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                                    format!("Could not forget the saved screen: {error}")
                                }
                                _ => "Lith will ask for a screen on the next start".into(),
                            });
                        }
                        Some(Command::Save(reply)) => {
                            if export.as_ref().is_some_and(|job| !job.is_finished()) {
                                status.lock().unwrap().note("Export already in progress");
                                tokio::spawn(behavior.report_save(Err("Another replay is still being saved.".into())));
                                if let Some(reply) = reply { let _ = reply.send(Err("export already in progress".into())); }
                            } else if let Some(rec) = recorder.as_ref().cloned() {
                                let status = status.clone();
                                let auto_game_detection = auto_game_detection;
                                status.lock().unwrap().exporting = true;
                                let pressed = std::time::Instant::now();
                                export = Some(tokio::spawn(async move {
                                    let snapshot = tokio::task::spawn_blocking(move || FfmpegRecorder::snapshot_at(&rec, pressed))
                                        .await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string()));
                                    let result = match snapshot {
                                        Ok(snapshot) => tokio::task::spawn_blocking(move || {
                                            let path = snapshot.save().map_err(|error| error.to_string())?;
                                            let classification_error = if auto_game_detection {
                                                let roots = game_detection::steam_library_roots();
                                                game_detection::detect_current_user(&roots)
                                                    .and_then(|game| game_detection::store_auto_category(&path, &game).err())
                                            } else {
                                                None
                                            };
                                            Ok::<_, String>((path, classification_error))
                                        })
                                            .await.map_err(|e| e.to_string()).and_then(|r| r.map_err(|e| e.to_string())),
                                        Err(e) => Err(e),
                                    };
                                    {
                                        let mut status = status.lock().unwrap();
                                        status.exporting = false;
                                        let notice = match &result {
                                            Ok((path, category_error)) => {
                                                status.last_export = Some(path.clone());
                                                status.export_revision = status.export_revision.wrapping_add(1);
                                                category_error.as_ref().map_or_else(
                                                    || format!("Saved {}", path.display()),
                                                    |error| format!("Saved {}; categorization failed: {error}", path.display()),
                                                )
                                            }
                                            Err(e) => format!("Export failed: {e}"),
                                        };
                                        if matches!(&result, Ok((_, None))) {
                                            status.note(notice);
                                        } else {
                                            status.warn(notice);
                                        }
                                    }
                                    let result = result.map(|(path, _)| path);
                                    let report = result.clone().map(|path| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
                                    if let Some(reply) = reply { let _ = reply.send(result); }
                                    // A slow notification must not delay the next save.
                                    tokio::spawn(behavior.report_save(report));
                                }));
                            } else {
                                status.lock().unwrap().note("Instant replay is off, so nothing was saved");
                                tokio::spawn(behavior.report_save(Err("Instant replay is off.".into())));
                                if let Some(reply) = reply { let _ = reply.send(Err("instant replay is off".into())); }
                            }
                        }
                        Some(Command::Shutdown) | None => {
                            status.lock().unwrap().closing = true;
                            break;
                        }
                    },
                    result = async { (&mut starting.as_mut().unwrap().1).await }, if starting.is_some() => {
                        let (_, _, _trigger) = starting.take().unwrap();
                        match result.map_err(|e| e.to_string()).and_then(|result| result) {
                            Ok(Some((_session, rec))) => {
                                #[cfg(unix)]
                                {
                                let session = _session;
                                let error = rec.error.clone();
                                let (cancel, stop) = oneshot::channel();
                                let task = tokio::spawn(async move {
                                    tokio::select! {
                                        _ = stop => {}
                                        result = async {
                                            let closed = session.receive_closed().await?;
                                            futures_util::pin_mut!(closed);
                                            let _ = closed.next().await;
                                            Ok::<_, ashpd::Error>(())
                                        } => {
                                            let message = match result {
                                                Ok(()) => "Screen sharing ended".into(),
                                                Err(e) => format!("Could not monitor screen sharing: {e}"),
                                            };
                                            *error.lock().unwrap() = Some(message);
                                        }
                                    }
                                    close_session(session).await;
                                });
                                screencast_session = Some((cancel, task));
                                }
                                recorder = Some(Arc::new(Mutex::new(rec)));
                                {
                                    let mut status = status.lock().unwrap();
                                    status.state = "Starting encoder…".into();
                                    status.shortcut = "Registering save shortcut…".into();
                                }
                                {
                                let (cancel, stop) = oneshot::channel();
                                let shortcut_sender = sender.clone();
                                let shortcut_status = status.clone();
                                let task = tokio::spawn(async move {
                                    if let Err(e) = shortcut_task(shortcut_sender, _trigger, stop, shortcut_status.clone()).await {
                                        let mut status = shortcut_status.lock().unwrap();
                                        status.shortcut = format!("Global shortcut unavailable: {e}");
                                        status.shortcut_hint.clear();
                                    }
                                });
                                shortcut = Some((cancel, task));
                                }
                            }
                            Ok(None) => status.lock().unwrap().state = "Stopped".into(),
                            Err(e) => {
                                if behavior.notify {
                                    let message = e.clone();
                                    tokio::spawn(async move { desktop::notify("Instant replay did not start", &message).await });
                                }
                                let mut state = status.lock().unwrap();
                                state.state = "Stopped".into();
                                state.warn(e);
                            }
                        }
                    }
                    _ = tick.tick() => {
                        // A full disk or a failed recorder ends the recording by itself.
                        if let Some(ended) = recording.take_if(|recording| recording.is_finished()) {
                            finishing = Some(finish_recording(ended, None, finishing.take(), status.clone()));
                        }
                        status.lock().unwrap().recording_seconds =
                            recording.as_ref().map(|recording| recording.started.elapsed().as_secs());
                        let error = recorder.as_ref().and_then(|rec| rec.try_lock().ok()?.error.lock().unwrap().take());
                        if let Some(error) = error {
                                    stop_portal(shortcut.take()).await;
                            #[cfg(unix)]
        stop_portal(screencast_session.take()).await;
                            if let Some(rec) = recorder.as_ref().cloned() {
                                let _ = tokio::task::spawn_blocking(move || rec.lock().unwrap().halt()).await;
                            }
                            failed = true;
                            if behavior.notify {
                                let message = error.clone();
                                tokio::spawn(async move { desktop::notify("Recording stopped", &message).await });
                            }
                            let mut state = status.lock().unwrap();
                            state.microphone_mute = MicrophoneMuteStatus::Unavailable;
                            state.warn(error);
                            state.state = "Recording failed".into();
                            state.shortcut = "Inactive after recording failure".into();
                            state.shortcut_hint.clear();
                        } else if let Some(rec) = recorder.as_ref().and_then(|rec| rec.try_lock().ok()) {
                            let report = rec.report();
                            let mut state = status.lock().unwrap();
                            (state.encoder, state.audio) = (report.encoder, report.audio);
                            state.microphone_mute = report.microphone_mute;
                            (state.available_seconds, state.buffer_bytes) = (report.available_seconds, report.bytes);
                            state.source = report.source;
                            state.frames_written = report.written;
                            state.frames_dropped = report.dropped;
                            state.frames_skipped = report.skipped;
                            state.storage_free = report.storage_free;
                            if let Some(warning) = rec.take_warning() {
                                state.warn(warning);
                            }
                            if !failed && rec.is_active() {
                                state.state = "Recording".into();
                            }
                        }
                        #[cfg(target_os = "linux")]
                        {
                            if let Some(task) = tray_task.take_if(|task| task.is_finished()) {
                                tray = task.await.ok().flatten();
                            }
                            let view = {
                                let mut status = status.lock().unwrap();
                                if status.tray_lost.is_some_and(|lost| lost.elapsed() > Duration::from_secs(10)) {
                                    status.tray_lost = None;
                                    status.tray = false;
                                    status.requests.push(Request::Reveal);
                                }
                                tray::View::from(&*status)
                            };
                            if let Some(tray) = &tray && view != tray_view {
                                tray_view = view.clone();
                                tray.update(|tray| tray.view = view).await;
                            }
                        }
                    }
                }
    }
    if let Some((cancel, task, _)) = starting.take() {
        cancel_start(cancel, task).await;
    }
    stop_portal(shortcut).await;
    #[cfg(unix)]
    stop_portal(screencast_session).await;
    if let Some(rec) = recorder.take() {
        let halted = rec.clone();
        let _ = tokio::task::spawn_blocking(move || halted.lock().unwrap().halt()).await;
        if let Some(finishing) = finishing.take() {
            let _ = finishing.await;
        }
        if let Some(recording) = recording.take() {
            let _ = finish_recording(recording, Some(rec), None, status.clone()).await;
        } else {
            let _ = tokio::task::spawn_blocking(move || drop(rec)).await;
        }
    }
    if let Some(finishing) = finishing {
        let _ = finishing.await;
    }
    drop(receiver);
    if let Some(export) = export {
        let _ = export.await;
    }
    #[cfg(unix)]
    drop(socket_stop);
    #[cfg(unix)]
    let _ = socket_task.await;
    Ok(())
}
