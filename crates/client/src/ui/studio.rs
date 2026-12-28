use super::{App, CreativeAudioField, CreativeField, Message, clip_name, style};
use crate::studio::creative::Overlay;
use crate::studio::playback::PreviewState;
use iced::widget::scrollable::Direction;
use iced::widget::{column, container, image, row, text};
use iced::{Alignment, Element, Length};

impl App {
    pub(super) fn studio_view(&self) -> Element<'_, Message> {
        let Some(project) = &self.project else {
            return column![
                back(),
                style::header(
                    "Studio",
                    if self.studio_loading {
                        "Loading media and project…"
                    } else {
                        "Select a clip from the library to begin."
                    },
                    row![],
                ),
            ]
            .spacing(14)
            .into();
        };
        let duration = project.timeline_duration_ns() as f64 / 1_000_000_000.0;
        let current = self.studio_seek_ns as f64 / 1_000_000_000.0;
        let selected = project.clips.get(self.studio_selected_clip);
        let selected_active = selected.is_some_and(|clip| {
            let end = clip.position_ns + clip.source_out_ns - clip.source_in_ns;
            self.studio_seek_ns > clip.position_ns && self.studio_seek_ns < end
        });
        let player_frame = self
            .studio_player_status
            .as_ref()
            .and_then(|status| status.frame.as_ref());
        let preview: Element<'_, Message> = if let Some(frame) = player_frame {
            image(image::Handle::from_rgba(
                frame.width,
                frame.height,
                frame.rgba.clone(),
            ))
            .width(Length::Fill)
            .height(Length::Shrink)
            .into()
        } else {
            match &self.studio_preview {
                Some(Ok(preview)) => image(preview.image.clone())
                    .width(Length::Fill)
                    .height(Length::Shrink)
                    .into(),
                Some(Err(error)) => style::note(format!("Preview unavailable: {error}")).into(),
                None if self.studio_preview_rendering => {
                    style::note("Preparing timeline preview…").into()
                }
                None if self.studio_loading => style::note("Loading preview…").into(),
                None if project.timeline_to_source_ns(self.studio_seek_ns).is_none() => {
                    style::note("Playhead is in a timeline gap.").into()
                }
                None => style::note("Preview unavailable.").into(),
            }
        };
        let waveform: Element<'_, Message> = self.studio_waveform.as_ref().map_or_else(
            || {
                style::note(
                    self.studio_waveform_error
                        .as_deref()
                        .unwrap_or("No audio waveform available"),
                )
                .into()
            },
            |handle| {
                image(handle.clone())
                    .width(Length::Fill)
                    .height(Length::Fixed(crate::studio::WAVEFORM_HEIGHT as f32))
                    .into()
            },
        );
        let level = |volume: u8, on_change: Box<dyn Fn(u8) -> Message>| -> Element<'_, Message> {
            let label = style::note(format!("{volume}%")).width(44);
            if self.studio_saving {
                label.into()
            } else {
                row![style::slide(0..=200, volume, on_change), label]
                    .spacing(12)
                    .align_y(Alignment::Center)
                    .into()
            }
        };
        let mut mix = column![].spacing(12);
        for track in &project.audio_tracks {
            let stream = track.stream;
            mix = mix.push(
                row![
                    container(
                        style::check(track.muted, format!("Mute {}", track.title)).on_toggle_maybe(
                            (!self.studio_saving)
                                .then_some(move |muted| Message::StudioTrackMute(stream, muted))
                        )
                    )
                    .width(180),
                    level(
                        track.volume,
                        Box::new(move |volume| Message::StudioTrackVolume(stream, volume))
                    ),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        mix = mix.push(
            row![
                text("Master volume").size(style::SMALL).width(180),
                level(project.master_volume, Box::new(Message::StudioMasterVolume)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );

        let editable = !self.studio_saving && !self.studio_rendering;
        let seconds = |value: u64| format!("{:.3}", value as f64 / 1e9);
        let overlay_field = |index: usize, label: &'static str, value: &str, field| {
            labelled(
                label,
                style::input(label, value).on_input_maybe(
                    editable.then_some(move |v| Message::StudioEditOverlay(index, field, v)),
                ),
            )
        };
        let mut overlays = column![].spacing(16);
        for (index, overlay) in project.creative.overlays.iter().enumerate() {
            let (kind, content, [start, end], [x, y], mut numbers) = match overlay {
                Overlay::Image(item) => (
                    "Image",
                    overlay_field(
                        index,
                        "File path",
                        &item.path.to_string_lossy(),
                        CreativeField::Path,
                    ),
                    [item.start_ns, item.end_ns],
                    [item.x.to_string(), item.y.to_string()],
                    row![
                        overlay_field(
                            index,
                            "Width (1–10000)",
                            &item.width.to_string(),
                            CreativeField::Width
                        ),
                        overlay_field(
                            index,
                            "Opacity (0–100)",
                            &item.opacity.to_string(),
                            CreativeField::Opacity
                        ),
                    ],
                ),
                Overlay::Text(item) => (
                    "Text",
                    overlay_field(index, "Text", &item.text, CreativeField::Text),
                    [item.start_ns, item.end_ns],
                    [item.x.to_string(), item.y.to_string()],
                    row![overlay_field(
                        index,
                        "Font size (1–512)",
                        &item.font_size.to_string(),
                        CreativeField::FontSize
                    )],
                ),
            };
            numbers = numbers
                .push(overlay_field(index, "X (0–10000)", &x, CreativeField::X))
                .push(overlay_field(index, "Y (0–10000)", &y, CreativeField::Y));
            overlays = overlays.push(
                column![
                    row![
                        text(format!("{kind} overlay {}", index + 1)).width(Length::Fill),
                        style::action("Remove", style::link)
                            .padding(0)
                            .on_press_maybe(
                                editable.then_some(Message::StudioRemoveOverlay(index))
                            ),
                    ],
                    content,
                    row![
                        overlay_field(
                            index,
                            "Start (seconds)",
                            &seconds(start),
                            CreativeField::Start
                        ),
                        overlay_field(index, "End (seconds)", &seconds(end), CreativeField::End),
                    ]
                    .spacing(8),
                    numbers.spacing(8),
                    style::line(),
                ]
                .spacing(10),
            );
        }
        let background_audio: Element<'_, Message> = if let Some(audio) =
            &project.creative.background_audio
        {
            let field = |label: &'static str, value: &str, field| {
                labelled(
                    label,
                    style::input(label, value).on_input_maybe(
                        editable.then_some(move |v| Message::StudioEditBackgroundAudio(field, v)),
                    ),
                )
            };
            column![
                field(
                    "File path",
                    &audio.path.to_string_lossy(),
                    CreativeAudioField::Path
                ),
                row![
                    field(
                        "Position (seconds)",
                        &seconds(audio.position_ns),
                        CreativeAudioField::Position
                    ),
                    field(
                        "Trim in",
                        &seconds(audio.source_in_ns),
                        CreativeAudioField::SourceIn
                    ),
                    field(
                        "Trim out",
                        &seconds(audio.source_out_ns),
                        CreativeAudioField::SourceOut
                    ),
                ]
                .spacing(8),
                row![
                    field(
                        "Fade in (seconds)",
                        &seconds(audio.fade_in_ns),
                        CreativeAudioField::FadeIn
                    ),
                    field(
                        "Fade out (seconds)",
                        &seconds(audio.fade_out_ns),
                        CreativeAudioField::FadeOut
                    ),
                ]
                .spacing(8),
                style::action("Remove audio", style::danger)
                    .on_press_maybe(editable.then_some(Message::StudioClearBackgroundAudio)),
            ]
            .spacing(10)
            .into()
        } else {
            style::note("No background audio imported.").into()
        };
        let mut ordered = project.clips.iter().enumerate().collect::<Vec<_>>();
        ordered.sort_by_key(|(_, clip)| clip.position_ns);
        let mut timeline = row![].spacing(6);
        let mut end_ns = 0;
        for (index, clip) in ordered {
            if clip.position_ns > end_ns {
                let gap_width = (((clip.position_ns - end_ns) as f64 / 1e9)
                    * 30.0
                    * f64::from(self.studio_zoom))
                .clamp(28.0, 180.0) as f32;
                timeline = timeline.push(
                    container(style::note("Gap").size(style::TINY))
                        .width(Length::Fixed(gap_width))
                        .padding(10),
                );
            }
            let clip_duration = clip.source_out_ns - clip.source_in_ns;
            let clip_width = ((clip_duration as f64 / 1e9) * 30.0 * f64::from(self.studio_zoom))
                .clamp(64.0, 360.0) as f32;
            timeline = timeline.push(
                style::action(
                    format!(
                        "Clip {} · {:.2}s–{:.2}s",
                        index + 1,
                        clip.source_in_ns as f64 / 1e9,
                        clip.source_out_ns as f64 / 1e9,
                    ),
                    if index == self.studio_selected_clip {
                        style::chosen
                    } else {
                        style::secondary
                    },
                )
                .padding([14, 12])
                .clip(true)
                .width(Length::Fixed(clip_width))
                .on_press(Message::StudioSelectClip(index)),
            );
            end_ns = end_ns.max(clip.position_ns + clip_duration);
        }
        // The bottom padding keeps the scrollbar off the clips.
        let timeline = style::scroll(container(timeline).padding(iced::Padding {
            bottom: 14.0,
            ..Default::default()
        }))
        .direction(Direction::Horizontal(style::scrollbar()))
        .width(Length::Fill);
        let edit = |label, enabled: bool, message| {
            style::action(label, style::secondary)
                .on_press_maybe((enabled && editable).then_some(message))
        };
        let tools = row![
            edit("Split at playhead", selected_active, Message::StudioSplit),
            edit(
                "Move left",
                self.studio_selected_clip > 0,
                Message::StudioMoveClip(-1)
            ),
            edit(
                "Move right",
                self.studio_selected_clip + 1 < project.clips.len(),
                Message::StudioMoveClip(1)
            ),
            edit("Undo", !self.studio_undo.is_empty(), Message::StudioUndo),
            edit("Redo", !self.studio_redo.is_empty(), Message::StudioRedo),
            style::action("Delete selected", style::danger).on_press_maybe(
                (selected.is_some() && editable).then_some(Message::StudioDeleteClip)
            ),
        ]
        .spacing(8)
        .wrap()
        .vertical_spacing(8);

        let state = self
            .studio_player_status
            .as_ref()
            .map(|status| &status.state);
        let play = style::action(
            match state {
                Some(PreviewState::Playing) => "Pause",
                _ if self.studio_preview_rendering => "Preparing…",
                _ => "Play",
            },
            style::secondary,
        )
        .on_press_maybe(
            (!self.studio_preview_rendering || !self.studio_preview_requested)
                .then_some(Message::StudioPlayerToggle),
        );
        let mut player = column![
            container(preview).center_x(Length::Fill).max_width(760),
            row![
                play,
                style::slide(
                    0.0..=duration.max(0.001) as f32,
                    current.min(duration.max(0.001)) as f32,
                    |value: f32| Message::StudioSeek(value as f64),
                )
                .step(0.01_f32)
                .on_release(Message::StudioSeekReleased),
                text(format!("{current:.2}s / {duration:.2}s")).size(style::SMALL),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            style::note(match state {
                Some(PreviewState::Opening) => "Opening preview…",
                Some(PreviewState::Playing) => "Playing",
                Some(PreviewState::Paused) => "Paused",
                Some(PreviewState::Ended) => "Ended",
                Some(PreviewState::Failed(error)) => error,
                Some(PreviewState::Stopped) => "Stopped",
                None if self.studio_preview_requested => "Preview queued…",
                None if self.studio_preview_rendering => "Rendering preview…",
                None => "Preview idle",
            }),
        ]
        .spacing(12);
        if let Some(warning) = self
            .studio_player_status
            .as_ref()
            .and_then(|status| status.audio_warning.as_deref())
        {
            player = player.push(style::note(format!("Audio unavailable: {warning}")));
        }

        let output = row![
            style::action(
                if self.studio_saving {
                    "Saving…"
                } else {
                    "Save project"
                },
                style::secondary
            )
            .on_press_maybe(editable.then_some(Message::StudioSaveTrim)),
            style::action(
                if self.studio_rendering {
                    "Rendering…"
                } else {
                    "Render timeline"
                },
                style::primary
            )
            .on_press_maybe(editable.then_some(Message::StudioRender)),
        ]
        .spacing(8);
        let rendered: Element<'_, Message> = if let Some(path) = &self.studio_rendered {
            style::action("Open rendered clip", style::link)
                .padding(0)
                .on_press(Message::Open(path.clone()))
                .into()
        } else {
            style::note(
                "The project and rendered clips are saved beside the original, which stays unchanged.",
            )
            .into()
        };
        let trim = |label, value: &str, message: fn(String) -> Message| {
            labelled(
                label,
                style::input("Seconds", value)
                    .on_input_maybe((!self.studio_saving).then_some(message)),
            )
        };

        let mut page = column![
            back(),
            style::header("Studio", clip_name(&project.media), output),
            rendered,
            player,
            column![
                row![
                    style::section("Timeline").width(Length::Fill),
                    style::note("Zoom"),
                    style::slide(1..=4, self.studio_zoom, Message::StudioZoom).width(120),
                    style::note(format!("{}×", self.studio_zoom)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                timeline,
                tools,
            ]
            .spacing(14),
            column![
                text(format!(
                    "Trim clip {}, in source seconds",
                    self.studio_selected_clip + 1
                )),
                row![
                    trim("In", &self.trim_in, Message::StudioTrimIn),
                    trim("Out", &self.trim_out, Message::StudioTrimOut),
                ]
                .spacing(8),
                style::note("Save project applies the trim."),
            ]
            .spacing(10),
            style::line(),
            column![
                style::section("Audio"),
                style::note("Waveform of the last saved mix"),
                waveform,
                mix,
            ]
            .spacing(14),
            style::line(),
            column![
                style::section("Overlays and music"),
                style::input("Image or audio file path", &self.studio_creative_path)
                    .on_input_maybe(editable.then_some(Message::StudioCreativePath)),
                row![
                    edit("Add image overlay", true, Message::StudioAddImage),
                    edit(
                        "Add background audio",
                        project.creative.background_audio.is_none(),
                        Message::StudioAddBackgroundAudio
                    ),
                ]
                .spacing(8),
                row![
                    style::input("Text to add", &self.studio_creative_text)
                        .on_input_maybe(editable.then_some(Message::StudioCreativeText)),
                    edit("Add text overlay", true, Message::StudioAddText),
                ]
                .spacing(8),
            ]
            .spacing(12),
        ]
        .spacing(24);
        if !project.creative.overlays.is_empty() {
            page = page.push(overlays);
        }
        page.push(column![text("Background audio"), background_audio].spacing(12))
            .into()
    }
}

fn back<'a>() -> Element<'a, Message> {
    style::action("← Back to clips", style::link)
        .padding(0)
        .on_press(Message::StudioBack)
        .into()
}

fn labelled<'a>(
    label: &'static str,
    input: iced::widget::TextInput<'a, Message>,
) -> Element<'a, Message> {
    column![style::note(label), input]
        .spacing(5)
        .width(Length::Fill)
        .into()
}
