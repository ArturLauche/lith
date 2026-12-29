//! The clip editor: a stage, a transport bar, a timeline and an inspector for what is selected.

use super::controls::button;
use super::motion::slide;
use super::timeline::{self, LAST_FRAME, LaneKind, Placement, Selected, Timeline, precise};
use super::{App, Message, Tab, blocking, clips, library, style};
use crate::desktop::{self, FileKind};
use crate::studio::creative::{BackgroundAudio, ImageOverlay, Overlay, TextOverlay};
use crate::studio::playback::{PreviewPlayer, PreviewState};
use crate::studio::{Project, WAVEFORM_HEIGHT, WAVEFORM_WIDTH};
use iced::widget::image::Handle;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::tooltip::Position;
use iced::widget::{column, container, image, row, space, stack, text};
use iced::{Alignment, Element, Length, Task};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INSPECTOR: f32 = 272.0;
const HEADS: f32 = 118.0;
const HISTORY: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Adding {
    Text,
    Picture,
    Music,
}

/// A change to whatever is selected.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Change {
    Text(String),
    /// Height of a title in thousandths of the video's height.
    TextSize(u16),
    Width(u16),
    Opacity(u8),
    Volume(u8),
    FadeIn(u64),
    FadeOut(u64),
}

/// Film frames, the loudness of each sound track, and why a loudness is missing.
pub(super) type Media = (Vec<Handle>, Vec<(u32, Vec<f32>)>, Option<String>);

/// Everything Studio keeps while a clip is open.
pub(super) struct Studio {
    pub project: Option<Project>,
    pub loading: bool,
    pub selected: Selected,
    pub playhead: u64,
    pub zoom: f32,
    /// The source frame under the playhead.
    pub preview: Option<Result<library::Preview, String>>,
    pub film: Vec<Handle>,
    pub waves: Vec<(u32, Vec<f32>)>,
    pub media_error: Option<String>,
    pub pictures: HashMap<PathBuf, (Handle, u32, u32)>,
    pub music_ns: Option<u64>,
    /// Counts opened clips, and frames asked for, to ignore results that come too late.
    opened: u64,
    generation: u64,
    seeking: bool,
    pub player: Option<PreviewPlayer>,
    pub player_status: Option<crate::studio::playback::PreviewStatus>,
    player_generation: u64,
    pub preparing: bool,
    prepare_again: bool,
    undo: Vec<Project>,
    redo: Vec<Project>,
    /// The last change, so that dragging a slider is undone in one step.
    last_change: Option<(Selected, std::mem::Discriminant<Change>)>,
    /// The project as it was last written, or last failed to be written.
    kept: Option<Project>,
    pub kept_at: Instant,
    save_error: Option<String>,
    pub progress: Option<Arc<Mutex<u32>>>,
    exported: Option<PathBuf>,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            project: None,
            loading: false,
            selected: Selected::Part(0),
            playhead: 0,
            zoom: 1.0,
            preview: None,
            film: Vec::new(),
            waves: Vec::new(),
            media_error: None,
            pictures: HashMap::new(),
            music_ns: None,
            opened: 0,
            generation: 0,
            seeking: false,
            player: None,
            player_status: None,
            player_generation: 0,
            preparing: false,
            prepare_again: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_change: None,
            kept: None,
            kept_at: Instant::now(),
            save_error: None,
            progress: None,
            exported: None,
        }
    }
}

impl Studio {
    fn duration(&self) -> u64 {
        self.project
            .as_ref()
            .map_or(0, Project::timeline_duration_ns)
    }

    /// The part under the playhead and the source time shown there.
    fn part(&self) -> Option<(usize, u64)> {
        let clips = &self.project.as_ref()?.clips;
        clips.iter().enumerate().find_map(|(index, clip)| {
            let offset = self.playhead.checked_sub(clip.position_ns)?;
            let source = clip.source_in_ns + offset;
            (source < clip.source_out_ns).then_some((index, source))
        })
    }

    /// Width and height of the video itself.
    fn video(&self) -> (u32, u32) {
        match &self.preview {
            Some(Ok(preview)) => preview.size.unwrap_or((1920, 1080)),
            _ => (1920, 1080),
        }
    }

    pub fn stop(&mut self) {
        self.player_generation += 1;
        self.prepare_again = false;
        if let Some(player) = self.player.take() {
            player.stop();
        }
        self.player_status = None;
    }

    /// Whether edits or an export need another look soon.
    pub fn waiting(&self) -> bool {
        self.progress.is_some() || (self.project.is_some() && self.kept != self.project)
    }

    pub fn unsaved(&self) -> Option<Project> {
        self.project
            .as_ref()
            .filter(|project| self.kept.as_ref() != Some(project))
            .cloned()
    }

    fn remember(&mut self, previous: Project) {
        self.undo.push(previous);
        if self.undo.len() > HISTORY {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
}

/// Load what the timeline draws. Only key frames are decoded, so long clips stay quick.
fn load_media(project: &Project) -> Result<Media, String> {
    let film = library::filmstrip(&project.media, project.duration_ns)?;
    let mut waves = Vec::new();
    for track in project.audio_tracks.iter().take(4) {
        let mut alone = project.clone();
        alone.master_volume = 100;
        alone
            .audio_tracks
            .retain(|other| other.stream == track.stream);
        for track in &mut alone.audio_tracks {
            (track.muted, track.volume) = (false, 100);
        }
        match crate::studio::waveform(&alone) {
            Ok(Some(pixels)) => waves.push((
                track.stream,
                timeline::peaks(&pixels, WAVEFORM_WIDTH as usize, WAVEFORM_HEIGHT as usize),
            )),
            Ok(None) => {}
            Err(error) => return Ok((film, waves, Some(error))),
        }
    }
    Ok((film, waves, None))
}

fn load_picture(path: PathBuf) -> Task<Message> {
    let file = path.clone();
    blocking(
        move || library::picture(&file),
        move |result| Message::StudioPicture(path, result),
    )
}

impl App {
    /// Write Studio edits in the background if there are any.
    pub(super) fn keep_project(&mut self) -> Task<Message> {
        let Some(project) = self.studio.unsaved() else {
            return Task::none();
        };
        self.studio.kept = Some(project.clone());
        self.studio.kept_at = Instant::now();
        blocking(move || project.save(), Message::StudioSaved)
    }

    /// Apply an edit that can be undone, then show its result.
    fn edit_project(
        &mut self,
        edit: impl FnOnce(&mut Project) -> Result<Selected, String>,
    ) -> Task<Message> {
        let exporting = self.studio.progress.is_some();
        let Some(previous) = self.studio.project.clone().filter(|_| !exporting) else {
            return Task::none();
        };
        let mut project = previous.clone();
        match edit(&mut project) {
            Ok(selected) => {
                if project == previous {
                    return Task::none();
                }
                self.studio.remember(previous);
                self.studio.last_change = None;
                self.show_project(project, selected)
            }
            Err(error) => {
                self.notice = error;
                Task::none()
            }
        }
    }

    fn show_project(&mut self, project: Project, selected: Selected) -> Task<Message> {
        let studio = &mut self.studio;
        let creative = &project.creative;
        studio.selected = match selected {
            Selected::Overlay(index) if index < creative.overlays.len() => selected,
            Selected::Music if creative.background_audio.is_some() => selected,
            Selected::Sound(_) => selected,
            Selected::Part(index) => Selected::Part(index.min(project.clips.len() - 1)),
            _ => Selected::Part(0),
        };
        studio.playhead = studio
            .playhead
            .min(project.timeline_duration_ns().saturating_sub(LAST_FRAME));
        studio.project = Some(project);
        studio.stop();
        self.update_studio(Message::StudioSeekReleased)
    }

    /// Render the timeline with everything on it, then play it.
    fn prepare_playback(&mut self) -> Task<Message> {
        let studio = &mut self.studio;
        if studio.preparing {
            studio.prepare_again = true;
            return Task::none();
        }
        let Some(project) = studio.project.clone() else {
            return Task::none();
        };
        studio.prepare_again = false;
        studio.player_generation += 1;
        studio.preparing = true;
        let generation = studio.player_generation;
        let cache_dir = std::env::temp_dir().join(format!("lith-preview-{}", std::process::id()));
        blocking(
            move || crate::studio::render_preview(&project, &cache_dir),
            move |result| Message::StudioPreviewRendered(generation, result),
        )
    }

    pub(super) fn update_studio(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::EditClip(path) if !self.acting && !self.loading => {
                let keep = self.keep_project();
                self.studio.stop();
                // Results that belong to the last clip must not arrive in this one.
                self.studio = Studio {
                    loading: true,
                    opened: self.studio.opened + 1,
                    generation: self.studio.generation + 1,
                    player_generation: self.studio.player_generation,
                    ..Studio::default()
                };
                self.show_tab(Tab::Studio);
                let load = blocking(
                    move || {
                        let duration = library::duration_ns(&path)?;
                        let project = Project::open_or_create(path.clone(), duration)?;
                        let preview = project
                            .timeline_to_source_ns(0)
                            .map(|seek| library::preview_at(&path, seek))
                            .transpose()?;
                        Ok((project, preview))
                    },
                    Message::ProjectLoaded,
                );
                return Task::batch([keep, load]);
            }
            Message::ProjectLoaded(result) => {
                self.studio.loading = false;
                match result {
                    Ok((project, preview)) => {
                        let source = project.clone();
                        let opened = self.studio.opened;
                        let mut tasks = vec![blocking(
                            move || load_media(&source),
                            move |result| Message::StudioMedia(opened, result),
                        )];
                        for overlay in &project.creative.overlays {
                            if let Overlay::Image(image) = overlay {
                                tasks.push(load_picture(image.path.clone()));
                            }
                        }
                        if let Some(audio) = &project.creative.background_audio {
                            let path = audio.path.clone();
                            tasks.push(blocking(
                                move || library::duration_ns(&path),
                                |result| Message::StudioMusic(None, result),
                            ));
                        }
                        self.studio.kept = Some(project.clone());
                        self.studio.project = Some(project);
                        self.studio.preview = preview.map(Ok);
                        return Task::batch(tasks);
                    }
                    Err(error) => self.notice = format!("Could not open this clip: {error}"),
                }
            }
            Message::StudioMedia(opened, result) if opened == self.studio.opened => match result {
                Ok((film, waves, error)) => {
                    self.studio.film = film;
                    self.studio.waves = waves;
                    self.studio.media_error = error;
                }
                Err(error) => self.studio.media_error = Some(error),
            },
            Message::StudioPicture(path, result) => match result {
                Ok(picture) => {
                    self.studio.pictures.insert(path, picture);
                }
                Err(error) => self.notice = format!("Could not show the picture: {error}"),
            },
            Message::StudioScrub(time, select) => {
                let last = self.studio.duration().saturating_sub(LAST_FRAME);
                self.studio.playhead = time.min(last);
                self.studio.seeking = true;
                if let Some(selected) = select {
                    self.studio.selected = selected;
                }
            }
            Message::StudioSelect(selected) => self.studio.selected = selected,
            Message::StudioSkip(forward) => {
                let Some(project) = &self.studio.project else {
                    return Task::none();
                };
                let last = self.studio.duration().saturating_sub(LAST_FRAME);
                let cuts = project.clips.iter().map(|clip| clip.position_ns);
                let now = self.studio.playhead;
                self.studio.playhead = if forward {
                    cuts.filter(|cut| *cut > now).min().unwrap_or(last)
                } else {
                    // Shortly after a cut, go back past it.
                    cuts.filter(|cut| cut + 300_000_000 < now)
                        .max()
                        .unwrap_or(0)
                };
                return self.update_studio(Message::StudioSeekReleased);
            }
            Message::StudioStep(step_ns) => {
                let last = self.studio.duration().saturating_sub(LAST_FRAME);
                self.studio.playhead = self
                    .studio
                    .playhead
                    .saturating_add_signed(step_ns)
                    .min(last);
                return self.update_studio(Message::StudioSeekReleased);
            }
            Message::StudioSeekReleased => {
                self.studio.seeking = false;
                if let Some(player) = &self.studio.player {
                    player.seek(Duration::from_nanos(self.studio.playhead));
                    return Task::none();
                }
                let Some(project) = &self.studio.project else {
                    return Task::none();
                };
                let Some(seek) = project.timeline_to_source_ns(self.studio.playhead) else {
                    self.studio.preview = None;
                    return Task::none();
                };
                let path = project.media.clone();
                self.studio.generation += 1;
                let generation = self.studio.generation;
                return blocking(
                    move || library::preview_at(&path, seek),
                    move |result| Message::StudioPreviewed(generation, result),
                );
            }
            Message::StudioPreviewed(generation, result)
                if generation == self.studio.generation =>
            {
                self.studio.preview = Some(result);
            }
            Message::StudioPreviewRendered(generation, result) => {
                self.studio.preparing = false;
                if generation == self.studio.player_generation {
                    self.studio.prepare_again = false;
                    match result {
                        Ok(path) => {
                            let player = PreviewPlayer::open(path);
                            player.seek(Duration::from_nanos(self.studio.playhead));
                            player.play();
                            self.studio.player_status = Some(player.poll());
                            self.studio.player = Some(player);
                        }
                        Err(error) => self.notice = format!("Could not play the video: {error}"),
                    }
                } else {
                    if let Ok(path) = result {
                        let _ = std::fs::remove_file(path);
                    }
                    if self.studio.prepare_again {
                        return self.prepare_playback();
                    }
                }
            }
            Message::StudioPlayerToggle => {
                let state = self
                    .studio
                    .player_status
                    .as_ref()
                    .map(|status| &status.state);
                match (&self.studio.player, state) {
                    (Some(player), Some(PreviewState::Playing)) => player.pause(),
                    (Some(player), state) => {
                        let last = self.studio.duration().saturating_sub(2 * LAST_FRAME);
                        if state == Some(&PreviewState::Ended) || self.studio.playhead >= last {
                            player.seek(Duration::ZERO);
                        }
                        player.play();
                    }
                    (None, _) => return self.prepare_playback(),
                }
            }
            Message::StudioPlayerTick => {
                if let Some(player) = &self.studio.player {
                    let status = player.poll();
                    if !self.studio.seeking && status.state != PreviewState::Opening {
                        let position = status
                            .frame
                            .as_ref()
                            .map_or(status.position, |frame| frame.pts);
                        self.studio.playhead = position.as_nanos().min(u64::MAX as u128) as u64;
                    }
                    self.studio.player_status = Some(status);
                }
            }
            Message::StudioSplit => {
                if let Some((index, _)) = self.studio.part() {
                    let at = self.studio.playhead;
                    return self
                        .edit_project(|project| project.split(index, at).map(Selected::Part));
                }
            }
            Message::StudioDelete => {
                let selected = self.studio.selected;
                return self.edit_project(|project| {
                    match selected {
                        Selected::Part(index) => {
                            project.cut(index)?;
                            return Ok(Selected::Part(index));
                        }
                        Selected::Overlay(index) if index < project.creative.overlays.len() => {
                            project.creative.overlays.remove(index);
                        }
                        Selected::Music => project.creative.background_audio = None,
                        _ => return Err("Sound cannot be removed, but you can mute it.".into()),
                    }
                    Ok(Selected::Part(0))
                });
            }
            Message::StudioMovePart(offset) => {
                if let Selected::Part(index) = self.studio.selected {
                    return self.edit_project(|project| {
                        project.reorder(index, offset).map(Selected::Part)
                    });
                }
            }
            Message::StudioUndo if self.studio.progress.is_none() => {
                if let (Some(current), Some(previous)) =
                    (self.studio.project.clone(), self.studio.undo.pop())
                {
                    self.studio.redo.push(current);
                    self.studio.last_change = None;
                    return self.show_project(previous, self.studio.selected);
                }
            }
            Message::StudioRedo if self.studio.progress.is_none() => {
                if let (Some(current), Some(next)) =
                    (self.studio.project.clone(), self.studio.redo.pop())
                {
                    self.studio.undo.push(current);
                    self.studio.last_change = None;
                    return self.show_project(next, self.studio.selected);
                }
            }
            Message::StudioTrim(index, start, end) => {
                let before = self
                    .studio
                    .project
                    .as_ref()
                    .and_then(|project| project.clips.get(index).cloned());
                let Some(before) = before else {
                    return Task::none();
                };
                // Stay on the same picture, or at the cut if that picture is gone.
                if let Some(offset) = self.studio.playhead.checked_sub(before.position_ns) {
                    let source = before.source_in_ns + offset;
                    if source < before.source_out_ns {
                        let kept = source.clamp(start, end.saturating_sub(LAST_FRAME).max(start));
                        self.studio.playhead = before.position_ns + kept - start;
                    }
                }
                return self.edit_project(|project| {
                    project
                        .trim(index, start, end)
                        .map(|()| Selected::Part(index))
                });
            }
            Message::StudioTrimHere(start) => {
                if let Some((index, source)) = self.studio.part()
                    && let Some(project) = &self.studio.project
                {
                    let clip = &project.clips[index];
                    let (start, end) = if start {
                        (source, clip.source_out_ns)
                    } else {
                        (clip.source_in_ns, source)
                    };
                    return self.update_studio(Message::StudioTrim(index, start, end));
                }
            }
            Message::StudioNudge(start, step_ns) => {
                if let Selected::Part(index) = self.studio.selected
                    && let Some(project) = &self.studio.project
                    && let Some(clip) = project.clips.get(index)
                {
                    let (mut from, mut to) = (clip.source_in_ns, clip.source_out_ns);
                    if start {
                        from = from.saturating_add_signed(step_ns);
                    } else {
                        to = to.saturating_add_signed(step_ns).min(project.duration_ns);
                    }
                    if from < to {
                        return self.update_studio(Message::StudioTrim(index, from, to));
                    }
                }
            }
            Message::StudioSpan(target, start, end) => {
                let music_ns = self.studio.music_ns.unwrap_or(u64::MAX);
                return self.edit_project(|project| {
                    match target {
                        Selected::Overlay(index) => {
                            match project.creative.overlays.get_mut(index) {
                                Some(Overlay::Image(image)) => {
                                    (image.start_ns, image.end_ns) = (start, end);
                                }
                                Some(Overlay::Text(title)) => {
                                    (title.start_ns, title.end_ns) = (start, end);
                                }
                                None => {}
                            }
                        }
                        Selected::Music => {
                            if let Some(audio) = &mut project.creative.background_audio {
                                place_music(audio, start, end, music_ns);
                            }
                        }
                        _ => {}
                    }
                    Ok(target)
                });
            }
            Message::StudioPlace(index, x, y) if self.studio.progress.is_none() => {
                // One drag is one step to undo.
                let moving = std::mem::discriminant(&Change::Text(String::new()));
                return self.change(Selected::Overlay(index), moving, |project| {
                    match project.creative.overlays.get_mut(index) {
                        Some(Overlay::Image(image)) => (image.x, image.y) = (x, y),
                        Some(Overlay::Text(title)) => (title.x, title.y) = (x, y),
                        None => {}
                    }
                });
            }
            Message::StudioChange(change) if self.studio.progress.is_none() => {
                let selected = self.studio.selected;
                let height = self.studio.video().1;
                return self.change(selected, std::mem::discriminant(&change), |project| {
                    apply(project, selected, change, height);
                });
            }
            Message::StudioTrackMute(stream, muted) => {
                return self.edit_project(|project| {
                    for track in &mut project.audio_tracks {
                        if track.stream == stream {
                            track.muted = muted;
                        }
                    }
                    Ok(Selected::Sound(stream))
                });
            }
            Message::StudioAdd(Adding::Text) => {
                let (width, height) = self.studio.video();
                let (now, words) = (self.studio.playhead, "Your text");
                return self.edit_project(|project| {
                    let font_size = (height * 9 / 100).clamp(12, 512) as u16;
                    let length = words.len() as f32 * f32::from(font_size) * 0.55;
                    let left = (1.0 - length / width as f32).max(0.0) / 2.0;
                    let end = project.timeline_duration_ns();
                    let overlays = &mut project.creative.overlays;
                    overlays.push(Overlay::Text(TextOverlay {
                        text: words.into(),
                        start_ns: now.min(end.saturating_sub(1_000_000_000)),
                        end_ns: (now + 3_000_000_000).min(end),
                        x: (left * 10_000.0) as u16,
                        y: 7_600,
                        font_size,
                    }));
                    let index = overlays.len() - 1;
                    project.validate()?;
                    Ok(Selected::Overlay(index))
                });
            }
            Message::StudioAdd(adding) => {
                let kind = if adding == Adding::Picture {
                    FileKind::Picture
                } else {
                    FileKind::Music
                };
                return Task::perform(desktop::pick_file(kind), move |result| {
                    Message::StudioPicked(adding, result)
                });
            }
            Message::StudioPicked(adding, result) => match result {
                Ok(None) => {}
                Ok(Some(path)) if adding == Adding::Music => {
                    let file = path.clone();
                    return blocking(
                        move || library::duration_ns(&file),
                        move |result| Message::StudioMusic(Some(path), result),
                    );
                }
                Ok(Some(path)) => {
                    let now = self.studio.playhead;
                    let picture = path.clone();
                    let edit = self.edit_project(|project| {
                        let end = project.timeline_duration_ns();
                        project.creative.overlays.push(Overlay::Image(ImageOverlay {
                            path,
                            start_ns: now.min(end.saturating_sub(1_000_000_000)),
                            end_ns: (now + 3_000_000_000).min(end),
                            x: 500,
                            y: 500,
                            width: 2_500,
                            opacity: 100,
                        }));
                        let index = project.creative.overlays.len() - 1;
                        project.validate()?;
                        Ok(Selected::Overlay(index))
                    });
                    return Task::batch([edit, load_picture(picture)]);
                }
                Err(error) => self.notice = format!("Could not open the file: {error}"),
            },
            Message::StudioMusic(add, result) => match result {
                Ok(length) => {
                    self.studio.music_ns = Some(length);
                    if let Some(path) = add {
                        return self.edit_project(|project| {
                            project.creative.background_audio = Some(BackgroundAudio {
                                path,
                                position_ns: 0,
                                source_in_ns: 0,
                                source_out_ns: length.min(project.timeline_duration_ns()),
                                fade_in_ns: 0,
                                fade_out_ns: 0,
                            });
                            Ok(Selected::Music)
                        });
                    }
                }
                Err(error) => self.notice = format!("Could not read the music: {error}"),
            },
            Message::StudioZoom(zoom) => self.studio.zoom = zoom,
            Message::StudioSaved(result) => self.studio.save_error = result.err(),
            Message::StudioRender if self.studio.progress.is_none() => {
                let Some(project) = self.studio.project.clone() else {
                    return Task::none();
                };
                self.studio.exported = None;
                let progress = Arc::new(Mutex::new(0));
                self.studio.progress = Some(progress.clone());
                return blocking(
                    move || {
                        crate::studio::render(&project, &|percent| {
                            *progress.lock().unwrap() = percent
                        })
                    },
                    Message::StudioRendered,
                );
            }
            Message::StudioRendered(result) => {
                self.studio.progress = None;
                match result {
                    Ok(path) => {
                        self.notice = "Video exported to your clips.".into();
                        self.studio.exported = Some(path);
                        return self.scan();
                    }
                    Err(error) => self.notice = format!("Could not export the video: {error}"),
                }
            }
            Message::StudioBack => {
                let keep = self.keep_project();
                self.studio.stop();
                self.studio.project = None;
                self.show_tab(Tab::Clips);
                return keep;
            }
            _ => {}
        }
        Task::none()
    }

    /// Change something that a slider, a text field or a drag keeps changing.
    fn change(
        &mut self,
        selected: Selected,
        kind: std::mem::Discriminant<Change>,
        change: impl FnOnce(&mut Project),
    ) -> Task<Message> {
        let Some(previous) = self.studio.project.clone() else {
            return Task::none();
        };
        if self.studio.last_change != Some((selected, kind)) {
            self.studio.remember(previous);
            self.studio.last_change = Some((selected, kind));
        }
        if let Some(project) = &mut self.studio.project {
            change(project);
        }
        if self.studio.player.is_some() || self.studio.preparing {
            // The prepared video no longer matches, so go back to the plain frame.
            self.studio.stop();
            return self.update_studio(Message::StudioSeekReleased);
        }
        Task::none()
    }

    pub(super) fn studio_view(&self) -> Element<'_, Message> {
        let Some(project) = &self.studio.project else {
            return column![
                style::action("Back to clips", style::secondary).on_press(Message::StudioBack),
                style::title(if self.studio.loading {
                    "Opening clip…"
                } else {
                    "This clip could not be opened"
                }),
            ]
            .spacing(style::GROUP)
            .into();
        };
        let width = self.content_width();
        let beside = width >= 780.0;
        let tracks = timeline::height(project).min(250.0) + 24.0;
        // Whatever the bars and tracks leave belongs to the picture.
        let free = self.window.height - 20.0 - 2.0 * 18.0 - 40.0 - 56.0 - tracks - 3.0 * 14.0;
        let height = if beside {
            free.max(200.0)
        } else {
            (width * 9.0 / 16.0).min(360.0)
        };
        let stage = container(self.stage(project))
            .width(Length::Fill)
            .height(height)
            .clip(true)
            .style(style::stage);
        // What it shows slides in whenever something else is selected.
        let kind = match self.studio.selected {
            Selected::Part(_) => 0,
            Selected::Sound(_) => 1,
            Selected::Overlay(index) => 8 + index as u64,
            Selected::Music => 2,
        };
        let inspector = slide(
            self.inspector(project),
            iced::Vector::new(26.0, 0.0),
            kind,
            true,
        );
        let middle: Element<'_, Message> = if beside {
            row![
                stage,
                container(style::scroll(container(inspector).padding(20)).height(Length::Fill))
                    .width(INSPECTOR)
                    .height(height)
                    .style(style::surface)
            ]
            .spacing(14)
            .into()
        } else {
            stage.into()
        };
        let mut page = column![
            self.studio_header(project),
            middle,
            self.transport(width),
            self.tracks(project, width)
        ]
        .spacing(14);
        if !beside {
            page = page.push(
                container(self.inspector(project))
                    .padding(20)
                    .width(Length::Fill)
                    .style(style::surface),
            );
        }
        page.into()
    }

    fn studio_header(&self, project: &Project) -> Element<'_, Message> {
        let title = self
            .clips
            .iter()
            .find(|clip| clip.path == project.media)
            .map_or_else(|| super::clip_name(&project.media), clips::title);
        let idle = self.studio.progress.is_none();
        let saved = match &self.studio.save_error {
            Some(error) => style::note(format!("Not saved: {error}")).style(|theme| text::Style {
                color: Some(style::warning(theme)),
            }),
            None => style::note("Edits save themselves"),
        };
        let mut header = row![
            style::icon_button(
                style::LEFT,
                "Back to clips",
                style::body,
                Some(Message::StudioBack)
            ),
            text(title)
                .size(style::SECTION)
                .font(style::STRONG)
                .wrapping(text::Wrapping::None),
            container(saved.wrapping(text::Wrapping::None))
                .width(Length::Fill)
                .clip(true),
            style::icon_button(
                style::UNDO,
                "Undo (Ctrl+Z)",
                style::body,
                (idle && !self.studio.undo.is_empty()).then_some(Message::StudioUndo),
            ),
            style::icon_button(
                style::REDO,
                "Redo (Ctrl+Shift+Z)",
                style::body,
                (idle && !self.studio.redo.is_empty()).then_some(Message::StudioRedo),
            ),
        ]
        .spacing(10)
        .height(style::CONTROL)
        .align_y(Alignment::Center);
        if let Some(path) = &self.studio.exported {
            header = header.push(
                style::action("Play export", style::secondary)
                    .on_press(Message::Open(path.clone())),
            );
        }
        header
            .push(if let Some(progress) = &self.studio.progress {
                let percent = *progress.lock().unwrap();
                Element::from(
                    row![
                        container(style::progress(0.0..=100.0, percent as f32)).width(110),
                        text(format!("Exporting {percent}%"))
                            .size(style::SMALL)
                            .width(104),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
            } else {
                style::icon_action(style::EXPORT, "Export", style::primary, style::on_accent)
                    .on_press(Message::StudioRender)
                    .into()
            })
            .into()
    }

    fn stage<'a>(&'a self, project: &'a Project) -> Element<'a, Message> {
        let studio = &self.studio;
        let frame = studio
            .player_status
            .as_ref()
            .and_then(|status| status.frame.as_ref());
        let message = |words: String| -> Element<'a, Message> {
            container(text(words).size(style::SMALL))
                .center(Length::Fill)
                .into()
        };
        let picture: Element<'_, Message> = match (frame, &studio.preview) {
            (Some(frame), _) => image(Handle::from_rgba(
                frame.width,
                frame.height,
                frame.rgba.clone(),
            ))
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
            (None, Some(Ok(preview))) => image(preview.image.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            (None, Some(Err(error))) => message(format!("No preview: {error}")),
            (None, None) => message("Loading picture…".into()),
        };
        let placement = Placement {
            project,
            playhead: studio.playhead,
            selected: studio.selected,
            video: studio.video(),
            pictures: &studio.pictures,
            rendered: frame.is_some(),
            editable: studio.progress.is_none(),
        }
        .view();
        let mut layers = stack![picture, placement];
        let status = studio.player_status.as_ref();
        let words = match status.map(|status| &status.state) {
            Some(PreviewState::Failed(error)) => Some(format!("Playback failed: {error}")),
            _ if studio.preparing => Some("Preparing playback…".into()),
            _ => status
                .and_then(|status| status.audio_warning.as_ref())
                .map(|warning| format!("No sound: {warning}")),
        };
        if let Some(words) = words {
            layers = layers.push(
                container(
                    container(text(words).size(style::SMALL))
                        .padding([8, 16])
                        .style(style::badge),
                )
                .padding(16)
                .center_x(Length::Fill)
                .align_bottom(Length::Fill),
            );
        }
        layers.into()
    }

    /// Cutting tools, playback and things to add, always in the same place.
    fn transport(&self, width: f32) -> Element<'_, Message> {
        let studio = &self.studio;
        let idle = studio.progress.is_none();
        let inside = studio.part().is_some_and(|(index, source)| {
            studio.project.as_ref().is_some_and(|project| {
                let clip = &project.clips[index];
                source > clip.source_in_ns && source < clip.source_out_ns
            })
        });
        let tool = |icon, label: &'static str, enabled: bool, message| {
            style::icon_button(
                icon,
                label,
                style::body,
                (enabled && idle).then_some(message),
            )
        };
        let removable = match studio.selected {
            Selected::Part(_) => studio
                .project
                .as_ref()
                .is_some_and(|project| project.clips.len() > 1),
            Selected::Sound(_) => false,
            _ => true,
        };
        let cuts = row![
            tool(
                style::SCISSORS,
                "Split at the playhead (S)",
                inside,
                Message::StudioSplit
            ),
            tool(
                style::START_HERE,
                "Start here (I)",
                inside,
                Message::StudioTrimHere(true)
            ),
            tool(
                style::END_HERE,
                "End here (O)",
                inside,
                Message::StudioTrimHere(false)
            ),
            tool(
                style::TRASH,
                "Remove what is selected (Delete)",
                removable,
                Message::StudioDelete
            ),
        ]
        .spacing(2);

        let playing = studio
            .player_status
            .as_ref()
            .is_some_and(|status| status.state == PreviewState::Playing);
        let play = style::tip(
            button(
                container(style::icon(
                    if playing { style::PAUSE } else { style::PLAY },
                    24.0,
                    style::on_accent,
                ))
                .center(Length::Fill),
            )
            .padding(0)
            .width(64)
            .height(44)
            .style(style::primary)
            .on_press_maybe((!studio.preparing).then_some(Message::StudioPlayerToggle)),
            if playing {
                "Pause (Space)"
            } else {
                "Play (Space)"
            },
            Position::Top,
        );
        let duration = studio.duration() as f64 / 1e9;
        let now = (studio.playhead as f64 / 1e9).min(duration);
        let playback = row![
            text(precise(now))
                .font(style::MEDIUM)
                .width(74)
                .align_x(Alignment::End),
            tool(
                style::SKIP_BACK,
                "Previous cut",
                true,
                Message::StudioSkip(false)
            ),
            play,
            tool(
                style::SKIP_FORWARD,
                "Next cut",
                true,
                Message::StudioSkip(true)
            ),
            style::note(precise(duration)).width(74),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let add = |icon, label: &'static str, adding| -> Element<'_, Message> {
            let message = idle.then_some(Message::StudioAdd(adding));
            if width >= 980.0 {
                style::icon_action(icon, label, style::secondary, style::body)
                    .on_press_maybe(message)
                    .into()
            } else {
                style::icon_button(
                    icon,
                    format!("Add {}", label.to_lowercase()),
                    style::body,
                    message,
                )
            }
        };
        let has_music = studio
            .project
            .as_ref()
            .is_some_and(|project| project.creative.background_audio.is_some());
        let mut adds = row![
            add(style::TEXT, "Text", Adding::Text),
            add(style::PICTURE, "Picture", Adding::Picture),
        ]
        .spacing(6);
        if !has_music {
            adds = adds.push(add(style::MUSIC, "Music", Adding::Music));
        }
        if width < 620.0 {
            return column![
                container(playback).center_x(Length::Fill),
                row![cuts, space().width(Length::Fill), adds]
            ]
            .spacing(10)
            .into();
        }
        container(
            row![
                container(cuts).width(Length::FillPortion(1)),
                playback,
                container(adds)
                    .width(Length::FillPortion(1))
                    .align_x(Alignment::End),
            ]
            .align_y(Alignment::Center),
        )
        .height(56)
        .padding([6, 10])
        .style(|theme: &iced::Theme| {
            style::filled_shape(theme.extended_palette().background.weak.color, style::PILL)
        })
        .into()
    }

    fn tracks<'a>(&'a self, project: &'a Project, width: f32) -> Element<'a, Message> {
        let studio = &self.studio;
        let visible = width - HEADS - 24.0;
        let lanes = Timeline {
            project,
            film: &studio.film,
            waves: &studio.waves,
            selected: studio.selected,
            playhead: studio.playhead,
            editable: studio.progress.is_none(),
        }
        .view(visible * studio.zoom);
        let lanes = style::scroll(lanes)
            .direction(Direction::Horizontal(if studio.zoom > 1.0 {
                style::scrollbar()
            } else {
                Scrollbar::hidden()
            }))
            .width(Length::Fill);
        let heads = timeline::heads(project, |kind| self.lane_head(project, kind));
        let zoom = container(
            row![
                style::icon(style::SEARCH, 15.0, style::muted),
                style::slide(1.0..=10.0, studio.zoom, Message::StudioZoom)
                    .step(0.25_f32)
                    .width(HEADS - 44.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(iced::Padding::ZERO.left(4))
        .center_y(timeline::RULER);
        container(
            style::scroll(
                row![
                    container(stack![
                        heads,
                        style::tip(zoom, "Zoom the timeline", Position::Top)
                    ])
                    .width(HEADS),
                    lanes
                ]
                .height(timeline::height(project)),
            )
            .height(timeline::height(project).min(250.0)),
        )
        .padding([12, 12])
        .style(style::well)
        .into()
    }

    /// A track's name on the left; pressing it selects the track.
    fn lane_head<'a>(&'a self, project: &'a Project, kind: LaneKind) -> Element<'a, Message> {
        let (icon, name, target) = match kind {
            LaneKind::Film => (style::CLIPS, "Video".to_owned(), None),
            LaneKind::Music => (style::MUSIC, "Music".into(), Some(Selected::Music)),
            LaneKind::Overlay(index) => {
                let picture = matches!(project.creative.overlays[index], Overlay::Image(_));
                let (icon, name) = if picture {
                    (style::PICTURE, "Picture")
                } else {
                    (style::TEXT, "Text")
                };
                (icon, name.into(), Some(Selected::Overlay(index)))
            }
            LaneKind::Sound(stream) => {
                let track = project
                    .audio_tracks
                    .iter()
                    .find(|track| track.stream == stream);
                let muted = track.is_some_and(|track| track.muted);
                let name = track.map_or_else(String::new, |track| track.title.clone());
                let mute = button(style::icon(
                    if muted {
                        style::SPEAKER_OFF
                    } else {
                        style::SPEAKER
                    },
                    style::ICON,
                    if muted { style::live } else { style::muted },
                ))
                .padding(4)
                .style(style::quiet)
                .on_press_maybe(
                    self.studio
                        .progress
                        .is_none()
                        .then_some(Message::StudioTrackMute(stream, !muted)),
                );
                return row![
                    style::tip(mute, if muted { "Unmute" } else { "Mute" }, Position::Right),
                    button(
                        text(name)
                            .size(style::TINY)
                            .font(style::MEDIUM)
                            .wrapping(text::Wrapping::None)
                    )
                    .padding([4, 2])
                    .style(style::plain)
                    .on_press(Message::StudioSelect(Selected::Sound(stream))),
                ]
                .spacing(2)
                .align_y(Alignment::Center)
                .into();
            }
        };
        let content = row![
            style::icon(icon, style::ICON, style::muted),
            text(name).size(style::TINY).font(style::MEDIUM)
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        button(content)
            .padding([4, 4])
            .style(style::plain)
            .on_press_maybe(target.map(Message::StudioSelect))
            .into()
    }

    /// Controls for the selected thing only.
    fn inspector<'a>(&'a self, project: &'a Project) -> Element<'a, Message> {
        let idle = self.studio.progress.is_none();
        let heading = |words: String, detail: String| {
            column![style::section(words), style::note(detail)].spacing(4)
        };
        let slider = |label: &'static str,
                      shown: String,
                      range: std::ops::RangeInclusive<f32>,
                      value: f32,
                      change: fn(f32) -> Change|
         -> Element<'a, Message> {
            let control: Element<'a, Message> = if idle {
                style::slide(range, value, move |value: f32| {
                    Message::StudioChange(change(value))
                })
                .step(0.5_f32)
                .into()
            } else {
                style::progress(range, value)
            };
            column![
                row![
                    text(label).size(style::SMALL).width(Length::Fill),
                    text(shown).size(style::SMALL).font(style::MEDIUM)
                ],
                control
            ]
            .spacing(4)
            .into()
        };
        let remove = |label| {
            style::wide_action(label, style::danger)
                .on_press_maybe(idle.then_some(Message::StudioDelete))
        };
        let seconds = |ns: u64| ns as f64 / 1e9;
        match self.studio.selected {
            Selected::Part(index) => {
                let Some(clip) = project.clips.get(index) else {
                    return space().into();
                };
                let count = project.clips.len();
                let length = precise(seconds(clip.source_out_ns - clip.source_in_ns));
                let mut panel = column![
                    heading(
                        if count == 1 {
                            "Video".into()
                        } else {
                            format!("Part {} of {count}", index + 1)
                        },
                        format!("{length} long. Drag the ends of the film to trim it."),
                    ),
                    stepper("Starts at", seconds(clip.source_in_ns), true, idle),
                    stepper("Ends at", seconds(clip.source_out_ns), false, idle),
                ]
                .spacing(18);
                if count > 1 {
                    let order = |icon, label: &'static str, offset: isize, able: bool| {
                        style::tip(
                            style::wide_icon_action(icon, style::secondary, style::body)
                                .on_press_maybe(
                                    (idle && able).then_some(Message::StudioMovePart(offset)),
                                ),
                            label,
                            Position::Top,
                        )
                    };
                    panel = panel
                        .push(
                            row![
                                order(style::LEFT, "Move earlier", -1, index > 0),
                                order(style::RIGHT, "Move later", 1, index + 1 < count),
                            ]
                            .spacing(style::NEAR),
                        )
                        .push(remove("Remove this part"));
                }
                panel.into()
            }
            Selected::Sound(stream) => {
                let Some(track) = project
                    .audio_tracks
                    .iter()
                    .find(|track| track.stream == stream)
                else {
                    return space().into();
                };
                let mut panel = column![
                    heading(
                        track.title.clone(),
                        "Applies to the whole video.".to_owned()
                    ),
                    slider(
                        "Volume",
                        format!("{}%", track.volume),
                        0.0..=200.0,
                        f32::from(track.volume),
                        |value| Change::Volume(value as u8),
                    ),
                    style::wide_action(
                        if track.muted { "Unmute" } else { "Mute" },
                        style::secondary
                    )
                    .on_press_maybe(idle.then_some(Message::StudioTrackMute(stream, !track.muted))),
                ]
                .spacing(18);
                if let Some(error) = &self.studio.media_error {
                    panel = panel.push(style::note(error.as_str()));
                }
                panel.into()
            }
            Selected::Overlay(index) => match project.creative.overlays.get(index) {
                Some(Overlay::Text(title)) => {
                    let height = self.studio.video().1.max(1) as f32;
                    let size = f32::from(title.font_size) / height * 100.0;
                    column![
                        heading(
                            "Text".into(),
                            "Drag it on the video to place it.".to_owned()
                        ),
                        style::input("Your text", &title.text).on_input_maybe(
                            idle.then_some(|text| Message::StudioChange(Change::Text(text)))
                        ),
                        slider("Size", format!("{size:.0}%"), 2.0..=30.0, size, |value| {
                            Change::TextSize((value * 10.0) as u16)
                        }),
                        remove("Remove text"),
                    ]
                    .spacing(18)
                    .into()
                }
                Some(Overlay::Image(picture)) => column![
                    heading(
                        "Picture".into(),
                        "Drag it on the video to place it.".to_owned()
                    ),
                    slider(
                        "Size",
                        format!("{}%", picture.width / 100),
                        2.0..=100.0,
                        f32::from(picture.width) / 100.0,
                        |value| Change::Width((value * 100.0) as u16),
                    ),
                    slider(
                        "Opacity",
                        format!("{}%", picture.opacity),
                        5.0..=100.0,
                        f32::from(picture.opacity),
                        |value| Change::Opacity(value as u8),
                    ),
                    remove("Remove picture"),
                ]
                .spacing(18)
                .into(),
                None => space().into(),
            },
            Selected::Music => {
                let Some(audio) = &project.creative.background_audio else {
                    return space().into();
                };
                let longest = (seconds(audio.source_out_ns - audio.source_in_ns) / 2.0).min(10.0);
                let fade = |label, value: u64, change| {
                    let value = seconds(value) as f32;
                    let range = 0.0..=(longest as f32).max(0.5);
                    slider(label, format!("{value:.1} s"), range, value, change)
                };
                column![
                    heading(
                        "Music".into(),
                        "Drag its ends on the timeline to choose when it plays.".to_owned()
                    ),
                    fade("Fade in", audio.fade_in_ns, |value| {
                        Change::FadeIn((f64::from(value) * 1e9) as u64)
                    }),
                    fade("Fade out", audio.fade_out_ns, |value| {
                        Change::FadeOut((f64::from(value) * 1e9) as u64)
                    }),
                    remove("Remove music"),
                ]
                .spacing(18)
                .into()
            }
        }
    }
}

/// A time in the source with buttons that move it by a tenth of a second.
fn stepper<'a>(label: &'static str, value: f64, start: bool, idle: bool) -> Element<'a, Message> {
    let step = |icon, hint: &'static str, step_ns| {
        style::icon_button(
            icon,
            hint,
            style::body,
            idle.then_some(Message::StudioNudge(start, step_ns)),
        )
    };
    row![
        text(label).size(style::SMALL).width(Length::Fill),
        container(
            row![
                step(style::MINUS, "A tenth of a second earlier", -100_000_000),
                text(precise(value))
                    .size(style::SMALL)
                    .font(style::MEDIUM)
                    .width(58)
                    .center(),
                step(style::PLUS, "A tenth of a second later", 100_000_000),
            ]
            .align_y(Alignment::Center)
        )
        .style(|theme: &iced::Theme| {
            style::filled_shape(
                theme.extended_palette().background.neutral.color,
                style::PILL,
            )
        }),
    ]
    .align_y(Alignment::Center)
    .into()
}

/// Move music, or cut its start or end, without running past the file.
fn place_music(audio: &mut BackgroundAudio, start: u64, end: u64, file_ns: u64) {
    let old_end = audio.position_ns + audio.source_out_ns - audio.source_in_ns;
    if start != audio.position_ns && end == old_end {
        // Pulled at its start: what is heard later stays where it is.
        let earliest = audio.position_ns.saturating_sub(audio.source_in_ns);
        let start = start.max(earliest);
        audio.source_in_ns = audio.source_in_ns + start - audio.position_ns;
        audio.position_ns = start;
    } else {
        audio.position_ns = start;
        audio.source_out_ns = (audio.source_in_ns + end - start).min(file_ns);
    }
    let length = audio.source_out_ns - audio.source_in_ns;
    audio.fade_in_ns = audio.fade_in_ns.min(length / 2);
    audio.fade_out_ns = audio.fade_out_ns.min(length / 2);
}

fn apply(project: &mut Project, selected: Selected, change: Change, video_height: u32) {
    let creative = &mut project.creative;
    match selected {
        Selected::Sound(stream) => {
            if let Change::Volume(volume) = change
                && let Some(track) = project
                    .audio_tracks
                    .iter_mut()
                    .find(|track| track.stream == stream)
            {
                track.volume = volume;
            }
        }
        Selected::Overlay(index) => match (creative.overlays.get_mut(index), change) {
            (Some(Overlay::Text(title)), Change::Text(text)) => title.text = text,
            (Some(Overlay::Text(title)), Change::TextSize(size)) => {
                let pixels = u32::from(size) * video_height / 1000;
                title.font_size = pixels.clamp(1, 512) as u16;
            }
            (Some(Overlay::Image(image)), Change::Width(width)) => {
                image.width = width.clamp(1, 10_000);
            }
            (Some(Overlay::Image(image)), Change::Opacity(opacity)) => {
                image.opacity = opacity.min(100);
            }
            _ => {}
        },
        Selected::Music => {
            if let Some(audio) = &mut creative.background_audio {
                let length = audio.source_out_ns - audio.source_in_ns;
                match change {
                    Change::FadeIn(fade) => audio.fade_in_ns = fade.min(length / 2),
                    Change::FadeOut(fade) => audio.fade_out_ns = fade.min(length / 2),
                    _ => {}
                }
            }
        }
        Selected::Part(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_keeps_its_place_when_cut_and_never_runs_past_its_file() {
        let music = BackgroundAudio {
            path: "song.ogg".into(),
            position_ns: 100,
            source_in_ns: 50,
            source_out_ns: 250,
            fade_in_ns: 90,
            fade_out_ns: 0,
        };
        let placed = |start, end| {
            let mut music = music.clone();
            place_music(&mut music, start, end, 400);
            (music.position_ns, music.source_in_ns, music.source_out_ns)
        };
        assert_eq!(placed(140, 340), (140, 50, 250), "moved");
        assert_eq!(placed(160, 300), (160, 110, 250), "cut at its start");
        assert_eq!(placed(20, 300), (50, 0, 250), "only 50 were hidden");
        assert_eq!(placed(100, 900), (100, 50, 400), "the file ends at 400");
        let mut short = music.clone();
        place_music(&mut short, 100, 200, 400);
        assert_eq!(short.fade_in_ns, 50);
    }

    #[test]
    fn a_real_clip_shows_its_film_and_the_sound_of_each_track() {
        let dir = std::env::temp_dir().join(format!(
            "lith-studio-media-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("clip.mp4");
        let mut command = tokio::process::Command::new("ffmpeg");
        command
            .args("-v error -f lavfi -i testsrc=s=320x180:r=30:d=4".split(' '))
            .args("-f lavfi -i sine=d=4 -f lavfi -i anullsrc=d=4".split(' '))
            .args("-map 0:v -map 1:a -map 2:a -c:v libx264 -g 30 -c:a aac -shortest".split(' '))
            .arg(&path);
        let output = crate::platform::media_output(&mut command, Duration::from_secs(20)).unwrap();
        assert!(output.status.success(), "{output:?}");
        let length = library::duration_ns(&path).unwrap();
        let project = Project::open_or_create(path, length).unwrap();
        let (film, waves, error) = load_media(&project).unwrap();
        assert_eq!(error, None);
        assert!(film.len() > 4, "{} frames", film.len());
        assert_eq!(waves.len(), 2);
        let loudest = |peaks: &[f32]| {
            peaks
                .iter()
                .fold(0.0_f32, |loudest, peak| loudest.max(*peak))
        };
        assert!(loudest(&waves[0].1) > loudest(&waves[1].1));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
