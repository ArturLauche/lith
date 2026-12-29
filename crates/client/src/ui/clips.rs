use super::{App, Message, clip_date, clip_name, library, library::Clip, style};
use iced::widget::{column, container, image, row, sensor, stack, text};
use iced::{Alignment, Element, Length};
use std::collections::BTreeMap;
use std::path::Path;

pub(super) const GAP: f32 = 20.0;
/// Name and metadata lines below a thumbnail.
const CAPTION: f32 = 50.0;
const DETAILS: f32 = 300.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GameFilter {
    All,
    Uncategorized,
    Named(String),
}

impl std::fmt::Display for GameFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::All => "All games",
            Self::Uncategorized => "Uncategorized",
            Self::Named(name) => name,
        })
    }
}

impl GameFilter {
    pub(super) fn of(clip: &Clip) -> Self {
        clip.category
            .clone()
            .map_or(Self::Uncategorized, Self::Named)
    }
}

pub(super) struct Game<'a> {
    pub filter: GameFilter,
    pub count: usize,
    pub size: u64,
    pub latest: &'a Clip,
}

/// Clips by category, most recently used first. `clips` must be newest first.
pub(super) fn games(clips: &[Clip]) -> Vec<Game<'_>> {
    let mut groups: BTreeMap<Option<&str>, Game<'_>> = BTreeMap::new();
    for clip in clips {
        let game = groups.entry(clip.category.as_deref()).or_insert(Game {
            filter: GameFilter::of(clip),
            count: 0,
            size: 0,
            latest: clip,
        });
        game.count += 1;
        game.size += clip.size;
    }
    let mut games: Vec<_> = groups.into_values().collect();
    games.sort_by_key(|game| std::cmp::Reverse(game.latest.date));
    games
}

fn filter<'a>(
    clips: &'a [Clip],
    search: &str,
    game: &GameFilter,
    favorites: bool,
    sort: &str,
) -> Vec<&'a Clip> {
    let query = search.to_lowercase();
    let mut clips: Vec<_> = clips
        .iter()
        .filter(|clip| {
            (!favorites || clip.favorite)
                && (*game == GameFilter::All || *game == GameFilter::of(clip))
                && (clip_name(&clip.path).to_lowercase().contains(&query)
                    || clip
                        .category
                        .as_deref()
                        .is_some_and(|category| category.to_lowercase().contains(&query)))
        })
        .collect();
    match sort {
        "Oldest" => clips.reverse(),
        "Name" => clips.sort_by_cached_key(|clip| clip_name(&clip.path).to_lowercase()),
        "Largest" => clips.sort_by_key(|clip| std::cmp::Reverse(clip.size)),
        _ => {}
    }
    clips
}

pub(super) fn card_width(width: f32, columns: usize) -> f32 {
    ((width - GAP * (columns - 1) as f32) / columns as f32).floor()
}

fn column_count(width: f32) -> usize {
    (((width + GAP) / (200.0 + GAP)) as usize).max(1)
}

impl App {
    pub(super) fn filtered_clips(&self) -> Vec<&Clip> {
        filter(
            &self.clips,
            &self.search,
            &self.game,
            self.favorites_only,
            &self.sort,
        )
    }

    /// Whether the details pane fits beside the grid instead of replacing it.
    fn split_details(&self) -> bool {
        self.content_width() >= 700.0
    }

    /// Width available to the grid, without its scrollbar.
    fn grid_width(&self) -> f32 {
        self.content_width()
            - 14.0
            - if self.selected.is_some() && self.split_details() {
                DETAILS + 28.0
            } else {
                0.0
            }
    }

    pub(super) fn grid_columns(&self) -> usize {
        column_count(self.grid_width())
    }

    /// Scroll offset of the row that holds a clip.
    pub(super) fn grid_offset(&self, index: usize) -> f32 {
        let columns = self.grid_columns();
        let thumbnail = card_width(self.grid_width(), columns) * 9.0 / 16.0;
        (index / columns) as f32 * (thumbnail + CAPTION + GAP)
    }

    /// A 16:9 preview that asks for its image only while it is on screen.
    fn thumbnail(&self, path: &Path, width: f32) -> Element<'_, Message> {
        let height = width * 9.0 / 16.0;
        let content: Element<'_, Message> = match self.previews.get(path) {
            Some(Ok(preview)) => image(preview.image.clone())
                .width(width)
                .height(height)
                .border_radius(6)
                .into(),
            state => container(
                style::note(if state.is_some() && width > 120.0 {
                    "Preview unavailable"
                } else {
                    ""
                })
                .size(style::TINY),
            )
            .center_x(width)
            .center_y(height)
            .style(style::surface)
            .into(),
        };
        sensor(content)
            .key(path.to_owned())
            .on_show({
                let path = path.to_owned();
                move |_| Message::ThumbnailShown(path.clone())
            })
            .on_hide(Message::ThumbnailHidden(path.to_owned()))
            .into()
    }

    pub(super) fn clip_card(&self, clip: &Clip, width: f32) -> Element<'_, Message> {
        let height = width * 9.0 / 16.0;
        let mut layers = stack![self.thumbnail(&clip.path, width)];
        if let Some(Ok(preview)) = self.previews.get(&clip.path)
            && let Some(seconds) = preview.seconds
        {
            layers = layers.push(
                container(
                    container(text(style::clock(seconds)).size(style::TINY))
                        .padding([3, 8])
                        .style(style::badge),
                )
                .padding(9)
                .align_right(width)
                .align_bottom(height),
            );
        }
        if clip.favorite {
            layers = layers.push(
                container(
                    container(style::icon(style::STAR, 13.0, style::accent))
                        .padding(4)
                        .style(style::badge),
                )
                .padding(9)
                .align_right(width),
            );
        }
        if self.tab == super::Tab::Clips && self.selected.as_ref() == Some(&clip.path) {
            layers = layers.push(
                container(iced::widget::space())
                    .width(width)
                    .height(height)
                    .style(style::selection),
            );
        }
        let one_line = |content| container(content).width(width).clip(true);
        let details = format!(
            "{}{} · {}",
            clip.category
                .as_ref()
                .map_or_else(String::new, |category| format!("{category} · ")),
            style::ago(clip.date),
            style::size(clip.size),
        );
        iced::widget::button(
            column![
                layers,
                column![
                    one_line(text(clip_stem(&clip.path)).wrapping(text::Wrapping::None)),
                    one_line(style::note(details).wrapping(text::Wrapping::None)),
                ]
                .spacing(3),
            ]
            .spacing(9),
        )
        .padding(0)
        .width(width)
        .height(height + CAPTION)
        .style(style::plain)
        .on_press(Message::Select(clip.path.clone()))
        .into()
    }

    pub(super) fn clips_view(&self) -> Element<'_, Message> {
        let clips = self.filtered_clips();
        let split = self.split_details();
        let folder = style::action("Open folder", style::secondary)
            .on_press(Message::Open(self.prefs.settings.output.clone()));
        let total: u64 = clips.iter().map(|clip| clip.size).sum();
        let header = style::header(
            "Clips",
            if self.loading && self.clips.is_empty() {
                "Loading clips…".into()
            } else {
                format!(
                    "{} clip{} · {}",
                    clips.len(),
                    if clips.len() == 1 { "" } else { "s" },
                    style::size(total)
                )
            },
            folder,
        );

        let details = self
            .selected
            .as_ref()
            .and_then(|path| self.clips.iter().find(|clip| &clip.path == path));
        if let Some(clip) = details
            && !split
        {
            return column![
                header,
                style::scroll(
                    container(self.details(clip, self.content_width() - 14.0)).padding(
                        iced::Padding {
                            right: 14.0,
                            ..Default::default()
                        }
                    )
                )
                .height(Length::Fill),
            ]
            .spacing(20)
            .into();
        }

        let search = style::input("Search clips", &self.search)
            .id("clip-search")
            .on_input(Message::Search);
        let mut options = vec![GameFilter::All];
        options.extend(games(&self.clips).into_iter().map(|game| game.filter));
        let filters = row![
            style::select(options, Some(&self.game), Message::Game).width(150),
            style::select(
                ["Newest", "Oldest", "Name", "Largest"],
                Some(self.sort.as_str()),
                |sort| Message::Sort(sort.into())
            )
            .width(100),
            style::check(self.favorites_only, "Favorites").on_toggle(Message::FavoritesOnly),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let toolbar: Element<'_, Message> = if split {
            row![search, filters].spacing(12).into()
        } else {
            column![search, filters].spacing(12).into()
        };

        let grid: Element<'_, Message> = if clips.is_empty() {
            style::note(if self.loading {
                "Loading clips…"
            } else if self.clips.is_empty() {
                "No clips yet. Saved replays in your output folder appear here."
            } else {
                "No clips match this search and filter."
            })
            .into()
        } else {
            let width = card_width(self.grid_width(), self.grid_columns());
            let mut grid = column![
                row(clips
                    .iter()
                    .take(self.visible_clips)
                    .map(|clip| self.clip_card(clip, width)))
                .spacing(GAP)
                .wrap()
                .vertical_spacing(GAP)
            ]
            .spacing(GAP);
            if clips.len() > self.visible_clips {
                grid = grid.push(
                    style::action("Show more clips", style::secondary).on_press(Message::MoreClips),
                );
            }
            style::scroll(grid)
                .id("clip-grid")
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        };
        let mut panes = row![container(grid).width(Length::Fill)]
            .spacing(14)
            .height(Length::Fill);
        if let Some(clip) = details {
            panes = panes.push(style::vertical_line()).push(
                style::scroll(container(self.details(clip, DETAILS - 14.0)).padding(
                    iced::Padding {
                        right: 14.0,
                        ..Default::default()
                    },
                ))
                .width(DETAILS)
                .height(Length::Fill),
            );
        }
        column![header, toolbar, panes].spacing(20).into()
    }

    fn details<'a>(&'a self, clip: &'a Clip, width: f32) -> Element<'a, Message> {
        let path = &clip.path;
        let idle = !self.acting && !self.loading;
        let info = match self.previews.get(path) {
            Some(Ok(preview)) => preview.info.clone(),
            Some(Err(error)) => format!("Preview unavailable: {error}"),
            None => "Loading preview…".into(),
        };
        let summary = column![
            text(clip_name(path))
                .size(16)
                .font(style::STRONG)
                .wrapping(text::Wrapping::WordOrGlyph),
            style::note(info),
            style::note(format!("{} · {}", style::size(clip.size), clip_date(clip))),
            style::note(clip.category.as_deref().unwrap_or("Uncategorized")),
        ]
        .spacing(4);
        let open = row![
            style::action("Open", style::primary).on_press(Message::Open(path.clone())),
            style::action("Edit", style::secondary)
                .on_press_maybe(idle.then(|| Message::EditClip(path.clone()))),
            style::action("Show folder", style::secondary)
                .on_press(Message::Open(self.prefs.settings.output.clone())),
        ]
        .spacing(8);

        let can_rename = idle && !self.confirm_delete && library::valid_name(&self.rename);
        let rename = column![
            text("Name"),
            row![
                style::input("Clip name", &self.rename)
                    .on_input(Message::RenameText)
                    .on_submit_maybe(can_rename.then_some(Message::Rename)),
                style::action("Rename", style::secondary)
                    .on_press_maybe(can_rename.then_some(Message::Rename)),
            ]
            .spacing(8),
        ]
        .spacing(8);

        let set_category = (idle && !self.category.trim().is_empty())
            .then(|| Message::SetCategory(Some(self.category.clone())));
        let category = column![
            text("Game category"),
            row![
                style::input("Up to 64 characters", &self.category)
                    .on_input(Message::CategoryText)
                    .on_submit_maybe(set_category.clone()),
                style::action("Set", style::secondary).on_press_maybe(set_category),
            ]
            .spacing(8),
            style::action("Clear manual category", style::link)
                .padding(0)
                .on_press_maybe(idle.then_some(Message::SetCategory(None))),
        ]
        .spacing(8);

        let export = column![
            text("Smart Export"),
            style::note("A compressed copy that stays below a file size."),
            row![
                style::input("Size in MB", &self.export_target).on_input(Message::ExportTarget),
                style::select(
                    self.prefs
                        .export_presets
                        .iter()
                        .map(|size| format!("{size} MB"))
                        .collect::<Vec<_>>(),
                    None::<String>,
                    |value| Message::ExportTarget(value.trim_end_matches(" MB").to_owned()),
                )
                .placeholder("Presets"),
            ]
            .spacing(8),
            row![
                style::select(
                    ["Auto", "Hardware", "Software"],
                    Some(self.export_encoder),
                    Message::ExportEncoder,
                )
                .width(Length::Fill),
                style::action("Export copy", style::secondary)
                    .on_press_maybe((idle && !self.confirm_delete).then_some(Message::Compress)),
            ]
            .spacing(8),
        ]
        .spacing(8);

        let delete: Element<'_, Message> = if self.confirm_delete {
            column![
                text("Permanently delete this clip?"),
                row![
                    style::action("Delete permanently", style::destructive)
                        .on_press_maybe(idle.then_some(Message::Delete)),
                    style::action("Cancel", style::secondary).on_press(Message::CancelDelete),
                ]
                .spacing(8),
            ]
            .spacing(8)
            .into()
        } else {
            style::action("Delete clip", style::danger)
                .on_press_maybe(idle.then_some(Message::ConfirmDelete))
                .into()
        };

        column![
            row![
                container(
                    style::action(
                        if clip.favorite {
                            "Remove favorite"
                        } else {
                            "Add to favorites"
                        },
                        style::link
                    )
                    .padding(0)
                    .on_press_maybe(idle.then_some(Message::Favorite(!clip.favorite)))
                )
                .width(Length::Fill),
                style::action("Close", style::link)
                    .padding(0)
                    .on_press(Message::Deselect),
            ],
            self.thumbnail(path, width),
            summary,
            open,
            style::line(),
            rename,
            category,
            style::line(),
            export,
            style::line(),
            delete,
        ]
        .spacing(18)
        .max_width(width)
        .into()
    }

    pub(super) fn games_view(&self) -> Element<'_, Message> {
        let mut list = column![];
        for game in games(&self.clips) {
            list = list
                .push(
                    iced::widget::button(
                        row![
                            self.thumbnail(&game.latest.path, 112.0),
                            column![
                                text(game.filter.to_string()).size(15),
                                style::note(format!(
                                    "{} clip{} · {}",
                                    game.count,
                                    if game.count == 1 { "" } else { "s" },
                                    style::size(game.size),
                                )),
                                style::note(format!("Latest {}", style::ago(game.latest.date))),
                            ]
                            .spacing(3)
                            .width(Length::Fill),
                            text("View clips →").size(style::SMALL),
                        ]
                        .spacing(18)
                        .align_y(Alignment::Center),
                    )
                    .padding([14, 0])
                    .width(Length::Fill)
                    .style(style::plain)
                    .on_press(Message::OpenGame(game.filter)),
                )
                .push(style::line());
        }
        if self.clips.is_empty() {
            list = column![style::note(if self.loading {
                "Loading clips…"
            } else {
                "No clips yet. Saved replays are grouped by game here."
            })];
        }
        column![
            style::header("Games", "Your clips, grouped by game category.", row![]),
            style::setting(
                "Detect games automatically",
                "Newly saved clips are labelled with the running Steam game. Categories you set yourself always win.",
                style::check(self.prefs.auto_game_detection, "Detect games").on_toggle_maybe(
                    (self.ready && !self.saving).then_some(Message::AutoGameDetection)
                ),
                self.wide(),
            ),
            list,
        ]
        .spacing(24)
        .into()
    }
}

fn clip_stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_sorts_and_groups_clips() {
        let dir = std::env::temp_dir().join(format!(
            "lith-clips-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        for (name, size) in [("b", 10), ("a", 30), ("c", 20)] {
            std::fs::write(dir.join(format!("{name}.mp4")), vec![0; size]).unwrap();
        }
        let mut clips = library::scan(&dir).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        clips.sort_by_key(|clip| clip.size);
        for (clip, date) in clips.iter_mut().zip([3, 2, 1]) {
            clip.date = date;
        }
        // Newest first: b (10 bytes), c (20 bytes), a (30 bytes).
        clips[1].category = Some("Quake".into());
        clips[2].category = Some("Quake".into());
        clips[2].favorite = true;
        let names = |search, game: &GameFilter, favorites, sort| -> String {
            filter(&clips, search, game, favorites, sort)
                .iter()
                .map(|clip| clip_stem(&clip.path))
                .collect()
        };
        let all = GameFilter::All;
        assert_eq!(names("", &all, false, "Newest"), "bca");
        assert_eq!(names("", &all, false, "Oldest"), "acb");
        assert_eq!(names("", &all, false, "Name"), "abc");
        assert_eq!(names("", &all, false, "Largest"), "acb");
        assert_eq!(names("quake", &all, false, "Newest"), "ca");
        assert_eq!(names("", &all, true, "Newest"), "a");
        assert_eq!(names("", &GameFilter::Uncategorized, false, "Newest"), "b");
        let quake = GameFilter::Named("Quake".into());
        assert_eq!(names("", &quake, false, "Newest"), "ca");

        let games = games(&clips);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].filter, GameFilter::Uncategorized);
        assert_eq!((games[1].count, games[1].size), (2, 50));
        assert_eq!(clip_stem(&games[1].latest.path), "c");
    }

    #[test]
    fn grid_always_fits_its_width() {
        for width in [150.0, 419.0, 420.0, 430.0, 900.0, 3000.0] {
            let columns = column_count(width);
            let used = card_width(width, columns) * columns as f32 + GAP * (columns - 1) as f32;
            assert!(columns >= 1 && used <= width);
        }
    }
}
