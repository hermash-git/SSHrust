//! Rendu des plugins : page d'une section (en-tête de SSHRUST impossible à masquer + page
//! décrite par le plugin, dessinée avec le thème) et Réglages › Plugins (accords).

use iced::widget::{
    Space, button, column, container, pick_list, row, scrollable, text, text_input,
};
use iced::{Alignment, Background, Border, Element, Length};
use sshrust_plugin::Status;
use sshrust_plugin::api::{ButtonStyle, Permission, TextStyle, Tone, UiEvent, View};

use crate::app::{App, Message};
use crate::plugins::{PluginMsg, PluginPage, Run};
use crate::settings_view::Section;
use crate::theme::Theme;
use crate::{fonts, t, ui};

/// Texte d'une permission pour l'utilisateur.
pub fn permission_label(permission: Permission) -> String {
    match permission {
        Permission::HostsRead => t!("plugin-permission-hosts-read"),
        Permission::Storage => t!("plugin-permission-storage"),
    }
}

impl App {
    /// Page d'une section de plugin.
    pub(crate) fn plugin_view(&self, page: PluginPage) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let Some((entry, section)) = self.plugins.page(page) else {
            return ui::empty_state(
                t,
                t!("plugin-gone"),
                t!("plugin-gone-detail"),
                Space::new().into(),
            );
        };
        let index = usize::from(page.entry);
        let manifest = &entry.found.manifest;
        let lang = crate::i18n::current().code();

        // En-tête de SSHRUST, hors de la zone du plugin : il ne peut pas le masquer ni
        // l'imiter (nom, version, « non officiel » toujours affichés).
        let header = container(
            row![
                column![
                    row![
                        text(manifest.name.clone())
                            .size(t.text.h3)
                            .font(ui::SEMIBOLD)
                            .color(c.text),
                        text(format!("· {}", manifest.version))
                            .size(t.text.md)
                            .color(c.text_muted),
                        ui::pill(
                            t,
                            text(t!("plugin-unofficial"))
                                .size(t.text.xs)
                                .font(ui::SEMIBOLD)
                                .color(c.warning),
                            c.warning_tint,
                        ),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .align_y(Alignment::Center),
                    text(t!(
                        "plugin-header-detail",
                        section = section.title.get(lang),
                        author = if manifest.author.is_empty() {
                            t!("plugin-author-unknown")
                        } else {
                            manifest.author.clone()
                        }
                    ))
                    .size(t.text.sm)
                    .color(c.text_subtle),
                ]
                .spacing(t.spacing.x(0.5)),
                Space::new().width(Length::Fill),
                ui::link_button(
                    t,
                    t!("plugin-settings-link"),
                    Some(Message::OpenSettingsAt(Section::Plugins)),
                ),
            ]
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .style(move |_| ui::surface(c.surface, Some(c.border)));

        let mut body = column![].spacing(t.spacing.x(1.5));
        if let Some(run) = &entry.run {
            if let Some(reason) = &run.stopped {
                body = body.push(
                    column![
                        ui::danger_box(t, t!("plugin-stopped", reason = reason.as_str())),
                        ui::secondary_button(
                            t,
                            t!("plugin-restart"),
                            Some(Message::Plugin(PluginMsg::Restart(index)))
                        ),
                    ]
                    .spacing(t.spacing.x(1.0)),
                );
            }
            if let Some(last) = run.refusals.back() {
                body = body.push(ui::caption(t, last.as_str()));
            }
            match &run.view {
                Some(view) => body = body.push(render(t, index, run, view)),
                None if run.stopped.is_none() => {
                    body = body.push(ui::caption(t, t!("plugin-loading")));
                }
                None => {}
            }
        }
        container(
            column![
                header,
                scrollable(container(body).padding(iced::Padding {
                    right: t.spacing.x(2.0),
                    ..iced::Padding::ZERO
                }))
                .height(Length::Fill),
            ]
            .spacing(t.spacing.x(2.0)),
        )
        .padding([t.spacing.x(3.0), t.spacing.x(4.0)])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// Réglages › Plugins : plugins trouvés, accords, permissions, dossiers refusés.
    pub(crate) fn plugins_section(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let plugins = &self.plugins;
        let lang = crate::i18n::current().code();
        let msg = |m: PluginMsg| Message::Plugin(m);

        let mut list = column![
            ui::warning_box(t, t!("plugins-warning")),
            row![
                column![
                    text(t!("plugins-folder"))
                        .size(t.text.sm)
                        .color(c.text_muted),
                    text(plugins.dir.display().to_string())
                        .font(fonts::MONO)
                        .size(t.text.md)
                        .color(c.text),
                ]
                .spacing(t.spacing.x(0.5))
                .width(Length::Fill),
                ui::secondary_button(t, t!("plugins-rescan"), Some(msg(PluginMsg::Rescan))),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(2.0));

        if let Err(e) = &plugins.approvals
            && !e.is_empty()
        {
            list = list.push(ui::danger_box(t, e.as_str()));
        }
        if plugins.entries.is_empty() && plugins.rejected.is_empty() {
            list = list.push(ui::caption(t, t!("plugins-none")));
        }

        for (index, entry) in plugins.entries.iter().enumerate() {
            let manifest = &entry.found.manifest;
            let (badge, tone) = match (&entry.status, entry.run.as_ref()) {
                (Status::New, _) => (t!("plugins-status-new"), c.warning),
                (Status::Changed, _) => (t!("plugins-status-changed"), c.warning),
                (Status::MorePermissions(_), _) => (t!("plugins-status-more"), c.warning),
                (Status::Disabled, _) => (t!("plugins-status-disabled"), c.text_subtle),
                (Status::Ready(_), Some(run)) if run.stopped.is_some() => {
                    (t!("plugins-status-stopped"), c.error)
                }
                (Status::Ready(_), _) => (t!("plugins-status-on"), c.success),
            };
            let title = row![
                text(manifest.name.clone())
                    .size(t.text.lg)
                    .font(ui::SEMIBOLD)
                    .color(c.text),
                text(format!("{} · {}", manifest.version, manifest.id))
                    .size(t.text.sm)
                    .color(c.text_subtle),
                ui::pill(
                    t,
                    text(t!("plugin-unofficial"))
                        .size(t.text.xs)
                        .color(c.warning),
                    c.warning_tint,
                ),
                Space::new().width(Length::Fill),
                text(badge).size(t.text.sm).font(ui::SEMIBOLD).color(tone),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center);
            let mut card = column![title].spacing(t.spacing.x(1.0));
            let description = manifest.description.get(lang);
            if !description.is_empty() {
                card = card.push(
                    text(description.to_owned())
                        .size(t.text.md)
                        .color(c.text_muted),
                );
            }
            if !manifest.author.is_empty() {
                card = card.push(ui::caption(
                    t,
                    t!("plugins-author", author = manifest.author.as_str()),
                ));
            }

            let asking = plugins.ask.as_ref().filter(|a| a.entry == index);
            match (&entry.status, asking) {
                (_, Some(ask)) => {
                    let mut perms = column![].spacing(t.spacing.x(1.0));
                    if manifest.permissions.is_empty() {
                        perms = perms.push(ui::caption(t, t!("plugins-no-permission")));
                    }
                    for &permission in &manifest.permissions {
                        let on = ask.granted.contains(&permission);
                        perms = perms.push(
                            row![
                                ui::switch(t, on, move |on| {
                                    msg(PluginMsg::AskPermission(permission, on))
                                }),
                                text(permission_label(permission))
                                    .size(t.text.base)
                                    .color(c.text),
                            ]
                            .spacing(t.spacing.x(1.5))
                            .align_y(Alignment::Center),
                        );
                    }
                    card = card.push(
                        column![
                            ui::danger_box(t, t!("plugins-ask-warning")),
                            text(t!("plugins-ask-permissions"))
                                .size(t.text.sm)
                                .color(c.text_muted),
                            perms,
                            row![
                                ui::primary_button(
                                    t,
                                    t!("plugins-approve"),
                                    Some(msg(PluginMsg::Approve))
                                ),
                                ui::ghost_button(
                                    t,
                                    t!("plugins-cancel"),
                                    Some(msg(PluginMsg::CancelAsk))
                                ),
                            ]
                            .spacing(t.spacing.x(1.0)),
                        ]
                        .spacing(t.spacing.x(1.25)),
                    );
                }
                (Status::New | Status::Changed | Status::MorePermissions(_), None) => {
                    let detail = match &entry.status {
                        Status::Changed => Some(t!("plugins-changed-detail")),
                        Status::MorePermissions(more) => Some(t!(
                            "plugins-more-detail",
                            permissions = more
                                .iter()
                                .map(|p| permission_label(*p))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )),
                        _ => None,
                    };
                    if let Some(detail) = detail {
                        card = card.push(text(detail).size(t.text.md).color(c.warning));
                    }
                    card = card.push(ui::primary_button(
                        t,
                        t!("plugins-review"),
                        Some(msg(PluginMsg::Ask(index))),
                    ));
                }
                (Status::Disabled | Status::Ready(_), None) => {
                    let on = matches!(entry.status, Status::Ready(_));
                    let granted: &[Permission] = match &entry.status {
                        Status::Ready(granted) => granted,
                        _ => &[],
                    };
                    card = card.push(
                        row![
                            ui::switch(t, on, move |on| msg(PluginMsg::Enable(index, on))),
                            text(t!("plugins-enabled")).size(t.text.base).color(c.text),
                        ]
                        .spacing(t.spacing.x(1.5))
                        .align_y(Alignment::Center),
                    );
                    if on {
                        for &permission in &manifest.permissions {
                            let has = granted.contains(&permission);
                            card = card.push(
                                row![
                                    ui::switch(t, has, move |has| {
                                        msg(PluginMsg::Grant(index, permission, has))
                                    }),
                                    text(permission_label(permission))
                                        .size(t.text.md)
                                        .color(c.text_muted),
                                ]
                                .spacing(t.spacing.x(1.5))
                                .align_y(Alignment::Center),
                            );
                        }
                    }
                    if let Some(reason) = entry.run.as_ref().and_then(|r| r.stopped.as_ref()) {
                        card = card.push(ui::danger_box(
                            t,
                            t!("plugin-stopped", reason = reason.as_str()),
                        ));
                    }
                    card = card.push(ui::link_button(
                        t,
                        t!("plugins-forget"),
                        Some(msg(PluginMsg::Forget(index))),
                    ));
                }
            }
            list = list.push(
                container(card)
                    .width(Length::Fill)
                    .padding(t.spacing.x(2.0))
                    .style(move |_| ui::card(t)),
            );
        }

        for (folder, reason) in &plugins.rejected {
            list = list.push(ui::danger_box(
                t,
                t!(
                    "plugins-rejected",
                    folder = folder.as_str(),
                    reason = reason.as_str()
                ),
            ));
        }
        list.into()
    }
}

/// Dessine la page décrite par le plugin avec les composants et le thème de SSHRUST.
fn render<'a>(t: &Theme, index: usize, run: &'a Run, view: &'a View) -> Element<'a, Message> {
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
            };
            text(content.as_str())
                .size(size)
                .color(color)
                .font(font)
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
                .padding(t.spacing.x(1.0)),
            )
            .anchor_bottom()
            .height(240),
        )
        .width(Length::Fill)
        .style(move |_| ui::surface(c.background, Some(c.border)))
        .into(),
        View::Badge {
            text: content,
            tone,
        } => {
            let (fg, bg) = match tone {
                Tone::Neutral => (c.text_muted, c.surface_2),
                Tone::Success => (c.success, c.primary_tint),
                Tone::Warning => (c.warning, c.warning_tint),
                Tone::Error => (c.error, c.error_tint),
            };
            ui::pill(t, text(content.as_str()).size(t.text.xs).color(fg), bg)
        }
        View::Divider => container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(move |_| ui::surface(c.border, None))
            .into(),
        View::Space => Space::new().height(t.spacing.x(1.0)).into(),
    }
}

fn t_radius() -> iced::border::Radius {
    6.0.into()
}
