//! Rendu des plugins : page d'une section (en-tête de SSHRUST impossible à masquer + page
//! décrite par le plugin, dessinée avec le thème) et Réglages › Plugins (accords).

use iced::widget::{
    Space, button, column, container, opaque, pick_list, row, scrollable, stack, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_plugin::api::{ButtonStyle, Permission, TextStyle, Tone, UiEvent, View};
use sshrust_plugin::{SectionDisplay, Status};

use crate::app::{App, Message, Page};
use crate::plugins::{InstallState, Pending, PluginMsg, PluginPage, Run};
use crate::theme::Theme;
use crate::{fonts, t, ui};
use sshrust_plugin::package::key_id;

/// Taille maximale d’une fenêtre surgissante de plugin (bornée par la fenêtre de l’app).
const POPUP_WIDTH: f32 = 760.0;
const POPUP_HEIGHT: f32 = 600.0;
/// Largeur maximale du contenu de la page Plugins.
const PAGE_WIDTH: f32 = 820.0;
/// Champ « auteur/dépôt » (focus donné par la palette).
pub const PLUGIN_REPO_INPUT: &str = "plugin-repo-input";

/// Pastille de provenance : verte pour un plugin officiel (dépôt listé et clé « plugins »),
/// orange sinon. Toujours affichée, jamais fournie par le plugin.
fn origin_pill<'a>(t: &Theme, official: bool) -> Element<'a, Message> {
    let c = t.colors;
    let (label, color, tint) = if official {
        (t!("plugin-official"), c.success, c.primary_tint)
    } else {
        (t!("plugin-unofficial"), c.warning, c.warning_tint)
    };
    ui::pill(
        t,
        text(label).size(t.text.xs).font(ui::SEMIBOLD).color(color),
        tint,
    )
}

/// Texte d'une permission pour l'utilisateur.
pub fn permission_label(permission: Permission) -> String {
    match permission {
        Permission::HostsRead => t!("plugin-permission-hosts-read"),
        Permission::Storage => t!("plugin-permission-storage"),
        Permission::Docker => t!("plugin-permission-docker"),
        Permission::TailscaleRead => t!("plugin-permission-tailscale-read"),
        Permission::HostsPropose => t!("plugin-permission-hosts-propose"),
    }
}

impl App {
    /// Hôtes SSH où le plugin peut joindre Docker, cochés un par un.
    fn docker_hosts_choice(&self, index: usize, id: &str) -> Element<'_, Message> {
        let t = &self.theme;
        let c = &t.colors;
        let chosen: &[u64] = self
            .plugins
            .approvals
            .as_ref()
            .ok()
            .and_then(|a| a.get(id))
            .map(|a| a.docker_hosts.as_slice())
            .unwrap_or(&[]);
        let mut list = column![
            ui::danger_box(t, t!("plugins-docker-root")),
            text(t!("plugins-docker-hosts"))
                .size(t.text.sm)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(1.0))
        .padding(iced::Padding::ZERO.left(t.spacing.x(4.0)));
        let hosts: Vec<&sshrust_core::Host> = self
            .store
            .as_ref()
            .map(|s| s.hosts().iter().filter(|h| h.protocol.is_ssh()).collect())
            .unwrap_or_default();
        if hosts.is_empty() {
            list = list.push(ui::caption(t, t!("plugins-docker-no-host")));
        }
        for host in hosts {
            let host_id = host.id;
            let on = chosen.contains(&host_id);
            list = list.push(
                row![
                    ui::switch(t, on, move |on| Message::Plugin(PluginMsg::DockerHost(
                        index, host_id, on
                    ))),
                    text(host.name.clone()).size(t.text.md).color(c.text),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            );
        }
        list.into()
    }

    /// Page d'une section de plugin.
    pub(crate) fn plugin_view(&self, page: PluginPage) -> Element<'_, Message> {
        let t = &self.theme;
        container(self.plugin_frame(page, false))
            .padding([t.spacing.x(3.0), t.spacing.x(4.0)])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Section ouverte en fenêtre surgissante, au-dessus de la page affichée.
    pub(crate) fn plugin_popup_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let Some(page) = self.plugin_popup else {
            return base;
        };
        let t = &self.theme;
        let c = t.colors;
        let card = container(self.plugin_frame(page, true))
            .width(Length::Fill)
            .height(Length::Fill)
            .max_width(POPUP_WIDTH)
            .max_height(POPUP_HEIGHT)
            .padding(t.spacing.x(2.0))
            .style(move |_| ui::modal(t));
        let backdrop = Color { a: 0.7, ..c.veil };
        stack![
            base,
            opaque(
                container(card)
                    .center(Length::Fill)
                    .padding(t.spacing.x(3.0))
                    .style(move |_| ui::surface(backdrop, None))
            ),
        ]
        .into()
    }

    /// En-tête de SSHRUST + page décrite par le plugin (page entière ou fenêtre).
    fn plugin_frame(&self, page: PluginPage, popup: bool) -> Element<'_, Message> {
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
                        origin_pill(t, self.plugins.is_official(index)),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .align_y(Alignment::Center),
                    text({
                        let section = section.title.get(lang);
                        let author = if manifest.author.is_empty() {
                            t!("plugin-author-unknown")
                        } else {
                            manifest.author.clone()
                        };
                        if self.plugins.is_official(index) {
                            t!(
                                "plugin-header-detail-official",
                                section = section,
                                author = author
                            )
                        } else {
                            t!("plugin-header-detail", section = section, author = author)
                        }
                    })
                    .size(t.text.sm)
                    .color(c.text_subtle),
                ]
                .spacing(t.spacing.x(0.5)),
                Space::new().width(Length::Fill),
                ui::link_button(
                    t,
                    t!("plugin-settings-link"),
                    Some(Message::ShowPage(Page::Plugins)),
                ),
                if popup {
                    ui::secondary_button(
                        t,
                        t!("plugin-popup-close"),
                        Some(Message::Plugin(PluginMsg::ClosePopup)),
                    )
                } else {
                    Space::new().into()
                },
            ]
            .spacing(t.spacing.x(1.5))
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
        column![
            header,
            scrollable(container(body).padding(iced::Padding {
                right: t.spacing.x(2.0),
                ..iced::Padding::ZERO
            }))
            .height(Length::Fill),
        ]
        .spacing(t.spacing.x(2.0))
        .into()
    }

    /// Page Plugins : installation, accords, mises à jour (ce qui était dans les Réglages).
    pub(crate) fn plugins_page_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let header = column![
            text(t!("page-plugins")).size(t.text.h1).color(c.text),
            text(t!("plugins-subtitle"))
                .size(t.text.md)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));
        container(
            column![
                header,
                scrollable(
                    container(self.plugins_section())
                        .max_width(PAGE_WIDTH)
                        .padding(iced::Padding {
                            right: t.spacing.x(2.0),
                            ..iced::Padding::ZERO
                        })
                )
                .height(Length::Fill),
            ]
            .spacing(t.spacing.x(3.0)),
        )
        .padding([t.spacing.x(3.0), t.spacing.x(4.0)])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// Réglages › Plugins : la gestion est sur sa propre page.
    pub(crate) fn plugins_settings_link(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        column![
            text(t!("plugins-moved"))
                .size(t.text.base)
                .color(c.text_muted),
            ui::primary_button(
                t,
                t!("plugins-open-page"),
                Some(Message::ShowPage(Page::Plugins))
            ),
        ]
        .spacing(t.spacing.x(1.5))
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

        list = list.push(self.official_catalog_block());
        list = list.push(self.plugin_install_block());
        // Vérification : liste officielle et mises à jour (au démarrage, ou maintenant).
        let state = if plugins.checking {
            t!("plugins-checking")
        } else if let Some(error) = &plugins.check_error {
            t!("plugins-check-failed", error = error.as_str())
        } else {
            match (&plugins.official_key, &plugins.official) {
                (None, _) => t!("plugins-official-unavailable"),
                (Some(_), Some(list)) => t!("plugins-official-list", serial = list.serial),
                (Some(_), None) => t!("plugins-official-none"),
            }
        };
        list = list.push(
            row![
                text(state)
                    .size(t.text.sm)
                    .color(c.text_muted)
                    .width(Length::Fill),
                ui::secondary_button(
                    t,
                    t!("plugins-check-now"),
                    (!plugins.checking).then(|| msg(PluginMsg::CheckAll)),
                ),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        );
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
                origin_pill(t, plugins.is_official(index)),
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
            card = card.push(ui::caption(
                t,
                match plugins.installed(index) {
                    Some(installed) => t!(
                        "plugins-source-github",
                        repo = installed.repo.as_str(),
                        key = key_id(&installed.key).unwrap_or_default()
                    ),
                    None => t!("plugins-source-manual"),
                },
            ));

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
                    if ask.granted.contains(&Permission::Docker) {
                        card = card.push(ui::danger_box(t, t!("plugins-docker-root")));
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
                            if permission == Permission::Docker && has {
                                card = card.push(self.docker_hosts_choice(index, &manifest.id));
                            }
                        }
                    }
                    // Chaque section : page entière ou fenêtre surgissante (choix de
                    // l’utilisateur, sinon celui du plugin).
                    for (number, section) in manifest.sections.iter().enumerate() {
                        let (Ok(entry_number), Ok(number)) =
                            (u16::try_from(index), u8::try_from(number))
                        else {
                            continue;
                        };
                        let shown = self.section_display(PluginPage {
                            entry: entry_number,
                            section: number,
                        });
                        card = card.push(
                            row![
                                text(t!(
                                    "plugins-section-display",
                                    section = section.title.get(lang)
                                ))
                                .size(t.text.md)
                                .color(c.text_muted)
                                .width(Length::Fill),
                                ui::segmented(
                                    t,
                                    &[
                                        (SectionDisplay::Page, t!("plugins-display-page")),
                                        (SectionDisplay::Popup, t!("plugins-display-popup")),
                                    ],
                                    shown,
                                    move |display| msg(PluginMsg::Display(index, number, display)),
                                ),
                            ]
                            .spacing(t.spacing.x(1.5))
                            .align_y(Alignment::Center),
                        );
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
            if plugins.is_revoked(index) {
                card = card.push(ui::danger_box(
                    t,
                    t!("plugins-revoked", version = manifest.version.as_str()),
                ));
            }
            if let Some(latest) = plugins.update_for(index) {
                card = card.push(
                    row![
                        text(t!("plugins-update-available", version = latest))
                            .size(t.text.md)
                            .font(ui::SEMIBOLD)
                            .color(c.accent)
                            .width(Length::Fill),
                        ui::primary_button(
                            t,
                            t!("plugins-update-now"),
                            Some(msg(PluginMsg::CheckUpdate(index))),
                        ),
                    ]
                    .spacing(t.spacing.x(1.5))
                    .align_y(Alignment::Center),
                );
            }
            card = card.push(self.plugin_actions(index));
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

impl App {
    /// Champ « auteur/dépôt », recherche en cours, résultat ou paquet à accepter.
    /// Plugins officiels : une carte par plugin de la liste signée, installable en un clic.
    fn official_catalog_block(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let plugins = &self.plugins;
        let lang = crate::i18n::current().code();
        let msg = |m: PluginMsg| Message::Plugin(m);
        let busy = matches!(plugins.install, InstallState::Fetching(_));
        let mut block = column![
            text(t!("plugins-catalog-title"))
                .size(t.text.base)
                .font(ui::SEMIBOLD)
                .color(c.text),
        ]
        .spacing(t.spacing.x(1.0));
        let Some(list) = plugins
            .official
            .as_ref()
            .filter(|_| plugins.official_key.is_some())
        else {
            return block
                .push(ui::caption(t, t!("plugins-catalog-unavailable")))
                .into();
        };
        if list.plugins.is_empty() {
            return block
                .push(ui::caption(t, t!("plugins-catalog-empty")))
                .into();
        }
        for official in &list.plugins {
            let entry = plugins
                .catalog
                .as_ref()
                .and_then(|cat| cat.entry(&official.id));
            let name = entry.map_or(official.id.clone(), |e| e.name.get(lang).to_owned());
            let installed = plugins
                .entries
                .iter()
                .position(|e| e.found.manifest.id == official.id);
            let action: Element<'_, Message> = match installed {
                Some(index) if plugins.updates.contains_key(&official.id) => ui::primary_button(
                    t,
                    t!("plugins-catalog-update"),
                    (!busy).then(|| msg(PluginMsg::CheckUpdate(index))),
                ),
                Some(_) => text(t!("plugins-catalog-installed"))
                    .size(t.text.sm)
                    .font(ui::SEMIBOLD)
                    .color(c.success)
                    .into(),
                None => ui::primary_button(
                    t,
                    t!("plugins-install-button"),
                    (!busy).then(|| msg(PluginMsg::InstallOfficial(official.repo.clone()))),
                ),
            };
            let mut info = column![
                row![
                    text(name).size(t.text.lg).font(ui::SEMIBOLD).color(c.text),
                    origin_pill(t, true),
                ]
                .spacing(t.spacing.x(1.0))
                .align_y(Alignment::Center),
            ]
            .spacing(t.spacing.x(0.5))
            .width(Length::Fill);
            if let Some(entry) = entry {
                info = info.push(
                    text(entry.description.get(lang).to_owned())
                        .size(t.text.md)
                        .color(c.text_muted),
                );
            }
            info = info.push(ui::caption(t, official.repo.clone()));
            block = block.push(
                container(
                    row![info, action]
                        .spacing(t.spacing.x(1.5))
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding(t.spacing.x(2.0))
                .style(move |_| ui::card(t)),
            );
        }
        block.into()
    }

    fn plugin_install_block(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let plugins = &self.plugins;
        let msg = |m: PluginMsg| Message::Plugin(m);
        let busy = matches!(plugins.install, InstallState::Fetching(_));
        let can_install = !busy && !plugins.repo_input.trim().is_empty();
        let mut block = column![
            text(t!("plugins-install-title"))
                .size(t.text.base)
                .font(ui::SEMIBOLD)
                .color(c.text),
            row![
                ui::styled_input(
                    t,
                    text_input(&t!("plugins-install-placeholder"), &plugins.repo_input)
                        .id(PLUGIN_REPO_INPUT)
                        .on_input(move |s| msg(PluginMsg::RepoInput(s)))
                        .on_submit_maybe(can_install.then(|| msg(PluginMsg::Install))),
                    false,
                )
                .width(Length::Fill),
                ui::primary_button(
                    t,
                    t!("plugins-install-button"),
                    can_install.then(|| msg(PluginMsg::Install))
                ),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(1.0));
        match &plugins.install {
            InstallState::Idle => {}
            InstallState::Fetching(repo) => {
                block = block.push(ui::caption(
                    t,
                    t!("plugins-install-fetching", repo = repo.as_str()),
                ));
            }
            InstallState::Info(message) => {
                block = block.push(text(message.clone()).size(t.text.md).color(c.success));
            }
            InstallState::Failed(message) => {
                block = block.push(ui::danger_box(t, message.as_str()))
            }
            InstallState::Ready(pending) => block = block.push(self.pending_card(pending)),
        }
        block.into()
    }

    /// Paquet téléchargé et vérifié : ce qu'il est, d'où il vient, sa clé, ses permissions.
    fn pending_card<'a>(&'a self, pending: &'a Pending) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let msg = |m: PluginMsg| Message::Plugin(m);
        let lang = crate::i18n::current().code();
        let verified = &pending.verified;
        let manifest = &verified.manifest;
        let key = key_id(&verified.key).unwrap_or_default();
        let mut card = column![
            row![
                text(manifest.name.clone())
                    .size(t.text.lg)
                    .font(ui::SEMIBOLD)
                    .color(c.text),
                text(format!("{} · {}", manifest.version, manifest.id))
                    .size(t.text.sm)
                    .color(c.text_subtle),
                origin_pill(t, verified.official),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
            ui::caption(
                t,
                t!(
                    "plugins-install-from",
                    repo = verified.repo.to_string(),
                    version = manifest.version.as_str()
                )
            ),
        ]
        .spacing(t.spacing.x(1.0));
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
        card = card.push(match &pending.update_of {
            Some(old) => ui::caption(
                t,
                t!(
                    "plugins-update-key",
                    key = key.as_str(),
                    version = old.as_str()
                ),
            ),
            None if verified.official => ui::caption(t, t!("plugins-install-official-key")),
            None => text(t!("plugins-install-key", key = key.as_str()))
                .size(t.text.md)
                .color(c.warning)
                .into(),
        });
        let mut perms = column![].spacing(t.spacing.x(1.0));
        if manifest.permissions.is_empty() {
            perms = perms.push(ui::caption(t, t!("plugins-no-permission")));
        }
        for &permission in &manifest.permissions {
            let on = pending.granted.contains(&permission);
            perms = perms.push(
                row![
                    ui::switch(t, on, move |on| msg(PluginMsg::PendingPermission(
                        permission, on
                    ))),
                    text(permission_label(permission))
                        .size(t.text.base)
                        .color(c.text),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            );
        }
        let confirm = match &pending.update_of {
            Some(_) => t!(
                "plugins-update-confirm",
                version = manifest.version.as_str()
            ),
            None => t!("plugins-install-confirm"),
        };
        card = card.push(
            column![
                if verified.official {
                    ui::success_box(t, t!("plugins-official-note"))
                } else {
                    ui::danger_box(t, t!("plugins-ask-warning"))
                },
                text(t!("plugins-ask-permissions"))
                    .size(t.text.sm)
                    .color(c.text_muted),
                perms,
                row![
                    ui::primary_button(t, confirm, Some(msg(PluginMsg::ConfirmInstall))),
                    ui::ghost_button(t, t!("plugins-cancel"), Some(msg(PluginMsg::CancelInstall))),
                ]
                .spacing(t.spacing.x(1.0)),
            ]
            .spacing(t.spacing.x(1.25)),
        );
        container(card)
            .width(Length::Fill)
            .padding(t.spacing.x(2.0))
            .style(move |_| ui::card(t))
            .into()
    }

    /// Mise à jour, retour à la version précédente, désinstallation (avec confirmation).
    fn plugin_actions(&self, index: usize) -> Element<'_, Message> {
        let t = &self.theme;
        let plugins = &self.plugins;
        let msg = |m: PluginMsg| Message::Plugin(m);
        let Some(entry) = plugins.entries.get(index) else {
            return column![].into();
        };
        if plugins.confirm_uninstall == Some(index) {
            return column![
                ui::danger_box(
                    t,
                    t!(
                        "plugins-uninstall-confirm",
                        name = entry.found.manifest.name.as_str()
                    )
                ),
                row![
                    ui::danger_button(
                        t,
                        t!("plugins-uninstall-yes"),
                        Some(msg(PluginMsg::ConfirmUninstall))
                    ),
                    ui::ghost_button(
                        t,
                        t!("plugins-cancel"),
                        Some(msg(PluginMsg::CancelUninstall))
                    ),
                ]
                .spacing(t.spacing.x(1.0)),
            ]
            .spacing(t.spacing.x(1.0))
            .into();
        }
        let busy = matches!(plugins.install, InstallState::Fetching(_));
        let mut actions = row![].spacing(t.spacing.x(1.0)).align_y(Alignment::Center);
        if plugins.installed(index).is_some() {
            actions = actions.push(ui::secondary_button(
                t,
                t!("plugins-check-update"),
                (!busy).then(|| msg(PluginMsg::CheckUpdate(index))),
            ));
        }
        if let Some(previous) = &entry.previous {
            actions = actions.push(ui::secondary_button(
                t,
                t!("plugins-rollback", version = previous.as_str()),
                Some(msg(PluginMsg::Rollback(index))),
            ));
        }
        actions = actions.push(ui::link_button(
            t,
            t!("plugins-uninstall"),
            Some(msg(PluginMsg::Uninstall(index))),
        ));
        actions.into()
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
