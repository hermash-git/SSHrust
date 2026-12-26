//! Accueil : liste des hôtes (écran 1 de `docs/ecrans.md`) et modales.

use std::collections::HashSet;

use iced::widget::{
    Space, button, checkbox, column, container, mouse_area, opaque, row, scrollable, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_core::{Host, HostAuth, Protocol, folder_ancestors, normalize_folder};

use crate::app::{App, Message, Modal, SECRET_INPUT, SecretKind};
use crate::locking::VaultMessage;
use crate::sftp_session::Direction;
use crate::ui::{self, Status};
use crate::{fonts, storage, t};

/// Cartes d'hôtes par rangée.
const COLUMNS: usize = 3;
/// Largeur minimale d'une carte : en dessous, une colonne de moins.
const CARD_MIN_WIDTH: f32 = 240.0;
/// En dessous de cette largeur de page, les boutons passent sous le titre.
const NARROW_PAGE: f32 = 760.0;

/// Colonnes de cartes pour une page de largeur `width` (marges et espaces ôtés).
fn columns_for(width: f32, spacing: f32, margins: f32) -> usize {
    let room = (width - margins).max(0.0);
    (((room + spacing) / (CARD_MIN_WIDTH + spacing)) as usize).clamp(1, COLUMNS)
}
/// Hauteur fixe d'une carte (cartes alignées même sans étiquette).
const CARD_HEIGHT: f32 = 136.0;

impl App {
    /// Hôtes filtrés par la recherche, triés par groupe (« Sans groupe » en dernier) puis nom.
    pub(crate) fn visible_hosts(&self) -> Vec<&Host> {
        let Ok(store) = &self.store else {
            return Vec::new();
        };
        let mut hosts: Vec<&Host> = store
            .hosts()
            .iter()
            .filter(|h| h.matches(&self.search))
            .filter(|h| !self.online_only || self.host_online(h.id))
            .collect();
        hosts.sort_by_key(|h| {
            (
                h.group.is_none(),
                h.group.clone().unwrap_or_default().to_lowercase(),
                h.name.to_lowercase(),
            )
        });
        hosts
    }

    /// Sections de la page : un dossier (chemin) et ses hôtes directs, parents compris même
    /// sans hôte direct (pour régler leurs valeurs héritées), puis les hôtes sans dossier.
    /// Les sous-dossiers d'un dossier replié sont masqués.
    fn grouped_hosts(&self) -> Vec<(Option<String>, Vec<&Host>)> {
        let hosts = self.visible_hosts();
        let folder = |h: &Host| h.group.as_deref().and_then(normalize_folder);
        let mut paths: Vec<String> = hosts
            .iter()
            .filter_map(|h| folder(h))
            .flat_map(|p| folder_ancestors(&p))
            .collect();
        paths.sort_by_key(|p| p.to_lowercase());
        paths.dedup();
        let mut sections: Vec<(Option<String>, Vec<&Host>)> = paths
            .into_iter()
            .filter(|p| {
                !folder_ancestors(p)
                    .iter()
                    .skip(1)
                    .any(|parent| self.collapsed.contains(parent))
            })
            .map(|p| {
                let direct = hosts
                    .iter()
                    .filter(|h| folder(h).as_deref() == Some(p.as_str()))
                    .copied()
                    .collect();
                (Some(p), direct)
            })
            .collect();
        let loose: Vec<&Host> = hosts
            .iter()
            .filter(|h| folder(h).is_none())
            .copied()
            .collect();
        if !loose.is_empty() {
            sections.push((None, loose));
        }
        sections
    }

    pub(crate) fn home_view(&self) -> Element<'_, Message> {
        // La largeur réelle de la page décide des colonnes et de la place des boutons.
        iced::widget::responsive(move |size| self.host_list(size.width)).into()
    }

    /// Formulaire d'hôte en modale au-dessus de toute la fenêtre, sur un voile.
    pub(crate) fn form_overlay<'a>(&'a self, base: Element<'a, Message>) -> Element<'a, Message> {
        let Some(form) = &self.form else {
            return base;
        };
        let veil = Color {
            a: 0.8,
            ..self.theme.colors.veil
        };
        stack![
            base,
            opaque(
                container(form.view(&self.theme).map(Message::Form))
                    .center(Length::Fill)
                    .padding(self.theme.spacing.x(3.0))
                    .style(move |_| ui::surface(veil, None))
            ),
        ]
        .into()
    }

    fn host_status(&self, id: u64) -> Status {
        if self.host_online(id) {
            Status::Ok
        } else {
            Status::Idle
        }
    }

    /// « 6 hôtes · 3 dossiers · 2 en ligne maintenant ».
    fn hosts_summary(&self) -> String {
        let Ok(store) = &self.store else {
            return String::new();
        };
        let hosts = store.hosts();
        // Dossiers, parents compris (« Client/Site » compte « Client » et « Client/Site »).
        let groups: HashSet<String> = hosts
            .iter()
            .filter_map(|h| h.group.as_deref().and_then(normalize_folder))
            .flat_map(|p| folder_ancestors(&p))
            .collect();
        let online = hosts.iter().filter(|h| self.host_online(h.id)).count();
        t!(
            "home-summary",
            hosts = hosts.len(),
            groups = groups.len(),
            online = online
        )
    }

    fn host_list(&self, width: f32) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let can_edit = self.store.is_ok();
        let narrow = width < NARROW_PAGE;
        let title = column![
            text(t!("page-hosts")).size(t.text.h1).color(c.text),
            text(self.hosts_summary())
                .size(t.text.md)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));
        let actions = row![
            ui::secondary_button(
                t,
                t!("home-import-ssh-config"),
                can_edit.then_some(Message::ImportSshConfig)
            ),
            ui::primary_button(t, t!("home-new-host"), can_edit.then_some(Message::NewHost)),
        ]
        .spacing(t.spacing.x(1.5))
        .align_y(Alignment::Center);
        // Page étroite : les boutons sous le titre, jamais coupés.
        let header: Element<'_, Message> = if narrow {
            column![title, actions.wrap().vertical_spacing(t.spacing.x(1.0))]
                .spacing(t.spacing.x(2.0))
                .into()
        } else {
            row![title, Space::new().width(Length::Fill), actions]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center)
                .into()
        };

        let filters = row![
            container(ui::search_input(
                t,
                &t!("home-search"),
                &self.search,
                Message::Search
            ))
            .width(if narrow {
                Length::Fill
            } else {
                Length::Fixed(360.0)
            }),
            self.filter_chip(
                t!("home-filter-all"),
                !self.online_only,
                Message::OnlineOnly(false)
            ),
            self.filter_chip(
                t!("home-filter-online"),
                self.online_only,
                Message::OnlineOnly(true)
            ),
        ]
        .spacing(t.spacing.x(1.5))
        .align_y(Alignment::Center);

        let mut page = column![header, filters].spacing(t.spacing.x(3.0));
        if let Err(error) = &self.store {
            page = page.push(self.banner(
                t!("home-store-unreadable", error = error.as_str()),
                true,
                false,
            ));
        }
        if let Some((message, is_error)) = &self.notice {
            page = page.push(self.banner(message.clone(), *is_error, true));
        }

        let total = self.store.as_ref().map_or(0, |s| s.hosts().len());
        let content: Element<'_, Message> = if total == 0 {
            ui::empty_state(
                t,
                t!("home-empty"),
                t!("home-empty-hint"),
                row![
                    ui::primary_button(
                        t,
                        t!("home-add-first"),
                        can_edit.then_some(Message::NewHost)
                    ),
                    ui::secondary_button(
                        t,
                        t!("home-import-ssh-config"),
                        can_edit.then_some(Message::ImportSshConfig)
                    ),
                ]
                .spacing(t.spacing.x(1.0))
                .into(),
            )
        } else if self.visible_hosts().is_empty() {
            ui::empty_state(
                t,
                t!("home-no-result"),
                t!("home-no-result-hint"),
                ui::secondary_button(t, t!("home-show-all"), Some(Message::ClearFilters)),
            )
        } else {
            // Marges de la page (4 + 2) et du défilement (2).
            let columns = columns_for(width, t.spacing.x(2.5), t.spacing.x(8.0));
            let mut grid = column![].spacing(t.spacing.x(3.0));
            let groups = self.grouped_hosts();
            let count = groups.len();
            for (index, (path, hosts)) in groups.into_iter().enumerate() {
                grid = grid.push(self.group_section(path, hosts, index + 1 == count, columns));
            }
            if self.ssh_config_new > 0 && can_edit {
                grid = grid.push(self.import_banner());
            }
            scrollable(container(grid).padding(iced::Padding {
                right: t.spacing.x(2.0),
                ..iced::Padding::ZERO
            }))
            .height(Length::Fill)
            .into()
        };

        container(page.push(content))
            .padding(iced::Padding {
                top: t.spacing.x(3.5),
                bottom: 0.0,
                left: t.spacing.x(4.0),
                right: t.spacing.x(2.0),
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Filtre « pilule » : fond sarcelle teinté quand il est actif.
    fn filter_chip<'a>(
        &self,
        label: String,
        active: bool,
        on_press: Message,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let radius = t.radius.md;
        button(
            text(label)
                .size(t.text.base)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .padding([t.spacing.x(1.0), t.spacing.x(2.0)])
        .on_press(on_press)
        .style(move |_, status| button::Style {
            background: match (active, status) {
                (true, _) => Some(Background::Color(c.primary_tint)),
                (false, button::Status::Hovered | button::Status::Pressed) => {
                    Some(Background::Color(c.surface))
                }
                _ => None,
            },
            text_color: if active { c.primary } else { c.text_muted },
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
    }

    /// Un groupe : titre cliquable (replier), cartes sur trois colonnes, menu contextuel
    /// éventuel sous la rangée de l'hôte concerné.
    fn group_section<'a>(
        &'a self,
        path: Option<String>,
        hosts: Vec<&'a Host>,
        last: bool,
        columns: usize,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        // Clé du repli : le chemin, ou le nom affiché pour les hôtes sans dossier.
        let key = path.clone().unwrap_or_else(|| t!("home-no-group"));
        let collapsed = self.collapsed.contains(&key);
        // Dernier niveau seulement : les parents sont affichés au-dessus, en retrait.
        let (name, depth) = match &path {
            Some(p) => (
                p.rsplit('/').next().unwrap_or(p).to_owned(),
                p.matches('/').count(),
            ),
            None => (key.clone(), 0),
        };
        // Hôtes du dossier et de ses sous-dossiers (un parent sans hôte direct n'affiche pas 0).
        let total = match &path {
            Some(p) => self
                .visible_hosts()
                .iter()
                .filter(|h| {
                    h.group
                        .as_deref()
                        .and_then(normalize_folder)
                        .is_some_and(|g| g == *p || g.starts_with(&format!("{p}/")))
                })
                .count(),
            None => hosts.len(),
        };
        let title = format!(
            "{}  ·  {}{}",
            name.to_uppercase(),
            total,
            if collapsed { "  ▸" } else { "" }
        );
        let mut header = row![].spacing(t.spacing.x(1.0)).align_y(Alignment::Center);
        let settings = path
            .as_deref()
            .and_then(|p| self.store.as_ref().ok().and_then(|s| s.folder(p)));
        if let Some(color) = settings.and_then(|f| f.color) {
            header = header.push(ui::status_dot_color(
                t,
                crate::highlights::mark_color(t, color),
            ));
        }
        header = header.push(
            mouse_area(text(title).size(t.text.sm).color(c.text_muted))
                .on_press(Message::ToggleGroup(key))
                .interaction(iced::mouse::Interaction::Pointer),
        );
        if let Some(p) = &path
            && self.store.is_ok()
        {
            header = header.push(ui::link_button(
                t,
                t!("home-folder-settings"),
                Some(Message::EditFolder(p.clone())),
            ));
        }
        let mut section = column![header].spacing(t.spacing.x(1.5));
        let indent = depth as f32 * t.spacing.x(2.5);
        if collapsed {
            return container(section)
                .padding(iced::Padding {
                    left: indent,
                    ..iced::Padding::ZERO
                })
                .into();
        }
        // Le dernier groupe se termine par la carte « + Ajouter un hôte ».
        let mut cards: Vec<Element<'a, Message>> = Vec::new();
        let mut menus: Vec<Option<&'a Host>> = Vec::new();
        for host in &hosts {
            cards.push(self.host_card(host));
            menus.push((self.menu == Some(host.id)).then_some(*host));
        }
        if last && self.store.is_ok() {
            cards.push(self.add_card());
            menus.push(None);
        }
        let mut cards = cards.into_iter();
        let mut menus = menus.into_iter();
        loop {
            let line: Vec<Element<'a, Message>> = cards.by_ref().take(columns).collect();
            if line.is_empty() {
                break;
            }
            let menu = menus.by_ref().take(line.len()).flatten().next();
            let mut grid_row = row![].spacing(t.spacing.x(2.5));
            let filled = line.len();
            for card in line {
                grid_row = grid_row.push(container(card).width(Length::Fill));
            }
            for _ in filled..columns {
                grid_row = grid_row.push(Space::new().width(Length::Fill));
            }
            section = section.push(grid_row);
            if let Some(host) = menu {
                section = section.push(self.host_menu(host));
            }
        }
        container(section)
            .padding(iced::Padding {
                left: indent,
                ..iced::Padding::ZERO
            })
            .into()
    }

    fn host_card<'a>(&'a self, host: &'a Host) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let selected = self.selected == Some(host.id);
        let online = self.host_online(host.id);
        let auth = match host.auth {
            HostAuth::Password | HostAuth::Inherit => t!("auth-password"),
            HostAuth::Key { .. } => t!("auth-key"),
            HostAuth::Agent => t!("auth-agent"),
        };
        let (status, status_color) = match (online, host.last_connected) {
            (true, _) => (t!("home-session-open"), c.success),
            (false, Some(then)) => (
                t!(
                    "home-connected-ago",
                    ago = storage::relative_time(storage::now_secs(), then)
                ),
                c.text_subtle,
            ),
            (false, None) => (t!("home-never-connected"), c.text_subtle),
        };
        let ssh = host.protocol.is_ssh();
        let mut tags = row![].spacing(t.spacing.x(0.75));
        // Telnet : repère rouge en premier, toujours affiché ; série : réglages de la ligne.
        match host.protocol {
            Protocol::Telnet => tags = tags.push(ui::unencrypted_pill(t)),
            Protocol::Serial => tags = tags.push(ui::serial_pill(t, &host.serial_settings())),
            Protocol::Ssh => {}
        }
        for tag in &host.tags {
            tags = tags.push(ui::tag_chip(t, tag));
        }
        let mut footer = row![
            text(status).size(t.text.sm).color(status_color),
            Space::new().width(Length::Fill),
            ui::link_button(t, "Terminal", Some(Message::OpenHost(host.id))),
        ];
        // SFTP : SSH seulement.
        if ssh {
            footer = footer
                .push(text("·").size(t.text.sm).color(c.text_subtle))
                .push(ui::link_button(t, "SFTP", Some(Message::OpenSftp(host.id))));
        }
        let footer = footer.spacing(t.spacing.x(0.75)).align_y(Alignment::Center);
        let radius = t.radius.lg;
        mouse_area(
            container(
                column![
                    row![
                        ui::status_dot(t, self.host_status(host.id)),
                        text(host.name.as_str())
                            .size(t.text.xl)
                            .font(ui::SEMIBOLD)
                            .color(c.text),
                        // Couleur de repère (propre ou héritée du dossier).
                        host.color
                            .map(|color| ui::color_bar(crate::highlights::mark_color(t, color))),
                    ]
                    .spacing(t.spacing.x(1.25))
                    .align_y(Alignment::Center),
                    text(if ssh {
                        format!("{} · {auth}", host.label())
                    } else {
                        host.label()
                    })
                    .size(t.text.md)
                    .color(c.text_muted)
                    // Une adresse longue se coupe dans la carte au lieu d'en sortir.
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                    container(tags).height(22),
                    footer,
                ]
                .spacing(t.spacing.x(1.25)),
            )
            .padding([t.spacing.x(2.0), t.spacing.x(2.5)])
            .width(Length::Fill)
            .height(CARD_HEIGHT)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(Background::Color(if selected {
                    c.surface_2
                } else {
                    c.surface
                })),
                border: Border {
                    color: if selected { c.primary } else { c.border },
                    width: 1.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            }),
        )
        .on_press(Message::SelectHost(host.id))
        .on_double_click(Message::OpenHost(host.id))
        .on_right_press(Message::HostMenu(host.id))
        .into()
    }

    /// Carte « + Ajouter un hôte ».
    fn add_card(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let radius = t.radius.lg;
        button(
            container(
                text(t!("home-add-host"))
                    .size(t.text.base)
                    .font(ui::SEMIBOLD),
            )
            .center(Length::Fill),
        )
        .width(Length::Fill)
        .height(CARD_HEIGHT)
        .on_press(Message::NewHost)
        .style(move |_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered | button::Status::Pressed => c.surface,
                _ => c.background,
            })),
            text_color: c.primary,
            border: Border {
                color: c.border_strong,
                width: 1.0,
                radius: radius.into(),
            },
            ..button::Style::default()
        })
        .into()
    }

    /// Bandeau « N hôtes détectés dans ~/.ssh/config ».
    fn import_banner(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let count = self.ssh_config_new;
        let title = t!("home-import-banner", count = count);
        let radius = t.radius.lg;
        container(
            row![
                column![
                    text(title).size(t.text.lg).color(c.text),
                    text(t!("home-import-banner-hint"))
                        .size(t.text.md)
                        .color(c.text_muted),
                ]
                .spacing(t.spacing.x(0.5))
                .width(Length::Fill),
                ui::secondary_button(t, t!("home-import"), Some(Message::ImportSshConfig)),
            ]
            .align_y(Alignment::Center),
        )
        .padding([t.spacing.x(2.0), t.spacing.x(3.0)])
        .width(Length::Fill)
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

    /// Menu contextuel (clic droit), affiché sous la ligne de l'hôte.
    fn host_menu<'a>(&'a self, host: &'a Host) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        container(
            row![
                ui::ghost_button(t, t!("menu-connect"), Some(Message::OpenHost(host.id))),
                ui::ghost_button(
                    t,
                    t!("menu-open-sftp"),
                    (host.protocol == Protocol::Ssh).then_some(Message::OpenSftp(host.id))
                ),
                ui::ghost_button(t, t!("menu-edit"), Some(Message::EditHost(host.id))),
                ui::ghost_button(
                    t,
                    t!("menu-duplicate"),
                    Some(Message::DuplicateHost(host.id))
                ),
                ui::danger_button(t, t!("common-delete"), Some(Message::AskDelete(host.id))),
                ui::ghost_button(
                    t,
                    t!("menu-forget-secret"),
                    self.vault_contains(host.id)
                        .then_some(Message::Vault(VaultMessage::Forget(host.id)))
                ),
                Space::new().width(Length::Fill),
                ui::ghost_button(t, "×", Some(Message::CloseMenu)),
            ]
            .spacing(t.spacing.x(0.5))
            .align_y(Alignment::Center),
        )
        .padding(t.spacing.x(0.5))
        .width(Length::Fill)
        .style(move |_| ui::surface(c.surface_2, Some(c.border_strong)))
        .into()
    }

    fn banner(&self, message: String, is_error: bool, dismissible: bool) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let (background, color) = if is_error {
            (c.error_tint, c.error)
        } else {
            (c.primary_tint, c.primary)
        };
        let mut content = row![
            text(message)
                .size(t.text.md)
                .color(color)
                .width(Length::Fill)
        ]
        .align_y(Alignment::Center);
        if dismissible {
            content = content.push(ui::ghost_button(t, "×", Some(Message::DismissNotice)));
        }
        let radius = t.radius.sm;
        container(content)
            .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
            .width(Length::Fill)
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

    pub(crate) fn modal_view<'a>(
        &'a self,
        base: Element<'a, Message>,
        modal: &'a Modal,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let card: Element<'a, Message> = match modal {
            Modal::Secret(prompt) => {
                let host = self.host(prompt.host_id);
                let (title, placeholder) = match prompt.kind {
                    SecretKind::Password => (t!("secret-password"), t!("secret-password")),
                    SecretKind::Passphrase => {
                        (t!("secret-passphrase-title"), t!("secret-passphrase"))
                    }
                    SecretKind::Action { tab, .. } => {
                        let expect = self
                            .tabs
                            .iter()
                            .find(|t| t.id == tab)
                            .and_then(|t| t.logon.as_ref())
                            .map(|run| run.current().expect.clone())
                            .unwrap_or_default();
                        (
                            t!("secret-action-title", expect = expect.as_str()),
                            t!("secret-action"),
                        )
                    }
                    SecretKind::DockerSudo { files, .. } => (
                        if files {
                            t!("secret-files-sudo-title")
                        } else {
                            t!("secret-docker-sudo-title")
                        },
                        t!("secret-docker-sudo"),
                    ),
                    SecretKind::SessionPassword { tab, password } => {
                        let name = self
                            .tab_passwords(tab)
                            .into_iter()
                            .find(|p| p.id == password)
                            .map(|p| p.name)
                            .unwrap_or_default();
                        (
                            t!("secret-session-password-title", name = name.as_str()),
                            t!("secret-session-password"),
                        )
                    }
                };
                // Telnet : ni mémorisation ni trousseau, et l'avertissement « en clair ».
                let telnet = match prompt.kind {
                    SecretKind::Action { tab, .. } | SecretKind::SessionPassword { tab, .. } => {
                        self.tab_is_telnet(tab)
                    }
                    _ => false,
                };
                // sudo pour Docker : ce que ça veut dire, et les mots de passe enregistrés de
                // l'hôte utilisables sans invite.
                let sudo = match prompt.kind {
                    SecretKind::DockerSudo { retry, files } => {
                        let why = if files {
                            t!("secret-files-sudo-info")
                        } else {
                            t!("secret-docker-sudo-info")
                        };
                        let mut info = column![ui::danger_box(t, why)].spacing(t.spacing.x(1.0));
                        if retry {
                            info = info.push(
                                text(t!("secret-docker-sudo-retry"))
                                    .size(t.text.md)
                                    .color(c.error),
                            );
                        }
                        let saved = self.docker_sudo_saved(prompt.host_id);
                        if !saved.is_empty() {
                            let mut buttons = row![].spacing(t.spacing.x(1.0));
                            for (id, name) in saved {
                                buttons = buttons.push(ui::secondary_button(
                                    t,
                                    t!("secret-docker-sudo-saved", name = name.as_str()),
                                    Some(Message::DockerSudoSaved(id)),
                                ));
                            }
                            info = info.push(buttons);
                        }
                        Some(info)
                    }
                    _ => None,
                };
                column![
                    text(title).size(t.text.h4).color(c.text),
                    ui::caption(t, host.map(Host::label).unwrap_or_default()),
                    sudo.map_or_else(|| Element::from(Space::new()), Element::from),
                    ui::secret_field(
                        t,
                        &placeholder,
                        prompt.value.as_str(),
                        SECRET_INPUT,
                        Message::SecretInput,
                        Message::SecretSubmit,
                    ),
                    if telnet {
                        ui::danger_box(t, t!("secret-telnet-cleartext"))
                    } else {
                        checkbox(prompt.remember)
                            .label(t!("secret-remember"))
                            .on_toggle(Message::SecretRemember)
                            .size(t.text.base)
                            .text_size(t.text.md)
                            .into()
                    },
                    if telnet || matches!(prompt.kind, SecretKind::DockerSudo { .. }) {
                        Space::new().into()
                    } else if self.vault.vault().is_some() {
                        Element::from(
                            checkbox(prompt.save_to_vault)
                                .label(t!("secret-save-to-vault"))
                                .on_toggle(Message::SecretSaveToVault)
                                .size(t.text.base)
                                .text_size(t.text.md),
                        )
                    } else {
                        ui::caption(t, t!("secret-vault-needed"))
                    },
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, t!("common-cancel"), Some(Message::CancelModal)),
                        ui::primary_button(t, t!("common-ok"), Some(Message::SecretSubmit)),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::ConfirmDelete(id) => {
                let name = self
                    .host(*id)
                    .map_or_else(|| t!("delete-this-host"), |h| h.name.clone());
                let users: Vec<String> = self.store.as_ref().map_or(Vec::new(), |s| {
                    s.used_as_jump_by(*id)
                        .iter()
                        .map(|h| t!("quoted", text = h.name.as_str()))
                        .collect()
                });
                let mut warning = column![];
                if !users.is_empty() {
                    warning = warning.push(
                        text(t!("delete-jump-warning", hosts = users.join(", ")))
                            .size(t.text.md)
                            .color(c.warning),
                    );
                }
                column![
                    text(t!("delete-title", name = name))
                        .size(t.text.h4)
                        .color(c.text),
                    text(t!("delete-hint")).size(t.text.md).color(c.text_muted),
                    warning,
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, t!("common-cancel"), Some(Message::CancelModal)),
                        ui::danger_button(t, t!("common-delete"), Some(Message::ConfirmDelete)),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::ConfirmDockerShell {
                host_id,
                container,
                plugin,
            } => {
                let host = self
                    .host(*host_id)
                    .map(|h| h.name.clone())
                    .unwrap_or_default();
                let sudo = self
                    .docker
                    .links
                    .get(host_id)
                    .and_then(|l| l.sudo)
                    .unwrap_or(false);
                let mut body = column![
                    text(t!(
                        "docker-shell-title",
                        container = sshrust_core::docker_cli::short_container(container),
                        host = host.as_str()
                    ))
                    .size(t.text.h4)
                    .color(c.text),
                    text(t!("docker-shell-body", plugin = plugin.as_str()))
                        .size(t.text.md)
                        .color(c.text_muted),
                ]
                .spacing(t.spacing.x(1.5));
                if sudo {
                    body = body.push(ui::warning_box(t, t!("docker-shell-sudo")));
                }
                column![
                    body,
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, t!("common-cancel"), Some(Message::CancelModal)),
                        ui::primary_button(
                            t,
                            t!("docker-shell-open"),
                            Some(Message::ConfirmDockerShell)
                        ),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::ConfirmProposedHosts(proposal) => {
                let mut list = column![].spacing(t.spacing.x(0.5));
                for host in proposal.hosts.iter().take(12) {
                    let mut line = row![
                        text(host.name.as_str()).size(t.text.md).color(c.text),
                        text(host.address.as_str())
                            .size(t.text.sm)
                            .font(crate::fonts::MONO)
                            .color(c.text_muted),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .align_y(iced::Alignment::Center);
                    for tag in &host.tags {
                        line = line.push(ui::tag_chip(t, tag));
                    }
                    list = list.push(line);
                }
                if proposal.hosts.len() > 12 {
                    list = list.push(
                        text(t!("proposed-hosts-more", count = proposal.hosts.len() - 12))
                            .size(t.text.sm)
                            .color(c.text_subtle),
                    );
                }
                let mut body = column![
                    text(t!(
                        "proposed-hosts-title",
                        plugin = proposal.plugin.as_str(),
                        count = proposal.hosts.len()
                    ))
                    .size(t.text.h4)
                    .color(c.text),
                    text(t!("proposed-hosts-body", folder = proposal.folder.as_str()))
                        .size(t.text.md)
                        .color(c.text_muted),
                    iced::widget::scrollable(list).height(Length::Shrink),
                ]
                .spacing(t.spacing.x(1.5));
                if !proposal.existing.is_empty() {
                    body = body.push(
                        text(t!(
                            "proposed-hosts-existing",
                            count = proposal.existing.len()
                        ))
                        .size(t.text.sm)
                        .color(c.text_subtle),
                    );
                }
                column![
                    body,
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, t!("common-cancel"), Some(Message::CancelModal)),
                        ui::primary_button(
                            t,
                            t!("proposed-hosts-add", count = proposal.hosts.len()),
                            Some(Message::ConfirmProposedHosts)
                        ),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::ConfirmOverwrite {
                direction,
                local_dir,
                remote_dir,
                conflicts,
                ..
            } => {
                let place = match direction {
                    Direction::Upload => t!("overwrite-on-server", dir = remote_dir.as_str()),
                    Direction::Download => t!(
                        "overwrite-on-computer",
                        dir = local_dir.display().to_string()
                    ),
                };
                let (title, body) = match conflicts.as_slice() {
                    [one] => (
                        t!("overwrite-one-title"),
                        t!("overwrite-one", name = one.as_str(), place = place.as_str()),
                    ),
                    many => {
                        let mut list: Vec<String> = many
                            .iter()
                            .take(5)
                            .map(|n| t!("quoted", text = n.as_str()))
                            .collect();
                        if many.len() > 5 {
                            list.push(t!("overwrite-and-others", count = many.len() - 5));
                        }
                        (
                            t!("overwrite-many-title", count = many.len()),
                            t!(
                                "overwrite-many",
                                names = list.join(", "),
                                place = place.as_str()
                            ),
                        )
                    }
                };
                column![
                    text(title).size(t.text.h4).color(c.text),
                    text(body).size(t.text.md).color(c.text_muted),
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, t!("common-cancel"), Some(Message::CancelModal)),
                        ui::danger_button(
                            t,
                            t!("overwrite-replace"),
                            Some(Message::ConfirmOverwrite)
                        ),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::HostKeyUnknown {
                host_id,
                fingerprint,
                key_type,
                other_types,
                ..
            } => {
                let label = self.host(*host_id).map(Host::label).unwrap_or_default();
                let radius = t.radius.md;
                let key_box = container(
                    column![
                        text(t!("hostkey-fingerprint", kind = key_type.as_str()))
                            .size(t.text.xs)
                            .color(c.text_subtle),
                        text(fingerprint.as_str())
                            .font(fonts::MONO)
                            .size(t.text.sm)
                            .color(c.text),
                    ]
                    .spacing(t.spacing.x(0.75)),
                )
                .padding(t.spacing.x(1.5))
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(c.background)),
                    border: Border {
                        color: c.border,
                        width: 1.0,
                        radius: radius.into(),
                    },
                    ..container::Style::default()
                });
                let mut content = column![
                    text(t!("hostkey-unknown-title"))
                        .size(t.text.h3)
                        .color(c.text),
                    text(t!("hostkey-unknown", host = label))
                        .size(t.text.base)
                        .color(c.text_muted),
                    key_box,
                ]
                .spacing(t.spacing.x(2.0));
                if *other_types {
                    content = content.push(
                        text(t!("hostkey-other-type"))
                            .size(t.text.md)
                            .color(c.warning),
                    );
                }
                content
                    .push(
                        row![
                            Space::new().width(Length::Fill),
                            ui::secondary_button(
                                t,
                                t!("common-cancel"),
                                Some(Message::CancelModal)
                            ),
                            ui::primary_button(
                                t,
                                t!("hostkey-trust-and-connect"),
                                Some(Message::AcceptHostKey)
                            ),
                        ]
                        .spacing(t.spacing.x(1.0)),
                    )
                    .into()
            }
            Modal::HostKeyChanged {
                host_id,
                fingerprint,
                key_type,
                recorded,
                removal,
                replacement: _,
                confirm,
            } => {
                let host = self.host(*host_id);
                let name = host.map_or("", |h| h.name.trim());
                let address = host.map_or(String::new(), |h| h.address.clone());
                let radius = t.radius.md;
                // Encadré d'empreinte : titre en capitales, empreinte (type) en police mono.
                let key_box = |title: String, fp: &str, kind: &str, alert: bool| {
                    container(
                        column![
                            text(title).size(t.text.xs).color(if alert {
                                c.error
                            } else {
                                c.text_subtle
                            }),
                            text(format!("{fp}   ({kind})"))
                                .font(fonts::MONO)
                                .size(t.text.sm)
                                .color(c.text),
                        ]
                        .spacing(t.spacing.x(0.75)),
                    )
                    .padding([t.spacing.x(1.5), t.spacing.x(1.5)])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c.background)),
                        border: Border {
                            color: if alert { c.error } else { c.border },
                            width: 1.0,
                            radius: radius.into(),
                        },
                        ..container::Style::default()
                    })
                };
                let icon = container(text("!").size(t.text.h3).color(c.warning))
                    .center(40)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c.warning_tint)),
                        border: Border {
                            radius: 20.0.into(),
                            ..Border::default()
                        },
                        ..container::Style::default()
                    });
                let mut content = column![
                    icon,
                    text(t!("hostkey-changed-title"))
                        .size(t.text.h3)
                        .color(c.text),
                    text(t!(
                        "hostkey-changed",
                        name = name,
                        address = address.as_str()
                    ))
                    .size(t.text.base)
                    .color(c.text_muted),
                    key_box(t!("hostkey-recorded"), &recorded.0, &recorded.1, false),
                    key_box(t!("hostkey-received"), fingerprint, key_type, true),
                    text(t!("hostkey-doubt")).size(t.text.md).color(c.warning),
                ]
                .spacing(t.spacing.x(2.0));
                // Remplacement VOLONTAIRE, après avoir retapé le nom exact de l'hôte. Si
                // l'ancienne clé est chez OpenSSH, `removal` explique qu'elle y reste.
                if !removal.is_empty() {
                    content = content.push(
                        text(removal.as_str())
                            .font(fonts::MONO)
                            .size(t.text.xs)
                            .color(c.text_muted),
                    );
                }
                let confirmed = crate::app::replace_confirmed(confirm, name);
                content = content.push(
                    column![
                        text(t!("hostkey-retype", name = name))
                            .size(t.text.sm)
                            .color(c.text_muted),
                        ui::text_field(t, name, confirm, false, Message::ReplaceConfirm),
                    ]
                    .spacing(t.spacing.x(1.0)),
                );
                let trust: Element<'a, Message> = container(ui::danger_button(
                    t,
                    t!("hostkey-trust-new"),
                    confirmed.then_some(Message::ReplaceHostKey),
                ))
                .width(Length::Fill)
                .into();
                content
                    .push(
                        row![
                            container(ui::primary_button(
                                t,
                                t!("hostkey-cancel-connection"),
                                Some(Message::CancelModal)
                            ))
                            .width(Length::Fill),
                            trust,
                        ]
                        .spacing(t.spacing.x(1.5)),
                    )
                    .push(ui::caption(t, t!("hostkey-blocked")))
                    .into()
            }
        };
        // Les modales de clé d'hôte affichent l'empreinte complète sur une seule ligne.
        let (width, border_color) = match modal {
            Modal::HostKeyChanged { .. } => (580, c.warning_tint),
            Modal::HostKeyUnknown { .. } => (560, c.border_strong),
            _ => (440, c.border_strong),
        };
        let radius = t.radius.xl;
        let card = container(card)
            .width(width)
            .padding(t.spacing.x(3.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(c.surface)),
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            });
        let backdrop = Color { a: 0.8, ..c.veil };
        stack![
            base,
            opaque(
                container(card)
                    .center(Length::Fill)
                    .style(move |_| ui::surface(backdrop, None))
            ),
        ]
        .into()
    }
}

#[cfg(test)]
mod tests {
    use sshrust_core::{Folder, HostStore, KnownHosts};

    use super::*;
    use crate::form::{AuthChoice, FormMessage, HostForm};

    #[test]
    fn narrow_pages_get_fewer_card_columns() {
        // Marges 64, espace 20 : 3 cartes de 240 demandent 760 + 64.
        assert_eq!(columns_for(1400.0, 20.0, 64.0), 3);
        assert_eq!(columns_for(824.0, 20.0, 64.0), 3);
        assert_eq!(columns_for(823.0, 20.0, 64.0), 2);
        assert_eq!(columns_for(564.0, 20.0, 64.0), 2);
        assert_eq!(columns_for(563.0, 20.0, 64.0), 1);
        assert_eq!(columns_for(400.0, 20.0, 64.0), 1);
        assert_eq!(columns_for(0.0, 20.0, 64.0), 1);
    }
    use crate::settings::Settings;

    fn dir() -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-folders-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn host(name: &str, folder: Option<&str>) -> Host {
        Host {
            passwords: Vec::new(),
            id: 0,
            name: name.into(),
            address: format!("{name}.example"),
            port: 22,
            user: String::new(),
            auth: HostAuth::Inherit,
            group: folder.map(Into::into),
            tags: Vec::new(),
            fingerprint: None,
            last_connected: None,
            tunnels: Vec::new(),
            jump: None,
            import_jump: None,
            highlights: Vec::new(),
            buttons: Vec::new(),
            log: false,
            color: None,
            actions: Vec::new(),
            protocol: Default::default(),
            serial: None,
        }
    }

    /// « sw » dans Client › Site, « web » dans Client, « loose » sans dossier, « bastion »
    /// dans Infra.
    fn app() -> (App, [u64; 4]) {
        let mut store = HostStore::load(dir().join("hosts.toml")).unwrap();
        let sw = store.upsert(host("sw", Some("Client/Site")));
        let web = store.upsert(host("web", Some("Client")));
        let loose = store.upsert(Host {
            user: "me".into(),
            auth: HostAuth::Password,
            ..host("loose", None)
        });
        let bastion = store.upsert(Host {
            user: "jump".into(),
            ..host("bastion", Some("Infra"))
        });
        let mut app = App::with(None, Settings::default(), None);
        app.store = Ok(store);
        (app, [sw, web, loose, bastion])
    }

    fn known_hosts() -> KnownHosts {
        let dir = dir();
        KnownHosts::new(dir.join("known_hosts"), vec![dir.join("openssh")])
    }

    fn sections(app: &App) -> Vec<(Option<String>, Vec<String>)> {
        app.grouped_hosts()
            .into_iter()
            .map(|(p, hosts)| (p, hosts.iter().map(|h| h.name.clone()).collect()))
            .collect()
    }

    #[test]
    fn nested_folders_show_their_parents_and_hide_under_a_collapsed_parent() {
        let (mut app, _) = app();
        let some = |p: &str| Some(p.to_owned());
        assert_eq!(
            sections(&app),
            [
                (some("Client"), vec!["web".to_owned()]),
                (some("Client/Site"), vec!["sw".to_owned()]),
                (some("Infra"), vec!["bastion".to_owned()]),
                (None, vec!["loose".to_owned()]),
            ]
        );
        // Un dossier parent sans hôte direct a quand même sa section (pour ses réglages).
        app.search = "sw".into();
        assert_eq!(
            sections(&app),
            [
                (some("Client"), vec![]),
                (some("Client/Site"), vec!["sw".to_owned()])
            ]
        );
        app.search.clear();
        let _ = app.update(Message::ToggleGroup("Client".into()));
        let shown: Vec<_> = sections(&app).into_iter().map(|(p, _)| p).collect();
        assert_eq!(shown, [some("Client"), some("Infra"), None]);
    }

    #[test]
    fn folder_settings_are_saved_and_editing_a_host_keeps_inheriting() {
        let (mut app, [sw, web, _, bastion]) = app();
        let store = || app.store.as_ref().unwrap();
        assert_eq!(store().get(sw).unwrap().user, "");

        // Réglages de « Client » : utilisateur, clé et rebond pour tous ses hôtes.
        let mut form = HostForm::folder(
            &Folder {
                path: "Client".into(),
                ..Folder::default()
            },
            "/home/u".into(),
            known_hosts(),
        );
        form.user = "netops".into();
        form.auth = AuthChoice::Agent;
        form.jump = Some(bastion);
        app.form = Some(form);
        let _ = app.update(Message::Form(FormMessage::Save));
        assert!(app.form.is_none(), "{:?}", app.notice);
        let store = app.store.as_ref().unwrap();
        for id in [sw, web] {
            let h = store.get(id).unwrap();
            assert_eq!((h.user.as_str(), &h.auth), ("netops", &HostAuth::Agent));
            assert_eq!(h.jump, Some(bastion));
        }
        // Écrit sur disque et relu : mêmes valeurs.
        let reloaded = HostStore::load(store.path()).unwrap();
        assert_eq!(reloaded.get(sw), store.get(sw));

        // Modifier l'hôte (formulaire sur l'hôte ENREGISTRÉ) ne fige pas l'héritage.
        let raw = store.raw(sw).unwrap().clone();
        let mut form = HostForm::edit(&raw, "/home/u".into(), known_hosts());
        assert_eq!((form.user.as_str(), form.auth), ("", AuthChoice::Inherit));
        form.inherited = store.inherited(Some("Client/Site"));
        assert!(form.errors().is_empty(), "utilisateur vide mais hérité");
        form.name = "sw-01".into();
        app.form = Some(form);
        let _ = app.update(Message::Form(FormMessage::Save));
        let store = app.store.as_ref().unwrap();
        assert_eq!(store.raw(sw).unwrap().user, "");
        assert_eq!(store.get(sw).unwrap().name, "sw-01");
        assert_eq!(store.get(sw).unwrap().user, "netops");
    }

    #[test]
    fn a_folder_jump_that_makes_a_loop_is_refused() {
        let (mut app, [_, _, _, bastion]) = app();
        // « bastion » passe déjà par « web », rangé dans Client.
        let web = app.store.as_ref().unwrap().hosts()[1].id;
        app.store
            .as_mut()
            .unwrap()
            .update(bastion, |h| h.jump = Some(web));
        let mut form = HostForm::folder(
            &Folder {
                path: "Client".into(),
                ..Folder::default()
            },
            "/home/u".into(),
            known_hosts(),
        );
        form.jump = Some(bastion);
        app.form = Some(form);
        let _ = app.update(Message::Form(FormMessage::Save));
        let form = app.form.as_ref().expect("refusé : la modale reste ouverte");
        assert!(form.save_error.is_some());
        let store = app.store.as_ref().unwrap();
        assert!(store.folder("Client").is_none(), "réglage annulé");
        assert_eq!(store.get(web).unwrap().jump, None);
    }
}
