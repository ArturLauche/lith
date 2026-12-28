//! Shared look of every page: type scale, colors, icons and styled widgets.

use super::Message;
use iced::font::{Font, Weight};
use iced::widget::{
    Button, Checkbox, PickList, Slider, Svg, TextInput, button, checkbox, column, container,
    pick_list, progress_bar, row, rule, scrollable, slider, svg, text, text_input,
};
use iced::{Alignment, Border, Color, Element, Length, Theme, border, overlay::menu};
use std::borrow::Borrow;
use std::ops::RangeInclusive;

pub const TITLE: f32 = 26.0;
pub const SECTION: f32 = 19.0;
pub const BODY: f32 = 14.0;
pub const SMALL: f32 = 13.0;
pub const TINY: f32 = 11.0;
pub const RADIUS: f32 = 5.0;
/// Bold rather than semibold: many system sans families ship no semibold face.
pub const STRONG: Font = Font {
    weight: Weight::Bold,
    ..Font::DEFAULT
};

/// Page outlines are the reference drawing's own path data, one viewBox per icon.
macro_rules! icon {
    ($name:ident, $view:literal, $body:literal) => {
        pub const $name: &[u8] = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox=""#,
            $view,
            r##"" fill="none" stroke="#fff" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">"##,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}
icon!(
    LOGO,
    "23 66 24 24",
    r#"<path stroke-width="2" stroke-linecap="butt" stroke-linejoin="miter" d="M24 72h17v17H24z M29 67h17v17"/>"#
);
icon!(
    OVERVIEW,
    "25 157 22 22",
    r#"<path d="M28 166l8-7 8 7v11H28z"/>"#
);
icon!(
    CLIPS,
    "25 202.5 22 22",
    r#"<rect x="28" y="207" width="16" height="13" rx="2"/><path d="M34 207v13 M38 207v13 M28 213h16"/>"#
);
icon!(
    GAMES,
    "25 246 22 22",
    r#"<path d="M28 252h16v13H28z M32 249h8"/>"#
);
icon!(
    RECORDING,
    "25 296 22 22",
    r#"<circle cx="36" cy="307" r="8"/><path d="M36 303v8m-4-4h8"/>"#
);
icon!(
    SETTINGS,
    "25 648 22 22",
    r#"<path d="M28 659h16m-12-5v10m8-10v10"/>"#
);
icon!(
    DIAGNOSTICS,
    "25 695 22 22",
    r#"<path d="M28 699h16v14H28z M31 706h3l2-4 3 8 2-4h3"/>"#
);
icon!(
    STAR,
    "0 0 22 22",
    r##"<path fill="#fff" d="M11 3l2.5 5.2 5.7.8-4.1 4 1 5.7-5.1-2.7-5.1 2.7 1-5.7-4.1-4 5.7-.8z"/>"##
);

pub fn icon<'a>(data: &'static [u8], size: f32, color: fn(&Theme) -> Color) -> Svg<'a> {
    svg(svg::Handle::from_memory(data))
        .width(size)
        .height(size)
        .style(move |theme, _| svg::Style {
            color: Some(color(theme)),
        })
}

pub fn accent(theme: &Theme) -> Color {
    theme.palette().primary
}

pub fn muted(theme: &Theme) -> Color {
    theme.extended_palette().secondary.base.color
}

pub fn success(theme: &Theme) -> Color {
    theme.palette().success
}

pub fn warning(theme: &Theme) -> Color {
    theme.palette().warning
}

pub fn failure(theme: &Theme) -> Color {
    theme.palette().danger
}

fn outline(color: Color) -> Border {
    border::rounded(RADIUS).width(1).color(color)
}

pub fn title<'a>(label: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(label).size(TITLE).font(STRONG)
}

pub fn section<'a>(label: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(label).size(SECTION).font(STRONG)
}

/// Muted supporting text.
pub fn note<'a>(label: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(label).size(SMALL).style(|theme| text::Style {
        color: Some(muted(theme)),
    })
}

pub fn header<'a>(
    heading: impl text::IntoFragment<'a>,
    subtitle: impl text::IntoFragment<'a>,
    side: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    row![
        column![title(heading), note(subtitle)]
            .spacing(4)
            .width(Length::Fill),
        side.into(),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .into()
}

/// One labelled setting: explanation on the left and its control on the right when there is room.
pub fn setting<'a>(
    label: &'a str,
    hint: impl text::IntoFragment<'a>,
    control: impl Into<Element<'a, Message>>,
    wide: bool,
) -> Element<'a, Message> {
    let hint = hint.into_fragment();
    let mut description = column![text(label)].spacing(3);
    if !hint.is_empty() {
        description = description.push(note(hint));
    }
    let body: Element<'a, Message> = if wide {
        row![
            description.width(Length::Fill),
            container(control).width(320)
        ]
        .spacing(32)
        .align_y(Alignment::Center)
        .into()
    } else {
        column![description, control.into()].spacing(10).into()
    };
    column![container(body).padding([14, 0]), line()].into()
}

pub fn line<'a>() -> rule::Rule<'a, Theme> {
    rule::horizontal(1).style(rule_style)
}

pub fn vertical_line<'a>() -> rule::Rule<'a, Theme> {
    rule::vertical(1).style(rule_style)
}

fn rule_style(theme: &Theme) -> rule::Style {
    rule::Style {
        color: theme.extended_palette().background.strong.color,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

/// A small status dot.
pub fn dot<'a>(color: fn(&Theme) -> Color) -> Element<'a, Message> {
    container(iced::widget::space())
        .width(9)
        .height(9)
        .style(move |theme| container::Style {
            background: Some(color(theme).into()),
            border: border::rounded(5),
            ..Default::default()
        })
        .into()
}

pub fn surface(theme: &Theme) -> container::Style {
    let background = theme.extended_palette().background;
    container::Style {
        background: Some(background.weak.color.into()),
        border: outline(background.strong.color).rounded(8),
        ..Default::default()
    }
}

/// Label laid over a thumbnail.
pub fn badge(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.palette().background.into()),
        border: border::rounded(3),
        ..Default::default()
    }
}

/// Outline that marks the selected thumbnail.
pub fn selection(theme: &Theme) -> container::Style {
    container::Style {
        border: border::rounded(6).width(2).color(accent(theme)),
        ..Default::default()
    }
}

pub fn scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new().width(6).scroller_width(6)
}

pub fn scroll<'a>(content: impl Into<Element<'a, Message>>) -> scrollable::Scrollable<'a, Message> {
    let vertical = scrollable::Direction::Vertical(scrollbar());
    scrollable(content)
        .direction(vertical)
        .style(|theme: &Theme, status| {
            let background = theme.extended_palette().background;
            let mut style = scrollable::default(theme, status);
            let active = !matches!(status, scrollable::Status::Active { .. });
            for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
                rail.background = None;
                rail.scroller.background = if active {
                    background.strongest.color.into()
                } else {
                    background.stronger.color.into()
                };
            }
            style
        })
}

pub fn action<'a>(
    label: impl text::IntoFragment<'a>,
    style: fn(&Theme, button::Status) -> button::Style,
) -> Button<'a, Message> {
    button(text(label).size(SMALL).wrapping(text::Wrapping::None))
        .padding([8, 14])
        .style(style)
}

fn faded(mut style: button::Style, status: button::Status) -> button::Style {
    if status == button::Status::Disabled {
        style.background = style.background.map(|color| color.scale_alpha(0.4));
        style.text_color = style.text_color.scale_alpha(0.5);
        style.border.color = style.border.color.scale_alpha(0.5);
    }
    style
}

fn pressed_or_hovered(status: button::Status) -> bool {
    matches!(status, button::Status::Hovered | button::Status::Pressed)
}

fn filled(theme: &Theme, status: button::Status, color: Color, text_color: Color) -> button::Style {
    let color = if pressed_or_hovered(status) {
        iced::theme::palette::mix(color, theme.palette().text, 0.2)
    } else {
        color
    };
    faded(
        button::Style {
            background: Some(color.into()),
            text_color,
            border: border::rounded(RADIUS),
            ..Default::default()
        },
        status,
    )
}

pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let pair = theme.extended_palette().primary.base;
    filled(theme, status, pair.color, pair.text)
}

pub fn destructive(theme: &Theme, status: button::Status) -> button::Style {
    let pair = theme.extended_palette().danger.base;
    filled(theme, status, pair.color, pair.text)
}

pub fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let background = theme.extended_palette().background;
    faded(
        button::Style {
            background: pressed_or_hovered(status).then(|| background.neutral.color.into()),
            text_color: theme.palette().text,
            border: outline(background.strongest.color),
            ..Default::default()
        },
        status,
    )
}

/// Outlined button that leads to a destructive step.
pub fn danger(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = secondary(theme, status);
    style.text_color = failure(theme);
    faded(style, status)
}

/// The chosen option in a row of buttons.
pub fn chosen(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = secondary(theme, status);
    style.background = Some(theme.extended_palette().background.neutral.color.into());
    style.border.color = accent(theme);
    style
}

pub fn link(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: if pressed_or_hovered(status) {
            theme.palette().text
        } else {
            accent(theme)
        },
        ..Default::default()
    }
}

/// Unframed clickable content such as cards and list rows.
pub fn plain(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        text_color: if pressed_or_hovered(status) {
            accent(theme)
        } else {
            theme.palette().text
        },
        ..Default::default()
    }
}

pub fn nav(theme: &Theme, status: button::Status, active: bool) -> button::Style {
    let background = theme.extended_palette().background;
    button::Style {
        background: if active {
            Some(background.neutral.color.into())
        } else {
            pressed_or_hovered(status).then(|| background.weak.color.into())
        },
        text_color: theme.palette().text,
        border: border::rounded(RADIUS),
        ..Default::default()
    }
}

pub fn input<'a>(placeholder: &str, value: &str) -> TextInput<'a, Message> {
    text_input(placeholder, value)
        .size(SMALL)
        .padding([8, 10])
        .style(|theme: &Theme, status| {
            let palette = theme.extended_palette();
            let disabled = status == text_input::Status::Disabled;
            text_input::Style {
                background: palette.background.weak.color.into(),
                border: outline(match status {
                    text_input::Status::Focused { .. } => accent(theme),
                    text_input::Status::Hovered => palette.background.strongest.color,
                    _ => palette.background.stronger.color,
                }),
                icon: muted(theme),
                placeholder: muted(theme),
                value: if disabled {
                    muted(theme)
                } else {
                    theme.palette().text
                },
                selection: accent(theme).scale_alpha(0.35),
            }
        })
}

pub fn select<'a, T, L, V>(
    options: L,
    selected: Option<V>,
    on_selected: impl Fn(T) -> Message + 'a,
) -> PickList<'a, T, L, V, Message>
where
    T: ToString + PartialEq + Clone + 'a,
    L: Borrow<[T]> + 'a,
    V: Borrow<T> + 'a,
{
    pick_list(options, selected, on_selected)
        .text_size(SMALL)
        .padding([8, 10])
        .style(|theme: &Theme, status| {
            let background = theme.extended_palette().background;
            pick_list::Style {
                text_color: theme.palette().text,
                placeholder_color: muted(theme),
                handle_color: muted(theme),
                background: background.weak.color.into(),
                border: outline(match status {
                    pick_list::Status::Active => background.stronger.color,
                    pick_list::Status::Hovered => background.strongest.color,
                    pick_list::Status::Opened { .. } => accent(theme),
                }),
            }
        })
        .menu_style(|theme| {
            let background = theme.extended_palette().background;
            menu::Style {
                background: background.weak.color.into(),
                border: outline(background.strongest.color),
                text_color: theme.palette().text,
                selected_text_color: theme.palette().text,
                selected_background: background.neutral.color.into(),
                shadow: Default::default(),
            }
        })
}

pub fn check<'a>(checked: bool, label: impl text::IntoFragment<'a>) -> Checkbox<'a, Message> {
    checkbox(checked)
        .label(label)
        .size(16)
        .text_size(SMALL)
        .style(|theme: &Theme, status| {
            let palette = theme.extended_palette();
            let (checked, alpha, edge) = match status {
                checkbox::Status::Active { is_checked } => {
                    (is_checked, 1.0, palette.background.strongest.color)
                }
                checkbox::Status::Hovered { is_checked } => (is_checked, 1.0, accent(theme)),
                checkbox::Status::Disabled { is_checked } => {
                    (is_checked, 0.4, palette.background.strongest.color)
                }
            };
            let fill = if checked {
                accent(theme)
            } else {
                palette.background.weak.color
            };
            checkbox::Style {
                background: fill.scale_alpha(alpha).into(),
                icon_color: palette.primary.base.text,
                border: Border {
                    radius: 3.0.into(),
                    ..outline(if checked { accent(theme) } else { edge }.scale_alpha(alpha))
                },
                text_color: Some(if alpha < 1.0 {
                    muted(theme)
                } else {
                    theme.palette().text
                }),
            }
        })
}

pub fn slide<'a, T>(
    range: RangeInclusive<T>,
    value: T,
    on_change: impl Fn(T) -> Message + 'a,
) -> Slider<'a, T, Message>
where
    T: Copy + From<u8> + PartialOrd,
{
    slider(range, value, on_change).style(|theme: &Theme, status| {
        let palette = theme.extended_palette();
        slider::Style {
            rail: slider::Rail {
                backgrounds: (
                    accent(theme).into(),
                    palette.background.stronger.color.into(),
                ),
                width: 5.0,
                border: border::rounded(2),
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 7.0 },
                background: if status == slider::Status::Active {
                    accent(theme).into()
                } else {
                    theme.palette().text.into()
                },
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    })
}

pub fn progress<'a>(range: RangeInclusive<f32>, value: f32) -> Element<'a, Message> {
    iced::widget::progress_bar(range, value)
        .girth(5)
        .style(|theme: &Theme| progress_bar::Style {
            background: theme.extended_palette().background.stronger.color.into(),
            bar: accent(theme).into(),
            border: border::rounded(2),
        })
        .into()
}

pub fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 {
        format!("{:.1} GB", bytes / 1e9)
    } else if bytes >= 1e6 {
        format!("{:.1} MB", bytes / 1e6)
    } else {
        format!("{:.0} kB", bytes / 1e3)
    }
}

pub fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Relative age of a Unix timestamp; the standard library cannot resolve the local time zone.
pub fn ago(unix_seconds: u64) -> String {
    let age = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |now| now.as_secs())
        .saturating_sub(unix_seconds);
    match age {
        0..60 => "just now".into(),
        60..3600 => format!("{}m ago", age / 60),
        3600..86400 => format!("{}h ago", age / 3600),
        _ => format!("{}d ago", age / 86400),
    }
}
