mod clips;
mod diagnostics;
mod library;
mod overview;
mod preferences;
mod settings;
mod studio;
mod style;

use crate::desktop::Behavior;
use crate::recorder::{AudioTrackMode, Settings};
use crate::studio::creative::{BackgroundAudio, ImageOverlay, Overlay, TextOverlay};
use crate::{Command, Request, Status, smart_export, studio::Project};
use clips::GameFilter;
use iced::keyboard::{self, Key, key::Named};
use iced::widget::scrollable::{AbsoluteOffset, RelativeOffset};
use iced::widget::{column, container, image, row, space, text};
use iced::{Alignment, Element, Length, Size, Subscription, Task, theme, window};
use library::{Clip, Preview};
use preferences::Preferences;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

pub fn run(
    sender: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<Status>>,
    background: bool,
) -> iced::Result {
    // A daemon keeps running while its window is closed.
    iced::daemon(
        move || {
            let mut app = App::new(sender.clone(), status.clone());
            let window = if background {
                Task::none()
            } else {
                app.open_window()
            };
            (
                app,
                Task::batch([
                    window,
                    blocking(preferences::load, Message::Loaded),
                    iced::system::theme().map(Message::SystemTheme),
                ]),
            )
        },
        |app: &mut App, message| {
            let tab = app.tab;
            let task = app.update(message);
            if app.tab == tab {
                return task;
            }
            // Pages share one scrollable, so each has to be opened at its top.
            Task::batch([
                iced::widget::operation::snap_to("page", RelativeOffset::START),
                task,
            ])
        },
        App::view,
    )
    .subscription(App::subscription)
    .theme(|app: &App, _| app.prefs.theme(app.system_dark))
    .title("Lith")
    .settings(iced::Settings {
        default_text_size: style::BODY.into(),
        ..Default::default()
    })
    .run()
}

const WINDOW: Size = Size::new(1200.0, 760.0);
const SIDEBAR: f32 = 208.0;
/// Previews kept in memory, about 230 kB each.
const PREVIEW_LIMIT: usize = 200;

fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    message: impl FnOnce(Result<T, String>) -> Message + Send + 'static,
) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(work)
                .await
                .map_err(|e| e.to_string())?
        },
        message,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Clips,
    Games,
    Recording,
    Settings,
    Diagnostics,
    Studio,
}

#[derive(Debug, Clone, Copy)]
enum Field {
    Duration,
    Fps,
    Bitrate,
    Resolution,
    Output,
    Encoder,
    Shortcut,
    AudioSource,
    MicrophoneSource,
    MicrophoneVolume,
    Prefix,
    ExportPresets,
}

#[derive(Debug, Clone)]
struct Form {
    duration: String,
    fps: String,
    bitrate: String,
    resolution: String,
    output: String,
    encoder: String,
    shortcut: String,
    audio: bool,
    audio_source: String,
    #[cfg(target_os = "linux")]
    linux_audio_mode: crate::recorder::LinuxAudioMode,
    #[cfg(target_os = "linux")]
    selected_audio_applications: Vec<String>,
    microphone: crate::recorder::MicrophoneSettings,
    microphone_volume: String,
    audio_tracks: AudioTrackMode,
    prefix: String,
    export_presets: String,
    mode: String,
    accent: String,
    auto_game_detection: bool,
    behavior: Behavior,
}

impl From<&Preferences> for Form {
    fn from(prefs: &Preferences) -> Self {
        let s = &prefs.settings;
        Self {
            duration: s.duration.to_string(),
            fps: s.fps.to_string(),
            bitrate: s.bitrate.to_string(),
            resolution: s
                .width
                .zip(s.height)
                .map_or_else(|| "Source".into(), |(w, h)| format!("{w}x{h}")),
            output: s.output.display().to_string(),
            encoder: s.encoder.clone(),
            shortcut: s.shortcut.clone(),
            audio: s.audio,
            audio_source: s.audio_source.clone(),
            #[cfg(target_os = "linux")]
            linux_audio_mode: s.linux_audio_mode,
            #[cfg(target_os = "linux")]
            selected_audio_applications: s.selected_audio_applications.clone(),
            microphone: s.microphone.clone(),
            microphone_volume: s.microphone.volume.to_string(),
            audio_tracks: s.audio_tracks,
            prefix: s.filename_prefix.clone(),
            export_presets: prefs.export_presets.join(", "),
            mode: prefs.mode.clone(),
            accent: prefs.accent.clone(),
            auto_game_detection: prefs.auto_game_detection,
            behavior: prefs.behavior,
        }
    }
}

impl Form {
    fn preferences(&self) -> Result<Preferences, String> {
        let (width, height) = if self.resolution.eq_ignore_ascii_case("source") {
            (None, None)
        } else {
            let (w, h) = self
                .resolution
                .split_once('x')
                .ok_or("Use Source or WIDTHxHEIGHT")?;
            (
                Some(w.parse().map_err(|_| "Invalid width")?),
                Some(h.parse().map_err(|_| "Invalid height")?),
            )
        };
        let prefs = Preferences {
            auto_game_detection: self.auto_game_detection,
            behavior: self.behavior,
            settings: Settings {
                output: self.output.clone().into(),
                duration: self.duration.parse().map_err(|_| "Invalid duration")?,
                fps: self.fps.parse().map_err(|_| "Invalid FPS")?,
                bitrate: self.bitrate.parse().map_err(|_| "Invalid bitrate")?,
                width,
                height,
                encoder: self.encoder.clone(),
                shortcut: self.shortcut.clone(),
                audio: self.audio,
                audio_source: self.audio_source.clone(),
                #[cfg(target_os = "linux")]
                linux_audio_mode: self.linux_audio_mode,
                #[cfg(target_os = "linux")]
                selected_audio_applications: self.selected_audio_applications.clone(),
                microphone: crate::recorder::MicrophoneSettings {
                    volume: self
                        .microphone_volume
                        .parse()
                        .map_err(|_| "Microphone volume must be 0–100")?,
                    ..self.microphone.clone()
                },
                audio_tracks: self.audio_tracks,
                filename_prefix: self.prefix.clone(),
            },
            export_presets: self
                .export_presets
                .split(',')
                .map(|s| s.trim().to_owned())
                .collect(),
            mode: self.mode.clone(),
            accent: self.accent.clone(),
        };
        prefs.validate()?;
        Ok(prefs)
    }
}

#[derive(Debug, Clone)]
enum Message {
    Tick,
    Resized(Size),
    CloseRequested(window::Id),
    HideExplained,
    Key(keyboard::Event),
    Loaded(Result<Preferences, String>),
    SystemTheme(theme::Mode),
    Navigate(Tab),
    Start,
    Stop,
    Save,
    Field(Field, String),
    Audio(bool),
    Microphone(bool),
    MicrophoneMute(bool),
    AudioTracks(AudioTrackMode),
    #[cfg(windows)]
    RefreshAudio,
    #[cfg(windows)]
    AudioDevices(Result<Vec<crate::recorder::windows_audio::Device>, String>),
    #[cfg(windows)]
    RefreshMicrophones,
    #[cfg(windows)]
    MicrophoneDevices(Result<Vec<crate::recorder::windows_audio::Device>, String>),
    #[cfg(unix)]
    PulseMicrophones(Result<Vec<crate::recorder::AudioSource>, String>),
    #[cfg(unix)]
    RefreshPulseMicrophones,
    #[cfg(unix)]
    AudioApplications(Result<Vec<crate::recorder::app_audio::Application>, String>),
    #[cfg(unix)]
    RefreshApplications,
    #[cfg(target_os = "linux")]
    LinuxAudioMode(String),
    #[cfg(target_os = "linux")]
    AudioApplication(String, bool),
    #[cfg(target_os = "linux")]
    ClearAudioApplication(String),
    Mode(String),
    Accent(String),
    AutoGameDetection(bool),
    Behavior(Behavior),
    Apply,
    Applied(Result<Preferences, String>),
    Scanned(u64, Result<Vec<Clip>, String>),
    Previewed(u64, PathBuf, Result<Preview, String>),
    ThumbnailShown(PathBuf),
    ThumbnailHidden(PathBuf),
    Select(PathBuf),
    Deselect,
    Game(GameFilter),
    OpenGame(GameFilter),
    FavoritesOnly(bool),
    Favorite(bool),
    CopyReport,
    ContinuousRecording(bool),
    #[cfg(unix)]
    ForgetScreen,
    Search(String),
    CategoryText(String),
    SetCategory(Option<String>),
    Sort(String),
    MoreClips,
    RenameText(String),
    Rename,
    ConfirmDelete,
    CancelDelete,
    Delete,
    Open(PathBuf),
    Opened(Result<(), String>),
    ActionDone(Result<(), String>),
    ExportTarget(String),
    ExportEncoder(&'static str),
    Compress,
    Compressed(Result<(PathBuf, u64, String), String>),
    EditClip(PathBuf),
    ProjectLoaded(ProjectLoadResult),
    StudioSeek(f64),
    StudioSeekReleased,
    StudioPreviewed(u64, Result<Preview, String>),
    StudioPreviewRendered(u64, Result<PathBuf, String>),
    StudioPlayerToggle,
    StudioPlayerTick,
    StudioSelectClip(usize),
    StudioSplit,
    StudioDeleteClip,
    StudioMoveClip(isize),
    StudioUndo,
    StudioRedo,
    StudioZoom(u8),
    StudioTrimIn(String),
    StudioTrimOut(String),
    StudioTrackVolume(u32, u8),
    StudioTrackMute(u32, bool),
    StudioMasterVolume(u8),
    StudioCreativePath(String),
    StudioCreativeText(String),
    StudioAddImage,
    StudioAddText,
    StudioRemoveOverlay(usize),
    StudioEditOverlay(usize, CreativeField, String),
    StudioAddBackgroundAudio,
    StudioClearBackgroundAudio,
    StudioEditBackgroundAudio(CreativeAudioField, String),
    StudioSaveTrim,
    StudioSaved(ProjectSaveResult),
    StudioRender,
    StudioRendered(Result<PathBuf, String>),
    StudioBack,
}

#[derive(Debug, Clone, Copy)]
enum CreativeField {
    Text,
    Path,
    Start,
    End,
    X,
    Y,
    Width,
    Opacity,
    FontSize,
}

#[derive(Debug, Clone, Copy)]
enum CreativeAudioField {
    Path,
    Position,
    SourceIn,
    SourceOut,
    FadeIn,
    FadeOut,
}

type ProjectLoadResult =
    Result<(Project, Option<Preview>, Result<Option<Vec<u8>>, String>), String>;
type ProjectSaveResult = Result<(Project, Result<Option<Vec<u8>>, String>), String>;

struct App {
    sender: mpsc::UnboundedSender<Command>,
    status: Arc<Mutex<Status>>,
    shown: Status,
    prefs: Preferences,
    form: Form,
    system_dark: bool,
    ready: bool,
    saving: bool,
    acting: bool,
    scanning: bool,
    rescan: bool,
    preview_busy: bool,
    tab: Tab,
    window: Size,
    /// The open window, or none while Lith is hidden in the tray.
    window_id: Option<window::Id>,
    notice: String,
    clips: Vec<Clip>,
    previews: HashMap<PathBuf, Result<Preview, String>>,
    /// Clips whose thumbnail is or was on screen, most recent last.
    thumbnails: Vec<PathBuf>,
    selected: Option<PathBuf>,
    search: String,
    sort: String,
    game: GameFilter,
    favorites_only: bool,
    visible_clips: usize,
    rename: String,
    category: String,
    confirm_delete: bool,
    loading: bool,
    generation: u64,
    revision: u64,
    export_target: String,
    compression: Option<Arc<Mutex<String>>>,
    export_encoder: &'static str,
    compression_notice: String,
    project: Option<Project>,
    studio_preview: Option<Result<Preview, String>>,
    studio_waveform: Option<image::Handle>,
    studio_waveform_error: Option<String>,
    studio_seek_ns: u64,
    studio_generation: u64,
    studio_loading: bool,
    studio_saving: bool,
    studio_rendering: bool,
    studio_rendered: Option<PathBuf>,
    studio_player: Option<crate::studio::playback::PreviewPlayer>,
    studio_player_status: Option<crate::studio::playback::PreviewStatus>,
    studio_player_generation: u64,
    studio_preview_rendering: bool,
    studio_preview_requested: bool,
    studio_seeking: bool,
    studio_selected_clip: usize,
    studio_undo: Vec<Project>,
    studio_redo: Vec<Project>,
    studio_zoom: u8,
    trim_in: String,
    trim_out: String,
    studio_creative_path: String,
    studio_creative_text: String,
    #[cfg(windows)]
    audio_devices: Option<Result<Vec<crate::recorder::windows_audio::Device>, String>>,
    #[cfg(windows)]
    microphone_devices: Option<Result<Vec<crate::recorder::windows_audio::Device>, String>>,
    #[cfg(unix)]
    pulse_microphones: Option<Result<Vec<crate::recorder::AudioSource>, String>>,
    #[cfg(unix)]
    audio_applications: Option<Result<Vec<crate::recorder::app_audio::Application>, String>>,
}

impl App {
    fn new(sender: mpsc::UnboundedSender<Command>, status: Arc<Mutex<Status>>) -> Self {
        let prefs = Preferences::default();
        let shown = status.lock().unwrap().clone();
        Self {
            sender,
            status,
            shown,
            form: Form::from(&prefs),
            prefs,
            system_dark: true,
            ready: false,
            saving: false,
            acting: false,
            scanning: false,
            rescan: false,
            preview_busy: false,
            tab: Tab::Overview,
            window: WINDOW,
            window_id: None,
            notice: String::new(),
            clips: Vec::new(),
            previews: HashMap::new(),
            thumbnails: Vec::new(),
            selected: None,
            search: String::new(),
            sort: "Newest".into(),
            game: GameFilter::All,
            favorites_only: false,
            visible_clips: 50,
            rename: String::new(),
            category: String::new(),
            confirm_delete: false,
            loading: true,
            generation: 0,
            revision: 0,
            export_target: "10".into(),
            compression: None,
            export_encoder: "Auto",
            compression_notice: String::new(),
            project: None,
            studio_preview: None,
            studio_waveform: None,
            studio_waveform_error: None,
            studio_seek_ns: 0,
            studio_generation: 0,
            studio_loading: false,
            studio_saving: false,
            studio_rendering: false,
            studio_rendered: None,
            studio_player: None,
            studio_player_status: None,
            studio_player_generation: 0,
            studio_preview_rendering: false,
            studio_preview_requested: false,
            studio_seeking: false,
            studio_selected_clip: 0,
            studio_undo: Vec::new(),
            studio_redo: Vec::new(),
            studio_zoom: 1,
            trim_in: String::new(),
            trim_out: String::new(),
            studio_creative_path: String::new(),
            studio_creative_text: String::new(),
            #[cfg(windows)]
            audio_devices: None,
            #[cfg(windows)]
            microphone_devices: None,
            #[cfg(unix)]
            pulse_microphones: None,
            #[cfg(unix)]
            audio_applications: None,
        }
    }

    fn open_window(&mut self) -> Task<Message> {
        let (id, open) = window::open(window::Settings {
            size: self.window,
            min_size: Some(Size::new(640.0, 480.0)),
            // Closing hides Lith in the tray, so `CloseRequested` decides.
            exit_on_close_request: false,
            ..Default::default()
        });
        self.window_id = Some(id);
        open.discard()
    }

    fn handle_request(&mut self, request: Request) -> Task<Message> {
        match request {
            Request::Show => {
                // Wayland cannot raise a window, but a new one opens in front.
                let close = self.window_id.take().map_or_else(Task::none, window::close);
                Task::batch([self.open_window(), close])
            }
            Request::Start => self.update(Message::Start),
            Request::Quit => iced::exit(),
        }
    }

    fn scan(&mut self) -> Task<Message> {
        self.confirm_delete = false;
        if self.scanning {
            self.rescan = true;
            return Task::none();
        }
        self.generation += 1;
        let generation = self.generation;
        let dir = self.prefs.settings.output.clone();
        self.loading = true;
        self.scanning = true;
        blocking(
            move || library::scan(&dir),
            move |r| Message::Scanned(generation, r),
        )
    }

    fn remember_studio_edit(&mut self, previous: Project) {
        const HISTORY_LIMIT: usize = 20;
        self.studio_undo.push(previous);
        if self.studio_undo.len() > HISTORY_LIMIT {
            self.studio_undo.remove(0);
        }
        self.studio_redo.clear();
    }

    fn sync_studio_trim(&mut self) {
        if let Some(clip) = self
            .project
            .as_ref()
            .and_then(|project| project.clips.get(self.studio_selected_clip))
        {
            self.trim_in = format!("{:.3}", clip.source_in_ns as f64 / 1e9);
            self.trim_out = format!("{:.3}", clip.source_out_ns as f64 / 1e9);
        } else {
            self.trim_in.clear();
            self.trim_out.clear();
        }
    }

    fn invalidate_studio_player(&mut self) {
        self.studio_player_generation += 1;
        self.studio_preview_requested = false;
        if let Some(player) = self.studio_player.take() {
            player.stop();
        }
        self.studio_player_status = None;
    }

    fn render_studio_preview(&mut self) -> Task<Message> {
        if self.studio_preview_rendering {
            self.studio_preview_requested = true;
            return Task::none();
        }
        let Some(project) = self.project.clone() else {
            return Task::none();
        };
        self.studio_preview_requested = false;
        self.studio_player_generation += 1;
        let generation = self.studio_player_generation;
        self.studio_preview_rendering = true;
        let cache_dir = std::env::temp_dir().join(format!("lith-preview-{}", std::process::id()));
        blocking(
            move || crate::studio::render_preview(&project, &cache_dir),
            move |result| Message::StudioPreviewRendered(generation, result),
        )
    }

    fn preview_next(&mut self) -> Task<Message> {
        if self.preview_busy || self.loading {
            return Task::none();
        }
        let Some(path) = self
            .thumbnails
            .iter()
            .rev()
            .find(|path| !self.previews.contains_key(*path))
            .cloned()
        else {
            return Task::none();
        };
        self.preview_busy = true;
        let generation = self.generation;
        let target = path.clone();
        blocking(
            move || library::preview(&target),
            move |r| Message::Previewed(generation, path, r),
        )
    }

    fn send_preferences(&self, prefs: &Preferences) {
        let _ = self.sender.send(Command::SetPreferences {
            auto_game_detection: prefs.auto_game_detection,
            behavior: prefs.behavior,
        });
    }

    fn save_preferences(&mut self, prefs: Preferences) -> Task<Message> {
        self.saving = true;
        let login_changed = self.prefs.behavior.start_at_login != prefs.behavior.start_at_login;
        blocking(
            move || {
                if login_changed {
                    crate::desktop::set_start_at_login(prefs.behavior.start_at_login)?;
                }
                preferences::save(&prefs)?;
                Ok(prefs)
            },
            Message::Applied,
        )
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Key(keyboard::Event::KeyPressed {
                key,
                modifiers,
                repeat: false,
                ..
            }) => {
                if key == Key::Named(Named::Tab) && !modifiers.control() {
                    return if modifiers.shift() {
                        iced::widget::operation::focus_previous()
                    } else {
                        iced::widget::operation::focus_next()
                    };
                }
                if modifiers.control()
                    && let Key::Character(key) = &key
                {
                    let message = match key.as_str() {
                        "1" => Some(Message::Navigate(Tab::Overview)),
                        "2" => Some(Message::Navigate(Tab::Clips)),
                        "3" => Some(Message::Navigate(Tab::Games)),
                        "4" => Some(Message::Navigate(Tab::Recording)),
                        "5" => Some(Message::Navigate(Tab::Settings)),
                        "6" => Some(Message::Navigate(Tab::Diagnostics)),
                        "s" if matches!(self.tab, Tab::Recording | Tab::Settings) => {
                            Some(Message::Apply)
                        }
                        "s" if self.shown.available_seconds > 0.0 && !self.shown.exporting => {
                            Some(Message::Save)
                        }
                        "r" if self.tab == Tab::Overview
                            && self.ready
                            && self.shown.state == "Stopped" =>
                        {
                            Some(Message::Start)
                        }
                        "r" if self.tab == Tab::Overview && self.shown.state == "Recording" => {
                            Some(Message::Stop)
                        }
                        "f" if self.tab == Tab::Clips => {
                            return iced::widget::operation::focus("clip-search");
                        }
                        _ => None,
                    };
                    if let Some(message) = message {
                        return self.update(message);
                    }
                }
                if self.tab == Tab::Clips {
                    if key == Key::Named(Named::Delete)
                        && self.selected.is_some()
                        && !self.confirm_delete
                    {
                        return self.update(Message::ConfirmDelete);
                    }
                    if key == Key::Named(Named::Escape) && self.confirm_delete {
                        return self.update(Message::CancelDelete);
                    }
                    if key == Key::Named(Named::Enter) && self.confirm_delete {
                        return self.update(Message::Delete);
                    }
                    if key == Key::Named(Named::Escape) && self.selected.is_some() {
                        return self.update(Message::Deselect);
                    }
                    let columns = self.grid_columns() as isize;
                    let step = match key {
                        Key::Named(Named::ArrowLeft) => Some(-1),
                        Key::Named(Named::ArrowRight) => Some(1),
                        Key::Named(Named::ArrowUp) => Some(-columns),
                        Key::Named(Named::ArrowDown) => Some(columns),
                        _ => None,
                    };
                    if let Some((index, path)) = step.and_then(|step| self.adjacent_clip(step)) {
                        self.visible_clips = self.visible_clips.max(index + 1);
                        let select = self.update(Message::Select(path));
                        // Selecting can narrow the grid, so locate the row afterwards.
                        let offset = AbsoluteOffset {
                            x: None,
                            y: Some(self.grid_offset(index)),
                        };
                        return Task::batch([
                            select,
                            iced::widget::operation::scroll_to("clip-grid", offset),
                        ]);
                    }
                    if key == Key::Named(Named::Enter)
                        && !self.confirm_delete
                        && let Some(path) = self.selected.clone()
                    {
                        return self.update(Message::Open(path));
                    }
                }
            }
            Message::Resized(size) => self.window = size,
            Message::Tick => {
                let (shown, requests) = {
                    let mut status = self.status.lock().unwrap();
                    let requests = std::mem::take(&mut status.requests);
                    (status.clone(), requests)
                };
                if shown.notice != self.shown.notice {
                    self.notice.clear();
                }
                self.shown = shown;
                let mut tasks: Vec<_> = requests
                    .into_iter()
                    .map(|request| self.handle_request(request))
                    .collect();
                if self.shown.export_revision != self.revision {
                    self.revision = self.shown.export_revision;
                    tasks.push(self.scan());
                }
                return Task::batch(tasks);
            }
            Message::CloseRequested(id) if self.status.lock().unwrap().tray => {
                self.window_id = None;
                self.invalidate_studio_player();
                return Task::batch([
                    window::close(id),
                    Task::perform(crate::explain_hiding(), |()| Message::HideExplained),
                ]);
            }
            Message::CloseRequested(_) => return iced::exit(),
            Message::Loaded(result) => {
                self.ready = true;
                match result {
                    Ok(prefs) => {
                        self.form = Form::from(&prefs);
                        self.send_preferences(&prefs);
                        self.prefs = prefs;
                        if self.prefs.behavior.start_buffer {
                            let _ = self.update(Message::Start);
                        }
                    }
                    Err(e) => self.notice = format!("Could not load preferences: {e}"),
                }
                return self.scan();
            }
            Message::SystemTheme(mode) => self.system_dark = mode != theme::Mode::Light,
            Message::Navigate(tab) => {
                if self.tab == Tab::Studio {
                    self.invalidate_studio_player();
                }
                self.tab = tab;
                self.notice.clear();
                self.confirm_delete = false;
                #[cfg(windows)]
                if tab == Tab::Recording {
                    self.audio_devices = None;
                    self.microphone_devices = None;
                    return Task::batch([
                        blocking(
                            crate::recorder::windows_audio::devices,
                            Message::AudioDevices,
                        ),
                        blocking(
                            crate::recorder::windows_audio::microphone_devices,
                            Message::MicrophoneDevices,
                        ),
                    ]);
                }
                #[cfg(unix)]
                if tab == Tab::Recording {
                    self.pulse_microphones = None;
                    self.audio_applications = None;
                    return Task::batch([
                        blocking(
                            crate::recorder::microphone_sources,
                            Message::PulseMicrophones,
                        ),
                        blocking(
                            crate::recorder::app_audio::discover,
                            Message::AudioApplications,
                        ),
                    ]);
                }
                if matches!(tab, Tab::Clips | Tab::Games) && self.ready {
                    return self.scan();
                }
            }
            Message::EditClip(path) if !self.acting && !self.loading => {
                self.tab = Tab::Studio;
                self.project = None;
                self.studio_preview = None;
                self.invalidate_studio_player();
                self.studio_waveform = None;
                self.studio_waveform_error = None;
                self.studio_loading = true;
                self.studio_seek_ns = 0;
                return blocking(
                    move || {
                        let duration = library::duration_ns(&path)?;
                        let project = Project::open_or_create(path.clone(), duration)?;
                        let preview = project
                            .timeline_to_source_ns(0)
                            .map(|seek| library::preview_at(&path, seek))
                            .transpose()?;
                        let waveform = crate::studio::waveform(&project);
                        Ok((project, preview, waveform))
                    },
                    Message::ProjectLoaded,
                );
            }
            Message::ProjectLoaded(result) => {
                self.studio_loading = false;
                match result {
                    Ok((project, preview, waveform)) => {
                        self.studio_seek_ns = 0;
                        self.studio_selected_clip = 0;
                        self.studio_undo.clear();
                        self.studio_redo.clear();
                        self.project = Some(project);
                        self.studio_preview = preview.map(Ok);
                        self.sync_studio_trim();
                        match waveform {
                            Ok(waveform) => {
                                self.studio_waveform = waveform.map(|pixels| {
                                    image::Handle::from_rgba(
                                        crate::studio::WAVEFORM_WIDTH,
                                        crate::studio::WAVEFORM_HEIGHT,
                                        pixels,
                                    )
                                })
                            }
                            Err(error) => self.studio_waveform_error = Some(error),
                        }
                    }
                    Err(error) => self.notice = format!("Could not open Studio project: {error}"),
                }
            }
            Message::StudioSeek(value) => {
                self.studio_seek_ns = (value.max(0.0) * 1_000_000_000.0) as u64;
                self.studio_seeking = true;
            }
            Message::StudioSeekReleased => {
                self.studio_seeking = false;
                let Some(project) = &self.project else {
                    return Task::none();
                };
                if let Some(player) = &self.studio_player {
                    player.seek(std::time::Duration::from_nanos(self.studio_seek_ns));
                    return Task::none();
                }
                if !project.creative.overlays.is_empty()
                    || project.creative.background_audio.is_some()
                {
                    return self.render_studio_preview();
                }
                let path = project.media.clone();
                let Some(seek) = project.timeline_to_source_ns(self.studio_seek_ns) else {
                    self.studio_loading = false;
                    self.studio_preview = None;
                    return Task::none();
                };
                self.studio_generation += 1;
                let generation = self.studio_generation;
                self.studio_loading = true;
                return blocking(
                    move || library::preview_at(&path, seek),
                    move |result| Message::StudioPreviewed(generation, result),
                );
            }
            Message::StudioPreviewed(generation, result)
                if generation == self.studio_generation =>
            {
                self.studio_loading = false;
                self.studio_preview = Some(result);
            }
            Message::StudioPreviewRendered(generation, result) => {
                self.studio_preview_rendering = false;
                if generation == self.studio_player_generation {
                    self.studio_preview_requested = false;
                    match result {
                        Ok(path) => {
                            let player = crate::studio::playback::PreviewPlayer::open(path);
                            player.seek(std::time::Duration::from_nanos(self.studio_seek_ns));
                            player.play();
                            self.studio_player_status = Some(player.poll());
                            self.studio_player = Some(player);
                        }
                        Err(error) => {
                            self.notice = format!("Could not prepare timeline preview: {error}")
                        }
                    }
                } else {
                    if let Ok(path) = result {
                        let _ = std::fs::remove_file(path);
                    }
                    if self.studio_preview_requested && self.project.is_some() {
                        self.studio_preview_requested = false;
                        return self.render_studio_preview();
                    }
                }
            }
            Message::StudioPlayerToggle => {
                if let Some(player) = &self.studio_player {
                    if self.studio_player_status.as_ref().is_some_and(|status| {
                        status.state == crate::studio::playback::PreviewState::Playing
                    }) {
                        player.pause();
                    } else {
                        if self.studio_player_status.as_ref().is_some_and(|status| {
                            status.state == crate::studio::playback::PreviewState::Ended
                        }) {
                            player.seek(std::time::Duration::ZERO);
                        }
                        player.play();
                    }
                } else {
                    return self.render_studio_preview();
                }
            }
            Message::StudioPlayerTick => {
                if let Some(player) = &self.studio_player {
                    let status = player.poll();
                    if !self.studio_seeking {
                        let position = status
                            .frame
                            .as_ref()
                            .map_or(status.position, |frame| frame.pts);
                        self.studio_seek_ns = position.as_nanos().min(u64::MAX as u128) as u64;
                    }
                    self.studio_player_status = Some(status);
                }
            }
            Message::StudioSelectClip(index) => {
                if self
                    .project
                    .as_ref()
                    .is_some_and(|project| index < project.clips.len())
                {
                    self.studio_selected_clip = index;
                    self.sync_studio_trim();
                }
            }
            Message::StudioSplit if !self.studio_saving && !self.studio_rendering => {
                let Some(mut project) = self.project.clone() else {
                    return Task::none();
                };
                match project.split(self.studio_selected_clip, self.studio_seek_ns) {
                    Ok(index) => {
                        if let Some(previous) = self.project.clone() {
                            self.remember_studio_edit(previous);
                        }
                        self.project = Some(project);
                        self.studio_selected_clip = index;
                        self.sync_studio_trim();
                        self.invalidate_studio_player();
                        return self.update(Message::StudioSeekReleased);
                    }
                    Err(error) => self.notice = error,
                }
            }
            Message::StudioDeleteClip if !self.studio_saving && !self.studio_rendering => {
                let Some(mut project) = self.project.clone() else {
                    return Task::none();
                };
                match project.remove(self.studio_selected_clip) {
                    Ok(()) => {
                        if let Some(previous) = self.project.clone() {
                            self.remember_studio_edit(previous);
                        }
                        self.project = Some(project);
                        self.studio_selected_clip = self.project.as_ref().map_or(0, |project| {
                            self.studio_selected_clip
                                .min(project.clips.len().saturating_sub(1))
                        });
                        self.sync_studio_trim();
                        self.invalidate_studio_player();
                        return self.update(Message::StudioSeekReleased);
                    }
                    Err(error) => self.notice = error,
                }
            }
            Message::StudioMoveClip(offset) if !self.studio_saving && !self.studio_rendering => {
                let Some(mut project) = self.project.clone() else {
                    return Task::none();
                };
                match project.reorder(self.studio_selected_clip, offset) {
                    Ok(index) => {
                        if let Some(previous) = self.project.clone() {
                            self.remember_studio_edit(previous);
                        }
                        self.project = Some(project);
                        self.studio_selected_clip = index;
                        self.invalidate_studio_player();
                        return self.update(Message::StudioSeekReleased);
                    }
                    Err(error) => self.notice = error,
                }
            }
            Message::StudioUndo if !self.studio_saving && !self.studio_rendering => {
                if let (Some(current), Some(previous)) =
                    (self.project.clone(), self.studio_undo.pop())
                {
                    self.studio_redo.push(current);
                    self.project = Some(previous);
                    self.studio_selected_clip = self.project.as_ref().map_or(0, |project| {
                        self.studio_selected_clip
                            .min(project.clips.len().saturating_sub(1))
                    });
                    self.sync_studio_trim();
                    self.invalidate_studio_player();
                    return self.update(Message::StudioSeekReleased);
                }
            }
            Message::StudioRedo if !self.studio_saving && !self.studio_rendering => {
                if let (Some(current), Some(next)) = (self.project.clone(), self.studio_redo.pop())
                {
                    self.studio_undo.push(current);
                    self.project = Some(next);
                    self.studio_selected_clip = self.project.as_ref().map_or(0, |project| {
                        self.studio_selected_clip
                            .min(project.clips.len().saturating_sub(1))
                    });
                    self.sync_studio_trim();
                    self.invalidate_studio_player();
                    return self.update(Message::StudioSeekReleased);
                }
            }
            Message::StudioZoom(zoom) => self.studio_zoom = zoom.clamp(1, 4),
            Message::StudioTrimIn(value) => self.trim_in = value,
            Message::StudioTrimOut(value) => self.trim_out = value,
            Message::StudioTrackVolume(stream, volume) => {
                let changed = if let Some(track) = self.project.as_mut().and_then(|project| {
                    project
                        .audio_tracks
                        .iter_mut()
                        .find(|track| track.stream == stream)
                }) {
                    track.volume = volume;
                    true
                } else {
                    false
                };
                if changed {
                    self.invalidate_studio_player();
                }
            }
            Message::StudioTrackMute(stream, muted) => {
                let changed = if let Some(track) = self.project.as_mut().and_then(|project| {
                    project
                        .audio_tracks
                        .iter_mut()
                        .find(|track| track.stream == stream)
                }) {
                    track.muted = muted;
                    true
                } else {
                    false
                };
                if changed {
                    self.invalidate_studio_player();
                }
            }
            Message::StudioMasterVolume(volume) => {
                if let Some(project) = &mut self.project {
                    project.master_volume = volume;
                }
                if self.project.is_some() {
                    self.invalidate_studio_player();
                }
            }
            Message::StudioCreativePath(path) => self.studio_creative_path = path,
            Message::StudioCreativeText(value) => self.studio_creative_text = value,
            Message::StudioAddImage if !self.studio_saving && !self.studio_rendering => {
                let Some(project) = &mut self.project else {
                    return Task::none();
                };
                let duration = project.timeline_duration_ns();
                if duration == 0 {
                    self.notice = "Add a timeline clip before adding an overlay.".into();
                } else {
                    project.creative.overlays.push(Overlay::Image(ImageOverlay {
                        path: PathBuf::from(self.studio_creative_path.trim()),
                        start_ns: 0,
                        end_ns: duration,
                        x: 0,
                        y: 0,
                        width: 3_000,
                        opacity: 100,
                    }));
                    self.invalidate_studio_player();
                }
            }
            Message::StudioAddText if !self.studio_saving && !self.studio_rendering => {
                let Some(project) = &mut self.project else {
                    return Task::none();
                };
                let duration = project.timeline_duration_ns();
                if duration == 0 {
                    self.notice = "Add a timeline clip before adding an overlay.".into();
                } else {
                    project.creative.overlays.push(Overlay::Text(TextOverlay {
                        text: self.studio_creative_text.clone(),
                        start_ns: 0,
                        end_ns: duration,
                        x: 500,
                        y: 500,
                        font_size: 40,
                    }));
                    self.invalidate_studio_player();
                }
            }
            Message::StudioRemoveOverlay(index)
                if !self.studio_saving && !self.studio_rendering =>
            {
                if let Some(project) = &mut self.project
                    && index < project.creative.overlays.len()
                {
                    project.creative.overlays.remove(index);
                    self.invalidate_studio_player();
                }
            }
            Message::StudioEditOverlay(index, field, value)
                if !self.studio_saving && !self.studio_rendering =>
            {
                let parsed_time = || {
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| (n * 1e9).round() as u64)
                };
                if let Some(overlay) = self
                    .project
                    .as_mut()
                    .and_then(|p| p.creative.overlays.get_mut(index))
                {
                    match (overlay, field) {
                        (Overlay::Image(item), CreativeField::Path) => {
                            item.path = PathBuf::from(value)
                        }
                        (Overlay::Image(item), CreativeField::Start) => {
                            if let Some(n) = parsed_time() {
                                item.start_ns = n
                            }
                        }
                        (Overlay::Image(item), CreativeField::End) => {
                            if let Some(n) = parsed_time() {
                                item.end_ns = n
                            }
                        }
                        (Overlay::Image(item), CreativeField::X) => {
                            if let Ok(n) = value.parse() {
                                item.x = n
                            }
                        }
                        (Overlay::Image(item), CreativeField::Y) => {
                            if let Ok(n) = value.parse() {
                                item.y = n
                            }
                        }
                        (Overlay::Image(item), CreativeField::Width) => {
                            if let Ok(n) = value.parse() {
                                item.width = n
                            }
                        }
                        (Overlay::Image(item), CreativeField::Opacity) => {
                            if let Ok(n) = value.parse() {
                                item.opacity = n
                            }
                        }
                        (Overlay::Text(item), CreativeField::Text) => item.text = value,
                        (Overlay::Text(item), CreativeField::Start) => {
                            if let Some(n) = parsed_time() {
                                item.start_ns = n
                            }
                        }
                        (Overlay::Text(item), CreativeField::End) => {
                            if let Some(n) = parsed_time() {
                                item.end_ns = n
                            }
                        }
                        (Overlay::Text(item), CreativeField::X) => {
                            if let Ok(n) = value.parse() {
                                item.x = n
                            }
                        }
                        (Overlay::Text(item), CreativeField::Y) => {
                            if let Ok(n) = value.parse() {
                                item.y = n
                            }
                        }
                        (Overlay::Text(item), CreativeField::FontSize) => {
                            if let Ok(n) = value.parse() {
                                item.font_size = n
                            }
                        }
                        _ => {}
                    }
                    self.invalidate_studio_player();
                }
            }
            Message::StudioAddBackgroundAudio if !self.studio_saving && !self.studio_rendering => {
                if let Some(project) = &mut self.project {
                    project.creative.background_audio = Some(BackgroundAudio {
                        path: PathBuf::from(self.studio_creative_path.trim()),
                        position_ns: 0,
                        source_in_ns: 0,
                        source_out_ns: project.timeline_duration_ns(),
                        fade_in_ns: 0,
                        fade_out_ns: 0,
                    });
                    self.invalidate_studio_player();
                }
            }
            Message::StudioClearBackgroundAudio
                if !self.studio_saving && !self.studio_rendering =>
            {
                if let Some(project) = &mut self.project {
                    project.creative.background_audio = None;
                    self.invalidate_studio_player();
                }
            }
            Message::StudioEditBackgroundAudio(field, value)
                if !self.studio_saving && !self.studio_rendering =>
            {
                let parsed_time = || {
                    value
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite() && *n >= 0.0)
                        .map(|n| (n * 1e9).round() as u64)
                };
                if let Some(audio) = self
                    .project
                    .as_mut()
                    .and_then(|p| p.creative.background_audio.as_mut())
                {
                    match field {
                        CreativeAudioField::Path => audio.path = PathBuf::from(value),
                        CreativeAudioField::Position => {
                            if let Some(n) = parsed_time() {
                                audio.position_ns = n
                            }
                        }
                        CreativeAudioField::SourceIn => {
                            if let Some(n) = parsed_time() {
                                audio.source_in_ns = n
                            }
                        }
                        CreativeAudioField::SourceOut => {
                            if let Some(n) = parsed_time() {
                                audio.source_out_ns = n
                            }
                        }
                        CreativeAudioField::FadeIn => {
                            if let Some(n) = parsed_time() {
                                audio.fade_in_ns = n
                            }
                        }
                        CreativeAudioField::FadeOut => {
                            if let Some(n) = parsed_time() {
                                audio.fade_out_ns = n
                            }
                        }
                    }
                    self.invalidate_studio_player();
                }
            }
            Message::StudioSaveTrim if !self.studio_saving => {
                let Some(mut project) = self.project.clone() else {
                    return Task::none();
                };
                let parse_time = |value: &str| {
                    let seconds = value
                        .parse::<f64>()
                        .map_err(|_| "Trim time must be seconds".to_owned())?;
                    if !seconds.is_finite()
                        || seconds < 0.0
                        || seconds > project.duration_ns as f64 / 1e9
                    {
                        return Err("Trim times must be within the clip duration".to_owned());
                    }
                    Ok((seconds * 1e9).round() as u64)
                };
                let (start, end) = match (parse_time(&self.trim_in), parse_time(&self.trim_out)) {
                    (Ok(start), Ok(end)) => (start, end),
                    (Err(error), _) | (_, Err(error)) => {
                        self.notice = error;
                        return Task::none();
                    }
                };
                if let Err(error) = project.set_trim(self.studio_selected_clip, start, end) {
                    self.notice = error;
                    return Task::none();
                }
                self.invalidate_studio_player();
                if let Some(previous) = self.project.clone() {
                    self.remember_studio_edit(previous);
                }
                self.project = Some(project.clone());
                self.studio_saving = true;
                return blocking(
                    move || {
                        project.save()?;
                        let waveform = crate::studio::waveform(&project);
                        Ok((project, waveform))
                    },
                    Message::StudioSaved,
                );
            }
            Message::StudioSaved(result) => {
                self.studio_saving = false;
                match result {
                    Ok((project, waveform)) => {
                        self.project = Some(project);
                        self.sync_studio_trim();
                        match waveform {
                            Ok(waveform) => {
                                self.studio_waveform = waveform.map(|pixels| {
                                    image::Handle::from_rgba(
                                        crate::studio::WAVEFORM_WIDTH,
                                        crate::studio::WAVEFORM_HEIGHT,
                                        pixels,
                                    )
                                });
                                self.studio_waveform_error = None;
                            }
                            Err(error) => self.studio_waveform_error = Some(error),
                        }
                        self.notice = "Project saved.".into();
                        return self.update(Message::StudioSeekReleased);
                    }
                    Err(error) => self.notice = format!("Could not save trim: {error}"),
                }
            }
            Message::StudioRender if !self.studio_rendering && !self.studio_saving => {
                let Some(project) = self.project.clone() else {
                    return Task::none();
                };
                self.studio_rendering = true;
                self.studio_rendered = None;
                return blocking(
                    move || crate::studio::render_trim(&project),
                    Message::StudioRendered,
                );
            }
            Message::StudioRendered(result) => {
                self.studio_rendering = false;
                match result {
                    Ok(path) => {
                        self.notice = format!("Rendered {}", clip_name(&path));
                        self.studio_rendered = Some(path);
                    }
                    Err(error) => self.notice = format!("Could not render clip: {error}"),
                }
            }
            Message::StudioBack => {
                self.tab = Tab::Clips;
                self.studio_loading = false;
                self.project = None;
                self.invalidate_studio_player();
            }
            Message::ContinuousRecording(on) => {
                let _ = self.sender.send(Command::SetRecording(on));
            }
            #[cfg(unix)]
            Message::ForgetScreen => {
                let _ = self.sender.send(Command::ForgetScreen);
            }
            Message::Start => {
                let _ = self
                    .sender
                    .send(Command::Start(self.prefs.settings.clone()));
            }
            Message::Stop => {
                let _ = self.sender.send(Command::Stop);
            }
            Message::Save => {
                let _ = self.sender.send(Command::Save(None));
            }
            Message::Field(field, value) => match field {
                Field::Duration => self.form.duration = value,
                Field::Fps => self.form.fps = value,
                Field::Bitrate => self.form.bitrate = value,
                Field::Resolution => self.form.resolution = value,
                Field::Output => self.form.output = value,
                Field::Encoder => self.form.encoder = value,
                Field::Shortcut => self.form.shortcut = value,
                Field::AudioSource => self.form.audio_source = value,
                Field::MicrophoneSource => self.form.microphone.source = value,
                Field::MicrophoneVolume => self.form.microphone_volume = value,
                Field::Prefix => self.form.prefix = value,
                Field::ExportPresets => self.form.export_presets = value,
            },
            Message::Behavior(v) => self.form.behavior = v,
            Message::Audio(v) => self.form.audio = v,
            Message::Microphone(v) => self.form.microphone.enabled = v,
            Message::MicrophoneMute(v) => {
                if self.tab == Tab::Overview && self.shown.state == "Recording" {
                    let _ = self.sender.send(Command::SetMicrophoneMute(v));
                } else {
                    self.form.microphone.muted = v;
                    if self.tab == Tab::Overview && self.ready && !self.saving {
                        let mut prefs = self.prefs.clone();
                        prefs.settings.microphone.muted = v;
                        return self.save_preferences(prefs);
                    }
                }
            }
            Message::AudioTracks(v) => self.form.audio_tracks = v,
            #[cfg(windows)]
            Message::RefreshAudio => {
                self.audio_devices = None;
                return blocking(
                    crate::recorder::windows_audio::devices,
                    Message::AudioDevices,
                );
            }
            #[cfg(windows)]
            Message::AudioDevices(devices) => self.audio_devices = Some(devices),
            #[cfg(windows)]
            Message::RefreshMicrophones => {
                self.microphone_devices = None;
                return blocking(
                    crate::recorder::windows_audio::microphone_devices,
                    Message::MicrophoneDevices,
                );
            }
            #[cfg(windows)]
            Message::MicrophoneDevices(devices) => self.microphone_devices = Some(devices),
            #[cfg(unix)]
            Message::PulseMicrophones(devices) => self.pulse_microphones = Some(devices),
            #[cfg(unix)]
            Message::RefreshPulseMicrophones => {
                self.pulse_microphones = None;
                return blocking(
                    crate::recorder::microphone_sources,
                    Message::PulseMicrophones,
                );
            }
            #[cfg(unix)]
            Message::AudioApplications(apps) => self.audio_applications = Some(apps),
            #[cfg(unix)]
            Message::RefreshApplications => {
                self.audio_applications = None;
                return blocking(
                    crate::recorder::app_audio::discover,
                    Message::AudioApplications,
                );
            }
            #[cfg(target_os = "linux")]
            Message::LinuxAudioMode(mode) => {
                self.form.linux_audio_mode = if mode == "Selected applications" {
                    crate::recorder::LinuxAudioMode::SelectedApplications
                } else {
                    crate::recorder::LinuxAudioMode::Monitor
                };
            }
            #[cfg(target_os = "linux")]
            Message::AudioApplication(id, included) => {
                if included && !self.form.selected_audio_applications.contains(&id) {
                    self.form.selected_audio_applications.push(id);
                } else if !included {
                    self.form
                        .selected_audio_applications
                        .retain(|selected| selected != &id);
                }
            }
            #[cfg(target_os = "linux")]
            Message::ClearAudioApplication(id) => {
                self.form
                    .selected_audio_applications
                    .retain(|selected| selected != &id);
            }
            Message::Mode(v) => self.form.mode = v,
            Message::Accent(v) => self.form.accent = v,
            Message::AutoGameDetection(enabled) if self.ready && !self.saving => {
                let mut prefs = self.prefs.clone();
                prefs.auto_game_detection = enabled;
                return self.save_preferences(prefs);
            }
            Message::Apply if self.ready => match self.form.preferences() {
                Ok(prefs) if !self.saving => return self.save_preferences(prefs),
                Ok(_) => {}
                Err(e) => self.notice = e,
            },
            Message::Applied(result) => {
                self.saving = false;
                match result {
                    Ok(prefs) => {
                        let changed = self.prefs.settings.output != prefs.settings.output;
                        self.send_preferences(&prefs);
                        self.form.auto_game_detection = prefs.auto_game_detection;
                        self.prefs = prefs;
                        self.notice =
                            "Settings saved. Recording changes apply on next start.".into();
                        if changed {
                            self.selected = None;
                            return self.scan();
                        }
                    }
                    Err(e) => self.notice = format!("Could not save settings: {e}"),
                }
            }
            Message::Scanned(generation, result) if generation == self.generation => {
                self.scanning = false;
                if self.rescan {
                    self.rescan = false;
                    return self.scan();
                }
                self.loading = false;
                match result {
                    Ok(clips) => {
                        self.previews.retain(|path, _| {
                            let find = |clips: &[Clip]| {
                                clips.iter().find(|clip| &clip.path == path).cloned()
                            };
                            find(&self.clips)
                                .zip(find(&clips))
                                .is_some_and(|(old, new)| old.same_file(&new))
                        });
                        self.clips = clips;
                        self.thumbnails
                            .retain(|path| self.clips.iter().any(|clip| &clip.path == path));
                        if !self
                            .clips
                            .iter()
                            .any(|clip| GameFilter::of(clip) == self.game)
                        {
                            self.game = GameFilter::All;
                        }
                        if self
                            .selected
                            .as_ref()
                            .is_some_and(|p| !self.clips.iter().any(|c| &c.path == p))
                        {
                            self.selected = None;
                        }
                        return self.preview_next();
                    }
                    Err(e) => {
                        self.clips.clear();
                        self.notice = format!("Could not read clips: {e}");
                    }
                }
            }
            Message::Previewed(generation, path, result) => {
                self.preview_busy = false;
                if generation == self.generation && !self.loading {
                    self.previews.insert(path, result);
                }
                return self.preview_next();
            }
            Message::ThumbnailShown(path) => {
                self.thumbnails.retain(|shown| *shown != path);
                self.thumbnails.push(path);
                if self.thumbnails.len() > PREVIEW_LIMIT {
                    self.previews.remove(&self.thumbnails.remove(0));
                }
                return self.preview_next();
            }
            Message::ThumbnailHidden(path) => {
                if !self.previews.contains_key(&path) {
                    self.thumbnails.retain(|shown| *shown != path);
                }
            }
            Message::Deselect => {
                self.selected = None;
                self.confirm_delete = false;
            }
            Message::Game(game) => {
                self.game = game;
                self.visible_clips = 50;
            }
            Message::OpenGame(game) => {
                self.search.clear();
                self.favorites_only = false;
                self.selected = None;
                return Task::batch([
                    self.update(Message::Game(game)),
                    self.update(Message::Navigate(Tab::Clips)),
                ]);
            }
            Message::FavoritesOnly(only) => {
                self.favorites_only = only;
                self.visible_clips = 50;
            }
            Message::CopyReport => {
                self.notice = "Report copied to the clipboard.".into();
                return iced::clipboard::write(self.diagnostics_report());
            }
            Message::Select(path) => {
                if self.loading || !self.clips.iter().any(|c| c.path == path) {
                    return Task::none();
                }
                self.tab = Tab::Clips;
                self.rename = path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                self.category = self
                    .clips
                    .iter()
                    .find(|clip| clip.path == path)
                    .and_then(|clip| clip.category.clone())
                    .unwrap_or_default();
                self.selected = Some(path);
                self.confirm_delete = false;
            }
            Message::Search(s) => {
                self.search = s;
                self.visible_clips = 50;
            }
            Message::CategoryText(value) => self.category = value,
            Message::SetCategory(category) if !self.acting && !self.loading => {
                if let Some(clip) = self
                    .clips
                    .iter()
                    .find(|clip| Some(&clip.path) == self.selected.as_ref())
                    .cloned()
                {
                    self.acting = true;
                    let dir = self.prefs.settings.output.clone();
                    return blocking(
                        move || library::set_manual_category(&dir, &clip, category.as_deref()),
                        Message::ActionDone,
                    );
                }
            }
            Message::Favorite(favorite) if !self.acting && !self.loading => {
                if let Some(clip) = self
                    .clips
                    .iter()
                    .find(|clip| Some(&clip.path) == self.selected.as_ref())
                    .cloned()
                {
                    self.acting = true;
                    let dir = self.prefs.settings.output.clone();
                    return blocking(
                        move || library::set_favorite(&dir, &clip, favorite),
                        Message::ActionDone,
                    );
                }
            }
            Message::Sort(s) => {
                self.sort = s;
                self.visible_clips = 50;
            }
            Message::MoreClips => self.visible_clips = self.visible_clips.saturating_add(50),
            Message::RenameText(s) => self.rename = s,
            Message::Rename if !self.acting && !self.loading => {
                if let Some(clip) = self
                    .clips
                    .iter()
                    .find(|c| Some(&c.path) == self.selected.as_ref())
                    .cloned()
                {
                    self.acting = true;
                    self.confirm_delete = false;
                    let dir = self.prefs.settings.output.clone();
                    let name = self.rename.clone();
                    return blocking(
                        move || library::rename(&dir, &clip, &name),
                        Message::ActionDone,
                    );
                }
            }
            Message::ConfirmDelete if !self.acting && !self.loading => self.confirm_delete = true,
            Message::CancelDelete => self.confirm_delete = false,
            Message::Delete if self.confirm_delete && !self.acting && !self.loading => {
                if let Some(clip) = self
                    .clips
                    .iter()
                    .find(|c| Some(&c.path) == self.selected.as_ref())
                    .cloned()
                {
                    self.acting = true;
                    self.confirm_delete = false;
                    let dir = self.prefs.settings.output.clone();
                    return blocking(move || library::delete(&dir, &clip), Message::ActionDone);
                }
            }
            Message::ExportTarget(value) => self.export_target = value,
            Message::ExportEncoder(mode) => self.export_encoder = mode,
            Message::Compress if !self.acting && !self.loading && !self.confirm_delete => {
                let Some(clip) = self
                    .clips
                    .iter()
                    .find(|c| Some(&c.path) == self.selected.as_ref())
                    .cloned()
                else {
                    return Task::none();
                };
                let target = match smart_export::target_bytes(&self.export_target) {
                    Ok(target) => target,
                    Err(error) => {
                        self.compression_notice = error;
                        return Task::none();
                    }
                };
                let folder = self.prefs.settings.output.clone();
                let progress = Arc::new(Mutex::new("Reading clip…".into()));
                let mode = self.export_encoder;
                let preferred = self.prefs.settings.encoder.clone();
                self.compression_notice.clear();
                self.compression = Some(progress.clone());
                self.acting = true;
                return blocking(
                    move || {
                        library::check_file(&folder, &clip).map_err(|e| e.to_string())?;
                        smart_export::compress(
                            &clip.path,
                            target,
                            mode,
                            &preferred,
                            |name, attempt, percent| {
                                *progress.lock().unwrap() = if attempt == 0 {
                                    format!("{name}…")
                                } else {
                                    format!("{name} · Attempt {attempt} · {percent}%")
                                };
                            },
                        )
                    },
                    Message::Compressed,
                );
            }
            Message::Compressed(result) => {
                self.acting = false;
                self.compression = None;
                self.compression_notice = match result {
                    Ok((path, size, encoder)) => format!(
                        "Saved {} ({:.3} MB) · {encoder}",
                        clip_name(&path),
                        size as f64 / 1_000_000.0
                    ),
                    Err(error) => format!("Smart Export failed: {error}"),
                };
                return self.scan();
            }
            Message::Open(path) => return Task::perform(library::open(path), Message::Opened),
            Message::Opened(Err(e)) => self.notice = e,
            Message::Opened(Ok(())) => {}
            Message::ActionDone(result) => {
                self.acting = false;
                match result {
                    Ok(()) => self.notice.clear(),
                    Err(e) => self.notice = e,
                }
                return self.scan();
            }
            _ => {}
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::time::every(std::time::Duration::from_millis(250)).map(|_| Message::Tick),
            iced::system::theme_changes().map(Message::SystemTheme),
            keyboard::listen().map(Message::Key),
            window::close_requests().map(Message::CloseRequested),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Window(
                    window::Event::Opened { size, .. } | window::Event::Resized(size),
                ) => Some(Message::Resized(size)),
                _ => None,
            }),
        ];
        if self.studio_player.is_some() {
            subscriptions.push(
                iced::time::every(std::time::Duration::from_millis(33))
                    .map(|_| Message::StudioPlayerTick),
            );
        }
        Subscription::batch(subscriptions)
    }

    /// Width of a page inside its margins.
    fn content_width(&self) -> f32 {
        (self.window.width - SIDEBAR - 1.0 - 2.0 * self.margin()).min(1300.0)
    }

    fn margin(&self) -> f32 {
        if self.window.width < 900.0 {
            24.0
        } else {
            36.0
        }
    }

    /// Whether a setting's control fits beside its explanation.
    fn wide(&self) -> bool {
        self.content_width() >= 620.0
    }

    fn view(&self, _window: window::Id) -> Element<'_, Message> {
        let page = match self.tab {
            Tab::Overview => self.overview(),
            Tab::Clips => self.clips_view(),
            Tab::Games => self.games_view(),
            Tab::Recording | Tab::Settings if !self.ready => text("Loading settings…").into(),
            Tab::Recording => self.recording_view(),
            Tab::Settings => self.settings_view(),
            Tab::Diagnostics => self.diagnostics_view(),
            Tab::Studio => self.studio_view(),
        };
        let page = container(page)
            .width(self.content_width() + 2.0 * self.margin())
            .padding([28.0, self.margin()]);
        // The library keeps its toolbar in place and scrolls its own panes.
        let page: Element<'_, Message> = if self.tab == Tab::Clips {
            page.height(Length::Fill).into()
        } else {
            style::scroll(page)
                .id("page")
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        row![
            self.sidebar(),
            style::vertical_line(),
            column![page, self.feedback()].width(Length::Fill),
        ]
        .into()
    }

    fn sidebar(&self) -> Element<'_, Message> {
        let logo = row![
            style::icon(style::LOGO, 24.0, style::accent),
            text("lith.").size(25).font(style::STRONG),
        ]
        .spacing(11)
        .align_y(Alignment::Center);
        let mut items = column![
            container(logo).padding(iced::Padding {
                left: 11.0,
                bottom: 22.0,
                ..Default::default()
            }),
            container(style::note("WORKSPACE").size(style::TINY)).padding([6, 12]),
            self.nav_item("Overview", style::OVERVIEW, Tab::Overview),
            self.nav_item("Clips", style::CLIPS, Tab::Clips),
            self.nav_item("Games", style::GAMES, Tab::Games),
            self.nav_item("Recording", style::RECORDING, Tab::Recording),
            space().height(Length::Fill),
        ]
        .spacing(4);
        let engine = self.engine();
        // Overview already shows the engine state in full.
        if self.tab != Tab::Overview && engine != overview::Engine::Stopped {
            let label = match engine {
                overview::Engine::Recording => self.shown.recording_seconds.map_or_else(
                    || format!("Replay · {}", style::clock(self.shown.available_seconds)),
                    |seconds| format!("Recording · {}", style::clock(seconds as f64)),
                ),
                overview::Engine::Failed => "Recording failed".into(),
                _ => "Starting…".into(),
            };
            items = items.push(
                container(
                    row![
                        style::dot(if self.warned() {
                            style::warning
                        } else {
                            engine.color()
                        }),
                        text(label)
                            .size(style::SMALL)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .padding([10, 18]),
            );
        }
        container(
            items
                .push(self.nav_item("Settings", style::SETTINGS, Tab::Settings))
                .push(self.nav_item("Diagnostics", style::DIAGNOSTICS, Tab::Diagnostics))
                .push(
                    container(style::note(concat!(
                        "Local workspace · v",
                        env!("CARGO_PKG_VERSION")
                    )))
                    .padding([8, 12]),
                ),
        )
        .width(SIDEBAR)
        .height(Length::Fill)
        .padding([22, 12])
        .into()
    }

    fn nav_item(&self, label: &'static str, icon: &'static [u8], tab: Tab) -> Element<'_, Message> {
        // A clip open in Studio still belongs to the library.
        let active = self.tab == tab || (self.tab == Tab::Studio && tab == Tab::Clips);
        let marker = container(space())
            .width(3)
            .height(28)
            .style(move |theme| container::Style {
                background: active.then(|| style::accent(theme).into()),
                border: iced::border::rounded(1),
                ..Default::default()
            });
        iced::widget::button(
            row![
                marker,
                row![
                    style::icon(
                        icon,
                        22.0,
                        if active { style::accent } else { style::muted }
                    ),
                    text(label),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(10)
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .width(Length::Fill)
        .height(42)
        .style(move |theme, status| style::nav(theme, status, active))
        .on_press(Message::Navigate(tab))
        .into()
    }

    /// The clip `step` places from the selected one in the filtered list.
    fn adjacent_clip(&self, step: isize) -> Option<(usize, PathBuf)> {
        let clips = self.filtered_clips();
        let index = clips
            .iter()
            .position(|clip| self.selected.as_ref() == Some(&clip.path))
            .map_or(0, |index| {
                index
                    .checked_add_signed(step)
                    .filter(|next| *next < clips.len())
                    .unwrap_or(index)
            });
        clips.get(index).map(|clip| (index, clip.path.clone()))
    }

    fn feedback(&self) -> Element<'_, Message> {
        let export = if let Some(progress) = &self.compression {
            format!("Smart Export · {}", progress.lock().unwrap())
        } else {
            self.compression_notice.clone()
        };
        let notice = if self.notice.is_empty() {
            &self.shown.notice
        } else {
            &self.notice
        };
        // Overview already names the last saved clip.
        let repeated = self.tab == Tab::Overview
            && self
                .shown
                .last_export
                .as_ref()
                .is_some_and(|path| *notice == format!("Saved {}", path.display()));
        let notice = if repeated { "" } else { notice };
        // A page's own message must not hide a recorder warning.
        let warning = if self.warned() && !self.notice.is_empty() {
            &self.shown.notice
        } else {
            ""
        };
        let mut messages = column![].spacing(6);
        for message in [warning, notice, export.as_str()] {
            if !message.is_empty() {
                messages = messages.push(
                    text(message.to_owned())
                        .size(style::SMALL)
                        .wrapping(text::Wrapping::WordOrGlyph),
                );
            }
        }
        if notice.is_empty() && export.is_empty() {
            return messages.into();
        }
        column![
            style::line(),
            container(messages).padding([12.0, self.margin()]),
        ]
        .into()
    }
}

fn clip_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

fn clip_date(clip: &Clip) -> String {
    let elapsed = if clip.date == 0 {
        "unknown date".into()
    } else {
        style::ago(clip.date)
    };
    format!(
        "{} · {elapsed}",
        if clip.created { "Created" } else { "Modified" }
    )
}
