//! Dessin de la page décrite par un plugin ([`View`]) avec les composants et le thème de
//! SSHRUST : le plugin ne choisit ni couleur, ni police, ni image.

use iced::widget::{
    Space, button, checkbox, column, container, pick_list, row, scrollable, text, text_input,
    tooltip,
};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_plugin::api::{ButtonStyle, GridColumn, GridRow, Icon, TextStyle, Tone, UiEvent, View};

use crate::app::Message;
use crate::plugins::{PluginMsg, Run};
use crate::theme::Theme;
use crate::{fonts, icons, ui};

/// Largeur d'un champ de recherche de plugin.
const SEARCH_WIDTH: f32 = 260.0;
/// En dessous, les deux colonnes de [`View::Split`] passent l'une sous l'autre.
const SPLIT_WIDTH: f32 = 780.0;

/// Dessine la page décrite par le plugin avec les composants et le thème de SSHRUST.
pub(crate) fn render<'a>(
    t: &Theme,
    index: usize,
    run: &'a Run,
    view: &'a View,
) -> Element<'a, Message> {
    let c = t.colors;
    let ui_msg = move |event: UiEvent| Message::Plugin(PluginMsg::Ui(index, event));
    let gap = t.spacing.x(1.0);
    let children = |children: &'a [View]| -> Vec<Element<'a, Message>> {
        children
            .iter()
            .map(|child| render(t, index, run, child))
            .collect()
    };
    match view {
        View::Column { children: items } => column(children(items)).spacing(gap).into(),
        View::Row { children: items } => row(children(items))
            .spacing(gap)
            .align_y(Alignment::Center)
            .into(),
        View::Card { children: items } => container(column(children(items)).spacing(gap))
            .width(Length::Fill)
            .padding(t.spacing.x(2.0))
            .style(move |_| ui::surface(c.surface, Some(c.border)))
            .into(),
        View::Text {
            text: content,
            style,
        } => {
            let (size, color, font) = match style {
                TextStyle::Title => (t.text.h4, c.text, ui::SEMIBOLD),
                TextStyle::Body => (t.text.base, c.text, fonts::UI),
                TextStyle::Muted => (t.text.md, c.text_muted, fonts::UI),
                TextStyle::Mono => (t.text.md, c.text, fonts::MONO),
                TextStyle::Success => (t.text.base, c.success, fonts::UI),
                TextStyle::Warning => (t.text.base, c.warning, fonts::UI),
                TextStyle::Error => (t.text.base, c.error, fonts::UI),
                TextStyle::Strong => (t.text.base, c.text, ui::SEMIBOLD),
                TextStyle::Caption => (t.text.sm, c.text_muted, fonts::UI),
                TextStyle::MonoCaption => (t.text.sm, c.text_muted, fonts::MONO),
            };
            // Un nom d'image ou un identifiant reste sur une ligne (coupé par sa cellule).
            let wrapping = match style {
                TextStyle::MonoCaption => text::Wrapping::None,
                _ => text::Wrapping::default(),
            };
            text(content.as_str())
                .size(size)
                .color(color)
                .font(font)
                .wrapping(wrapping)
                .into()
        }
        View::Button {
            id,
            label,
            style,
            enabled,
        } => {
            let press = enabled.then(|| ui_msg(UiEvent::Click { id: id.clone() }));
            match style {
                ButtonStyle::Primary => ui::primary_button(t, label.as_str(), press),
                ButtonStyle::Secondary => ui::secondary_button(t, label.as_str(), press),
                ButtonStyle::Danger => ui::danger_button(t, label.as_str(), press),
                ButtonStyle::Ghost => ui::ghost_button(t, label.as_str(), press),
            }
        }
        View::Input {
            id,
            value,
            placeholder,
        } => {
            let shown = run.inputs.get(id).unwrap_or(value);
            let (input_id, submit_id) = (id.clone(), id.clone());
            ui::styled_input(
                t,
                text_input(placeholder, shown)
                    .on_input(move |value| {
                        ui_msg(UiEvent::Input {
                            id: input_id.clone(),
                            value,
                        })
                    })
                    .on_submit(ui_msg(UiEvent::Submit { id: submit_id })),
                false,
            )
            .into()
        }
        View::Toggle { id, label, value } => {
            let id = id.clone();
            row![
                ui::switch(t, *value, move |value| ui_msg(UiEvent::Toggle {
                    id: id.clone(),
                    value
                })),
                text(label.as_str()).size(t.text.base).color(c.text),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center)
            .into()
        }
        View::Select {
            id,
            options,
            selected,
        } => {
            let id = id.clone();
            pick_list(options.as_slice(), selected.clone(), move |value| {
                ui_msg(UiEvent::Select {
                    id: id.clone(),
                    value,
                })
            })
            .style(ui::pick_list_style(t))
            .into()
        }
        View::Table { id, columns, rows } => {
            let cell = |content: &'a str, color| {
                text(content)
                    .size(t.text.md)
                    .color(color)
                    .width(Length::FillPortion(1))
            };
            let mut table = column![
                row(columns
                    .iter()
                    .map(|h| cell(h.as_str(), c.text_subtle).into()))
                .spacing(gap)
                .padding([t.spacing.x(0.75), t.spacing.x(1.0)])
            ];
            for table_row in rows {
                let (table_id, row_id) = (id.clone(), table_row.id.clone());
                table = table.push(
                    button(
                        row(table_row
                            .cells
                            .iter()
                            .map(|v| cell(v.as_str(), c.text).into()))
                        .spacing(gap),
                    )
                    .width(Length::Fill)
                    .padding([t.spacing.x(0.75), t.spacing.x(1.0)])
                    .on_press(ui_msg(UiEvent::Row {
                        id: table_id,
                        row: row_id,
                    }))
                    .style(move |_, status| button::Style {
                        background: matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        )
                        .then_some(Background::Color(c.surface_2)),
                        text_color: c.text,
                        border: Border {
                            radius: t_radius(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    }),
                );
            }
            container(table)
                .width(Length::Fill)
                .style(move |_| ui::surface(c.surface, Some(c.border)))
                .into()
        }
        View::Log { lines } => container(
            scrollable(
                column(lines.iter().map(|line| {
                    text(line.as_str())
                        .font(fonts::MONO)
                        .size(t.text.sm)
                        .color(c.text)
                        .into()
                }))
                .width(Length::Fill)
                .padding(t.spacing.x(1.0)),
            )
            .anchor_bottom()
            .width(Length::Fill)
            .height(240),
        )
        .width(Length::Fill)
        .style(move |_| ui::surface(c.background, Some(c.border)))
        .into(),
        View::Badge {
            text: content,
            tone,
        } => {
            let (fg, bg) = tone_colors(t, *tone);
            ui::pill(t, text(content.as_str()).size(t.text.xs).color(fg), bg)
        }
        View::Divider => container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(move |_| ui::surface(c.border, None))
            .into(),
        View::Space => Space::new().height(t.spacing.x(1.0)).into(),
        View::Wrap { children: items } => row(children(items))
            .spacing(gap)
            .align_y(Alignment::Center)
            .wrap()
            .into(),
        View::Lines { children: items } => column(children(items)).spacing(3).into(),
        View::Bar { start, end } => row![
            container(
                row(children(start))
                    .spacing(gap)
                    .align_y(Alignment::Center)
                    .wrap()
            )
            .width(Length::Fill),
            row(children(end)).spacing(gap).align_y(Alignment::Center),
        ]
        .spacing(gap)
        .align_y(Alignment::Center)
        .into(),
        View::Split { main, side } => {
            let theme = t.clone();
            iced::widget::responsive(move |space| {
                let gap = theme.spacing.x(1.5);
                let part = |items: &'a [View], width: Length| {
                    column(items.iter().map(|item| render(&theme, index, run, item)))
                        .spacing(theme.spacing.x(1.0))
                        .width(width)
                };
                if space.width < SPLIT_WIDTH {
                    column![part(main, Length::Fill), part(side, Length::Fill)]
                        .spacing(gap)
                        .into()
                } else {
                    row![
                        part(main, Length::FillPortion(5)),
                        part(side, Length::FillPortion(3))
                    ]
                    .spacing(gap)
                    .into()
                }
            })
            .height(Length::Shrink)
            .into()
        }
        View::Editor {
            id,
            language,
            marks,
            ..
        } => match run.editors.get(id) {
            Some(editor) => crate::editor::view(t, index, id, editor, *language, marks),
            None => Space::new().into(),
        },
        View::Notice {
            tone,
            children: items,
        } => {
            let (_, background) = tone_colors(t, *tone);
            let radius = t.radius.md;
            container(column(children(items)).spacing(gap))
                .width(Length::Fill)
                .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
                .style(move |_| container::Style {
                    background: Some(Background::Color(background)),
                    border: Border {
                        radius: radius.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
                .into()
        }
        View::Icon { icon, tone } => icons::icon(*icon, tone_colors(t, *tone).0, 16.0),
        View::Action {
            id,
            icon,
            label,
            style,
            compact,
            enabled,
        } => {
            let press = enabled.then(|| ui_msg(UiEvent::Click { id: id.clone() }));
            action(t, *icon, label, *style, *compact, press)
        }
        View::Status {
            text: content,
            tone,
        } => {
            let (fg, bg) = tone_colors(t, *tone);
            ui::pill(
                t,
                row![
                    ui::status_dot_color(t, fg),
                    text(content.as_str())
                        .size(t.text.sm)
                        .color(fg)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(t.spacing.x(0.75))
                .align_y(Alignment::Center),
                bg,
            )
        }
        View::Meter { value, tone } => {
            let bar = curve_color(t, *tone);
            iced::widget::progress_bar(0.0..=100.0, f32::from((*value).min(100)))
                .girth(6)
                .style(move |_| iced::widget::progress_bar::Style {
                    background: Background::Color(c.surface_2),
                    bar: Background::Color(bar),
                    border: Border {
                        radius: 3.0.into(),
                        ..Border::default()
                    },
                })
                .into()
        }
        View::Sparkline { values, max, tone } => {
            icons::sparkline(values, *max, curve_color(t, *tone), 64, 22.0)
        }
        View::Tabs {
            id,
            items,
            selected,
        } => {
            let tabs = items.iter().map(|item| {
                let active = item.id == *selected;
                let color = if active { c.primary } else { c.text_muted };
                let mut content = row![].spacing(t.spacing.x(0.75)).align_y(Alignment::Center);
                if let Some(icon) = item.icon {
                    content = content.push(icons::icon(icon, color, 15.0));
                }
                content = content.push(
                    text(item.label.as_str())
                        .size(t.text.md)
                        .font(ui::SEMIBOLD)
                        .color(color),
                );
                if let Some(count) = item.count {
                    content = content.push(text(count.to_string()).size(t.text.md).color(color));
                }
                let radius = t.radius.sm;
                button(content)
                    .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
                    .on_press(ui_msg(UiEvent::Select {
                        id: id.clone(),
                        value: item.id.clone(),
                    }))
                    .style(move |_, status| button::Style {
                        background: match (active, status) {
                            (true, _) => Some(Background::Color(c.primary_tint)),
                            (false, button::Status::Hovered | button::Status::Pressed) => {
                                Some(Background::Color(c.surface_2))
                            }
                            _ => None,
                        },
                        border: Border {
                            radius: radius.into(),
                            ..Border::default()
                        },
                        ..button::Style::default()
                    })
                    .into()
            });
            let radius = t.radius.md;
            container(row(tabs).spacing(4).wrap())
                .padding(4)
                .style(move |_| container::Style {
                    background: Some(Background::Color(c.surface)),
                    border: Border {
                        color: c.border,
                        width: 1.0,
                        radius: radius.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        }
        View::Search {
            id,
            value,
            placeholder,
        } => {
            let shown = run.inputs.get(id).unwrap_or(value);
            let (input_id, submit_id) = (id.clone(), id.clone());
            ui::styled_input(
                t,
                text_input(placeholder, shown)
                    .on_input(move |value| {
                        ui_msg(UiEvent::Input {
                            id: input_id.clone(),
                            value,
                        })
                    })
                    .on_submit(ui_msg(UiEvent::Submit { id: submit_id })),
                false,
            )
            .size(t.text.md)
            .padding([t.spacing.x(1.0), t.spacing.x(1.25)])
            .width(SEARCH_WIDTH)
            .into()
        }
        View::Grid {
            id,
            columns,
            rows,
            check_all,
        } => grid(t, index, run, (id, columns, rows, *check_all)),
    }
}

/// Couleurs d'un ton : texte et fond teinté.
pub(crate) fn tone_colors(t: &Theme, tone: Tone) -> (Color, Color) {
    let c = t.colors;
    match tone {
        Tone::Neutral => (c.text_muted, c.surface_2),
        Tone::Success => (c.success, c.primary_tint),
        Tone::Warning => (c.warning, c.warning_tint),
        Tone::Error => (c.error, c.error_tint),
        Tone::Info => (c.accent, c.accent_tint),
        Tone::Accent => (c.violet, c.violet_tint),
    }
}

/// Jauges et courbes : la couleur principale quand rien n'est à signaler.
fn curve_color(t: &Theme, tone: Tone) -> Color {
    match tone {
        Tone::Neutral => t.colors.primary,
        other => tone_colors(t, other).0,
    }
}

/// Bouton avec icône ; `compact` = icône seule et libellé en bulle.
fn action<'a>(
    t: &Theme,
    icon: Icon,
    label: &'a str,
    style: ButtonStyle,
    compact: bool,
    press: Option<Message>,
) -> Element<'a, Message> {
    let c = t.colors;
    // Une icône seule est discrète : sa couleur dit l'action, pas son fond.
    let (fg, bg, hover, edge) = match (style, compact) {
        (ButtonStyle::Primary, false) => (c.on_primary, Some(c.primary), c.accent, c.primary),
        (ButtonStyle::Primary, true) => (c.primary, Some(c.surface_2), c.primary_tint, c.surface_2),
        (ButtonStyle::Danger, false) => (c.error, Some(c.error_tint), c.error_tint, c.error_tint),
        (ButtonStyle::Danger, true) => (c.error, Some(c.surface_2), c.error_tint, c.surface_2),
        (ButtonStyle::Secondary, false) => {
            (c.text, Some(c.surface_2), c.surface_2, c.border_strong)
        }
        (ButtonStyle::Secondary, true) => (
            c.text_muted,
            Some(c.surface_2),
            c.border_strong,
            c.surface_2,
        ),
        (ButtonStyle::Ghost, _) => (c.text_muted, None, c.surface_2, Color::TRANSPARENT),
    };
    let fg = if press.is_some() { fg } else { c.text_subtle };
    let glyph = icons::icon(icon, fg, 15.0);
    let content: Element<'a, Message> = if compact {
        glyph
    } else {
        row![
            glyph,
            text(label).size(t.text.md).font(ui::SEMIBOLD).color(fg)
        ]
        .spacing(t.spacing.x(0.75))
        .align_y(Alignment::Center)
        .into()
    };
    let padding: iced::Padding = if compact {
        t.spacing.x(1.0).into()
    } else {
        [t.spacing.x(1.0), t.spacing.x(1.5)].into()
    };
    let radius = t.radius.sm;
    let button = button(content)
        .padding(padding)
        .on_press_maybe(press)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: if hovered { Some(hover) } else { bg }.map(Background::Color),
                text_color: fg,
                border: Border {
                    color: if hovered && !compact { fg } else { edge },
                    width: 1.0,
                    radius: radius.into(),
                },
                ..button::Style::default()
            }
        });
    if !compact || label.is_empty() {
        return button.into();
    }
    tooltip(
        button,
        container(text(label).size(t.text.sm).color(c.text))
            .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
            .style(move |_| ui::surface(c.surface_2, Some(c.border_strong))),
        tooltip::Position::Top,
    )
    .gap(6)
    .into()
}

/// Case à cocher de 18 px.
fn check<'a>(t: &Theme, on: bool, message: impl Fn(bool) -> Message + 'a) -> Element<'a, Message> {
    let c = t.colors;
    checkbox(on)
        .size(18)
        .on_toggle(message)
        .style(move |_, status| {
            let hovered = matches!(status, checkbox::Status::Hovered { .. });
            checkbox::Style {
                background: Background::Color(if on { c.primary } else { c.background }),
                icon_color: c.on_primary,
                border: Border {
                    color: match (on, hovered) {
                        (true, _) => c.primary,
                        (false, true) => c.text_muted,
                        (false, false) => c.border_strong,
                    },
                    width: 1.0,
                    radius: 5.0.into(),
                },
                text_color: None,
            }
        })
        .into()
}

type GridParts<'a> = (
    &'a String,
    &'a Vec<GridColumn>,
    &'a Vec<GridRow>,
    Option<bool>,
);

/// Tableau à cellules riches : colonnes proportionnelles, chaque cellule coupée à sa
/// largeur ; un clic sur un bouton d'une cellule n'ouvre pas la ligne.
fn grid<'a>(
    t: &Theme,
    index: usize,
    run: &'a Run,
    (id, columns, rows, check_all): GridParts<'a>,
) -> Element<'a, Message> {
    let c = t.colors;
    let ui_msg = move |event: UiEvent| Message::Plugin(PluginMsg::Ui(index, event));
    let width = |i: usize| {
        Length::FillPortion(
            columns
                .get(i)
                .map_or(1, |column| column.width)
                .clamp(1, 100),
        )
    };
    let checks = check_all.is_some() || rows.iter().any(|r| r.checked.is_some());
    let padding = [t.spacing.x(1.0), t.spacing.x(1.0)];
    let gap = t.spacing.x(1.5);
    // Colonne de la case : même largeur dans l'en-tête et dans les lignes.
    let check_cell = |content: Option<Element<'a, Message>>| {
        container(content.unwrap_or_else(|| Space::new().into())).width(20)
    };

    let mut header = row![].spacing(gap).align_y(Alignment::Center);
    if checks {
        header = header.push(check_cell(check_all.map(|on| {
            let id = id.clone();
            check(t, on, move |value| {
                ui_msg(UiEvent::Check {
                    id: id.clone(),
                    row: String::new(),
                    value,
                })
            })
        })));
    }
    for (i, column) in columns.iter().enumerate() {
        header = header.push(
            container(
                text(column.title.as_str())
                    .size(t.text.sm)
                    .color(c.text_muted),
            )
            .width(width(i))
            .clip(true),
        );
    }
    let mut table = column![container(header).padding(padding)];
    for grid_row in rows {
        let mut cells = row![].spacing(gap).align_y(Alignment::Center);
        if checks {
            cells = cells.push(check_cell(grid_row.checked.map(|on| {
                let (id, row) = (id.clone(), grid_row.id.clone());
                check(t, on, move |value| {
                    ui_msg(UiEvent::Check {
                        id: id.clone(),
                        row: row.clone(),
                        value,
                    })
                })
            })));
        }
        for (i, cell) in grid_row.cells.iter().take(columns.len()).enumerate() {
            cells = cells.push(
                container(render(t, index, run, cell))
                    .width(width(i))
                    .clip(true),
            );
        }
        let selected = grid_row.selected;
        table = table
            .push(
                container(Space::new())
                    .width(Length::Fill)
                    .height(1)
                    .style(move |_| ui::surface(c.border, None)),
            )
            .push(
                button(cells)
                    .width(Length::Fill)
                    .padding(padding)
                    .on_press(ui_msg(UiEvent::Row {
                        id: id.clone(),
                        row: grid_row.id.clone(),
                    }))
                    .style(move |_, status| button::Style {
                        background: match (selected, status) {
                            (true, _) => Some(Background::Color(c.primary_tint)),
                            // Survol léger : les boutons des cellules gardent leur fond visible.
                            (false, button::Status::Hovered | button::Status::Pressed) => {
                                Some(Background::Color(c.surface_2.scale_alpha(0.45)))
                            }
                            _ => None,
                        },
                        text_color: c.text,
                        ..button::Style::default()
                    }),
            );
    }
    table.width(Length::Fill).into()
}

fn t_radius() -> iced::border::Radius {
    6.0.into()
}
