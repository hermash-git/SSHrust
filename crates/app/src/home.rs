//! Accueil : liste des hôtes (écran 1 de `docs/ecrans.md`) et modales.

use std::collections::HashSet;

use iced::widget::{
    Space, button, checkbox, column, container, mouse_area, opaque, row, scrollable, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_core::{Host, HostAuth};

use crate::app::{App, Message, Modal, SECRET_INPUT, SecretKind};
use crate::locking::VaultMessage;
use crate::sftp_session::Direction;
use crate::ui::{self, Status};
use crate::{fonts, storage};

/// Nom affiché pour les hôtes sans groupe.
const NO_GROUP: &str = "Sans groupe";
/// Cartes d'hôtes par rangée.
const COLUMNS: usize = 3;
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

    fn grouped_hosts(&self) -> Vec<(String, Vec<&Host>)> {
        let mut groups: Vec<(String, Vec<&Host>)> = Vec::new();
        for host in self.visible_hosts() {
            let name = host.group.clone().unwrap_or_else(|| NO_GROUP.into());
            match groups.last_mut() {
                Some((last, hosts)) if *last == name => hosts.push(host),
                _ => groups.push((name, vec![host])),
            }
        }
        groups
    }

    pub(crate) fn home_view(&self) -> Element<'_, Message> {
        self.host_list()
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

    /// « 6 hôtes · 3 groupes · 2 en ligne maintenant ».
    fn hosts_summary(&self) -> String {
        let Ok(store) = &self.store else {
            return String::new();
        };
        let hosts = store.hosts();
        let groups: HashSet<&str> = hosts.iter().filter_map(|h| h.group.as_deref()).collect();
        let online = hosts.iter().filter(|h| self.host_online(h.id)).count();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n > 1 { many } else { one });
        format!(
            "{} · {} · {} maintenant",
            plural(hosts.len(), "hôte", "hôtes"),
            plural(groups.len(), "groupe", "groupes"),
            plural(online, "en ligne", "en ligne"),
        )
    }

    fn host_list(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let can_edit = self.store.is_ok();
        let header = row![
            column![
                text("Hôtes").size(t.text.h1).color(c.text),
                text(self.hosts_summary())
                    .size(t.text.md)
                    .color(c.text_muted),
            ]
            .spacing(t.spacing.x(0.5)),
            Space::new().width(Length::Fill),
            ui::secondary_button(
                t,
                "Importer ~/.ssh/config",
                can_edit.then_some(Message::ImportSshConfig)
            ),
            ui::primary_button(t, "+ Nouvel hôte", can_edit.then_some(Message::NewHost)),
        ]
        .spacing(t.spacing.x(1.5))
        .align_y(Alignment::Center);

        let filters = row![
            container(ui::search_input(
                t,
                "Rechercher un hôte, un tag, une adresse…",
                &self.search,
                Message::Search
            ))
            .width(360),
            self.filter_chip("Tous", !self.online_only, Message::OnlineOnly(false)),
            self.filter_chip("En ligne", self.online_only, Message::OnlineOnly(true)),
        ]
        .spacing(t.spacing.x(1.5))
        .align_y(Alignment::Center);

        let mut page = column![header, filters].spacing(t.spacing.x(3.0));
        if let Err(error) = &self.store {
            page = page.push(self.banner(
                format!("Liste d'hôtes illisible, rien ne sera écrit : {error}"),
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
                "Aucun hôte",
                "Ajoutez un hôte pour retrouver et lancer vos connexions SSH en un clic.",
                row![
                    ui::primary_button(
                        t,
                        "Ajouter votre premier hôte",
                        can_edit.then_some(Message::NewHost)
                    ),
                    ui::secondary_button(
                        t,
                        "Importer ~/.ssh/config",
                        can_edit.then_some(Message::ImportSshConfig)
                    ),
                ]
                .spacing(t.spacing.x(1.0))
                .into(),
            )
        } else if self.visible_hosts().is_empty() {
            ui::empty_state(
                t,
                "Aucun résultat",
                "Aucun hôte ne correspond à cette recherche ou à ce filtre.",
                ui::secondary_button(t, "Tout afficher", Some(Message::ClearFilters)),
            )
        } else {
            let mut grid = column![].spacing(t.spacing.x(3.0));
            let groups = self.grouped_hosts();
            let count = groups.len();
            for (index, (group, hosts)) in groups.into_iter().enumerate() {
                grid = grid.push(self.group_section(group, hosts, index + 1 == count));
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
        label: &'a str,
        active: bool,
        on_press: Message,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let radius = t.radius.md;
        button(text(label).size(t.text.base))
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
        group: String,
        hosts: Vec<&'a Host>,
        last: bool,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let collapsed = self.collapsed.contains(&group);
        let title = format!(
            "{}  ·  {}{}",
            group.to_uppercase(),
            hosts.len(),
            if collapsed { "  ▸" } else { "" }
        );
        let header = mouse_area(text(title).size(t.text.sm).color(c.text_muted))
            .on_press(Message::ToggleGroup(group))
            .interaction(iced::mouse::Interaction::Pointer);
        let mut section = column![header].spacing(t.spacing.x(1.5));
        if collapsed {
            return section.into();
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
            let line: Vec<Element<'a, Message>> = cards.by_ref().take(COLUMNS).collect();
            if line.is_empty() {
                break;
            }
            let menu = menus.by_ref().take(line.len()).flatten().next();
            let mut grid_row = row![].spacing(t.spacing.x(2.5));
            let filled = line.len();
            for card in line {
                grid_row = grid_row.push(container(card).width(Length::Fill));
            }
            for _ in filled..COLUMNS {
                grid_row = grid_row.push(Space::new().width(Length::Fill));
            }
            section = section.push(grid_row);
            if let Some(host) = menu {
                section = section.push(self.host_menu(host));
            }
        }
        section.into()
    }

    fn host_card<'a>(&'a self, host: &'a Host) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let selected = self.selected == Some(host.id);
        let online = self.host_online(host.id);
        let auth = match host.auth {
            HostAuth::Password => "mot de passe",
            HostAuth::Key { .. } => "clé SSH",
            HostAuth::Agent => "agent SSH",
        };
        let (status, status_color) = match (online, host.last_connected) {
            (true, _) => ("Session ouverte".to_owned(), c.success),
            (false, Some(then)) => (
                format!(
                    "Connecté {}",
                    storage::relative_time(storage::now_secs(), then)
                ),
                c.text_subtle,
            ),
            (false, None) => ("Jamais connecté".to_owned(), c.text_subtle),
        };
        let mut tags = row![].spacing(t.spacing.x(0.75));
        for tag in &host.tags {
            tags = tags.push(ui::tag_chip(t, tag));
        }
        let footer = row![
            text(status).size(t.text.sm).color(status_color),
            Space::new().width(Length::Fill),
            ui::link_button(t, "Terminal", Some(Message::OpenHost(host.id))),
            text("·").size(t.text.sm).color(c.text_subtle),
            ui::link_button(t, "SFTP", Some(Message::OpenSftp(host.id))),
        ]
        .spacing(t.spacing.x(0.75))
        .align_y(Alignment::Center);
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
                    ]
                    .spacing(t.spacing.x(1.25))
                    .align_y(Alignment::Center),
                    text(format!("{} · {auth}", host.label()))
                        .size(t.text.md)
                        .color(c.text_muted),
                    container(tags).height(22),
                    footer,
                ]
                .spacing(t.spacing.x(1.25)),
            )
            .padding([t.spacing.x(2.0), t.spacing.x(2.5)])
            .width(Length::Fill)
            .height(CARD_HEIGHT)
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
                text("+ Ajouter un hôte")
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
        let title = if count > 1 {
            format!("{count} hôtes détectés dans ~/.ssh/config")
        } else {
            "1 hôte détecté dans ~/.ssh/config".to_owned()
        };
        let radius = t.radius.lg;
        container(
            row![
                column![
                    text(title).size(t.text.lg).color(c.text),
                    text(
                        "Importez-les en un clic : adresse, port, utilisateur et clé sont \
                         conservés."
                    )
                    .size(t.text.md)
                    .color(c.text_muted),
                ]
                .spacing(t.spacing.x(0.5))
                .width(Length::Fill),
                ui::secondary_button(t, "Importer", Some(Message::ImportSshConfig)),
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
                ui::ghost_button(t, "Se connecter", Some(Message::OpenHost(host.id))),
                ui::ghost_button(t, "Ouvrir SFTP", Some(Message::OpenSftp(host.id))),
                ui::ghost_button(t, "Modifier", Some(Message::EditHost(host.id))),
                ui::ghost_button(t, "Dupliquer", Some(Message::DuplicateHost(host.id))),
                ui::danger_button(t, "Supprimer", Some(Message::AskDelete(host.id))),
                ui::ghost_button(
                    t,
                    "Oublier le secret enregistré",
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
                    SecretKind::Password => ("Mot de passe", "Mot de passe"),
                    SecretKind::Passphrase => ("Passphrase de la clé", "Passphrase"),
                };
                column![
                    text(title).size(t.text.h4).color(c.text),
                    ui::caption(t, host.map(Host::label).unwrap_or_default()),
                    ui::secret_field(
                        t,
                        placeholder,
                        prompt.value.as_str(),
                        SECRET_INPUT,
                        Message::SecretInput,
                        Message::SecretSubmit,
                    ),
                    checkbox(prompt.remember)
                        .label("Mémoriser pour cette session")
                        .on_toggle(Message::SecretRemember)
                        .size(t.text.base)
                        .text_size(t.text.md),
                    if self.vault.vault().is_some() {
                        Element::from(
                            checkbox(prompt.save_to_vault)
                                .label("Enregistrer dans le trousseau")
                                .on_toggle(Message::SecretSaveToVault)
                                .size(t.text.base)
                                .text_size(t.text.md),
                        )
                    } else {
                        ui::caption(
                            t,
                            "Créez ou déverrouillez le trousseau (barre latérale) pour enregistrer \
                             ce secret.",
                        )
                    },
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, "Annuler", Some(Message::CancelModal)),
                        ui::primary_button(t, "Valider", Some(Message::SecretSubmit)),
                    ]
                    .spacing(t.spacing.x(1.0)),
                ]
                .spacing(t.spacing.x(2.0))
                .into()
            }
            Modal::ConfirmDelete(id) => {
                let name = self.host(*id).map_or("cet hôte", |h| h.name.as_str());
                let users: Vec<String> = self.store.as_ref().map_or(Vec::new(), |s| {
                    s.used_as_jump_by(*id)
                        .iter()
                        .map(|h| format!("« {} »", h.name))
                        .collect()
                });
                let mut warning = column![];
                if !users.is_empty() {
                    warning = warning.push(
                        text(format!(
                            "Cet hôte sert de rebond à {} : ils ne pourront plus se connecter \
                             tant qu'un autre rebond n'est pas choisi.",
                            users.join(", ")
                        ))
                        .size(t.text.md)
                        .color(c.warning),
                    );
                }
                column![
                    text(format!("Supprimer « {name} » ?"))
                        .size(t.text.h4)
                        .color(c.text),
                    text("L'hôte sera retiré de la liste. Cette action est définitive.")
                        .size(t.text.md)
                        .color(c.text_muted),
                    warning,
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, "Annuler", Some(Message::CancelModal)),
                        ui::danger_button(t, "Supprimer", Some(Message::ConfirmDelete)),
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
                    Direction::Upload => format!("sur le serveur ({remote_dir})"),
                    Direction::Download => format!("sur cet ordinateur ({})", local_dir.display()),
                };
                let (title, body) = match conflicts.as_slice() {
                    [one] => (
                        "Remplacer l'élément ?".to_owned(),
                        format!(
                            "« {one} » existe déjà {place}. Un fichier sera remplacé ; \
                             un dossier sera complété (ses fichiers de même nom remplacés)."
                        ),
                    ),
                    many => {
                        let mut list: Vec<String> =
                            many.iter().take(5).map(|n| format!("« {n} »")).collect();
                        if many.len() > 5 {
                            list.push(format!("et {} autres", many.len() - 5));
                        }
                        (
                            format!("Remplacer {} éléments ?", many.len()),
                            format!(
                                "{} existent déjà {place}. Les fichiers seront remplacés ; \
                                 les dossiers complétés.",
                                list.join(", ")
                            ),
                        )
                    }
                };
                column![
                    text(title).size(t.text.h4).color(c.text),
                    text(body).size(t.text.md).color(c.text_muted),
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, "Annuler", Some(Message::CancelModal)),
                        ui::danger_button(t, "Remplacer", Some(Message::ConfirmOverwrite)),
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
                        text(format!("EMPREINTE · {key_type}"))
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
                    text("Première connexion à ce serveur")
                        .size(t.text.h3)
                        .color(c.text),
                    text(format!(
                        "{label} n'a jamais été approuvé. Vérifiez cette empreinte auprès de \
                         l'administrateur du serveur avant de continuer."
                    ))
                    .size(t.text.base)
                    .color(c.text_muted),
                    key_box,
                ]
                .spacing(t.spacing.x(2.0));
                if *other_types {
                    content = content.push(
                        text(
                            "Attention : cet hôte est déjà connu avec un AUTRE type de clé. \
                             Vérifiez d'autant plus l'empreinte.",
                        )
                        .size(t.text.md)
                        .color(c.warning),
                    );
                }
                content
                    .push(
                        row![
                            Space::new().width(Length::Fill),
                            ui::secondary_button(t, "Annuler", Some(Message::CancelModal)),
                            ui::primary_button(
                                t,
                                "Faire confiance et se connecter",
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
                    text("L'empreinte du serveur a changé")
                        .size(t.text.h3)
                        .color(c.text),
                    text(format!(
                        "{name} ({address}) présente une clé différente de celle enregistrée. \
                         Cela arrive après une réinstallation du serveur, mais cela peut aussi \
                         signaler une interception de votre connexion (attaque de l'homme du \
                         milieu)."
                    ))
                    .size(t.text.base)
                    .color(c.text_muted),
                    key_box("ENREGISTRÉE".into(), &recorded.0, &recorded.1, false),
                    key_box("REÇUE MAINTENANT".into(), fingerprint, key_type, true),
                    text(
                        "En cas de doute, vérifiez cette empreinte auprès de l'administrateur \
                         du serveur."
                    )
                    .size(t.text.md)
                    .color(c.warning),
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
                        text(format!(
                            "Pour faire confiance à la nouvelle clé, retapez le nom de \
                             l'hôte « {name} » :"
                        ))
                        .size(t.text.sm)
                        .color(c.text_muted),
                        ui::text_field(t, name, confirm, false, Message::ReplaceConfirm),
                    ]
                    .spacing(t.spacing.x(1.0)),
                );
                let trust: Element<'a, Message> = container(ui::danger_button(
                    t,
                    "Faire confiance à la nouvelle clé",
                    confirmed.then_some(Message::ReplaceHostKey),
                ))
                .width(Length::Fill)
                .into();
                content
                    .push(
                        row![
                            container(ui::primary_button(
                                t,
                                "Annuler la connexion",
                                Some(Message::CancelModal)
                            ))
                            .width(Length::Fill),
                            trust,
                        ]
                        .spacing(t.spacing.x(1.5)),
                    )
                    .push(ui::caption(
                        t,
                        "La connexion est bloquée tant que vous n'avez pas choisi.",
                    ))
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
