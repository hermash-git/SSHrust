//! Accueil : liste des hôtes (écran 1 de `docs/ecrans.md`) et modales.

use iced::widget::{
    Space, checkbox, column, container, mouse_area, opaque, row, scrollable, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_core::Host;

use crate::app::{App, Message, Modal, SECRET_INPUT, SecretKind};
use crate::locking::VaultMessage;
use crate::sftp_session::Direction;
use crate::ui::{self, Status};
use crate::{fonts, storage};

/// Nom affiché pour les hôtes sans groupe.
const NO_GROUP: &str = "Sans groupe";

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
        let c = self.theme.colors;
        let main: Element<'_, Message> = match &self.form {
            Some(form) => form.view(&self.theme).map(Message::Form),
            None => self.host_list(),
        };
        row![
            self.host_tree(),
            container(main)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| ui::surface(c.background, None)),
        ]
        .height(Length::Fill)
        .into()
    }

    fn host_tree(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut tree = column![].spacing(t.spacing.x(0.5));
        for (group, hosts) in self.grouped_hosts() {
            let collapsed = self.collapsed.contains(&group);
            let header = format!(
                "{} {}  ({})",
                if collapsed { "▸" } else { "▾" },
                group,
                hosts.len()
            );
            tree = tree.push(
                mouse_area(
                    container(text(header).size(t.text.sm).color(c.text_muted))
                        .padding([t.spacing.x(0.5), 0.0])
                        .width(Length::Fill),
                )
                .on_press(Message::ToggleGroup(group.clone()))
                .interaction(iced::mouse::Interaction::Pointer),
            );
            if collapsed {
                continue;
            }
            for host in hosts {
                let selected = self.selected == Some(host.id);
                let radius = t.radius.sm;
                tree = tree.push(
                    mouse_area(
                        container(
                            row![
                                ui::status_dot(t, self.host_status(host.id)),
                                text(host.name.as_str()).size(t.text.md).color(if selected {
                                    c.text
                                } else {
                                    c.text_muted
                                }),
                            ]
                            .spacing(t.spacing.x(1.0))
                            .align_y(Alignment::Center),
                        )
                        .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: selected.then_some(Background::Color(c.surface_2)),
                            border: Border {
                                radius: radius.into(),
                                ..Border::default()
                            },
                            ..container::Style::default()
                        }),
                    )
                    .on_press(Message::SelectHost(host.id))
                    .on_double_click(Message::OpenHost(host.id))
                    .on_right_press(Message::HostMenu(host.id)),
                );
            }
        }

        let can_edit = self.store.is_ok();
        container(
            column![
                ui::search_input(t, "Rechercher un hôte", &self.search, Message::Search),
                text("GROUPES").size(t.text.xs).color(c.text_subtle),
                scrollable(tree).height(Length::Fill),
                ui::ghost_button(
                    t,
                    "Importer ~/.ssh/config",
                    can_edit.then_some(Message::ImportSshConfig)
                ),
                ui::primary_button(t, "+ Nouvel hôte", can_edit.then_some(Message::NewHost)),
            ]
            .spacing(t.spacing.x(2.0)),
        )
        .width(t.layout.sidebar_width)
        .height(Length::Fill)
        .padding(t.spacing.x(2.0))
        .style(move |_| ui::surface(c.sidebar, Some(c.border)))
        .into()
    }

    fn host_status(&self, id: u64) -> Status {
        if self.host_online(id) {
            Status::Ok
        } else {
            Status::Idle
        }
    }

    fn host_list(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut page = column![].spacing(t.spacing.x(2.0));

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
        let visible = self.visible_hosts();
        let content: Element<'_, Message> = if total == 0 {
            ui::empty_state(
                t,
                "Aucun hôte",
                "Ajoutez un hôte pour retrouver et lancer vos connexions SSH en un clic.",
                row![
                    ui::primary_button(
                        t,
                        "Ajouter votre premier hôte",
                        self.store.is_ok().then_some(Message::NewHost)
                    ),
                    ui::ghost_button(
                        t,
                        "Importer ~/.ssh/config",
                        self.store.is_ok().then_some(Message::ImportSshConfig)
                    ),
                ]
                .spacing(t.spacing.x(1.0))
                .into(),
            )
        } else if visible.is_empty() {
            ui::empty_state(
                t,
                "Aucun résultat",
                "Aucun hôte ne correspond à cette recherche (nom ou adresse).",
                ui::ghost_button(
                    t,
                    "Effacer la recherche",
                    Some(Message::Search(String::new())),
                ),
            )
        } else {
            let mut list = column![].spacing(t.spacing.x(0.5));
            for host in visible {
                list = list.push(self.host_row(host));
                if self.menu == Some(host.id) {
                    list = list.push(self.host_menu(host));
                }
            }
            scrollable(list).height(Length::Fill).into()
        };

        page = page.push(
            row![
                text("Hôtes").size(t.text.h3).color(c.text),
                ui::caption(t, format!("{total}")),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        );
        container(page.push(content))
            .padding(t.spacing.x(3.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn host_row<'a>(&'a self, host: &'a Host) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let selected = self.selected == Some(host.id);
        let last = match host.last_connected {
            Some(then) => storage::relative_time(storage::now_secs(), then),
            None => "jamais connecté".into(),
        };
        let right = row![ui::caption(t, last)]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center);
        let radius = t.radius.md;
        mouse_area(
            container(
                row![
                    ui::status_dot(t, self.host_status(host.id)),
                    column![
                        text(host.name.as_str()).size(t.text.base).color(c.text),
                        ui::caption(t, host.label()),
                    ]
                    .spacing(t.spacing.x(0.25)),
                    Space::new().width(Length::Fill),
                    right,
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            )
            .padding([t.spacing.x(1.25), t.spacing.x(2.0)])
            .width(Length::Fill)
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
                                .label("Enregistrer dans le coffre")
                                .on_toggle(Message::SecretSaveToVault)
                                .size(t.text.base)
                                .text_size(t.text.md),
                        )
                    } else {
                        ui::caption(
                            t,
                            "Créez ou déverrouillez le coffre (barre du bas) pour enregistrer \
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
                column![
                    text(format!("Supprimer « {name} » ?"))
                        .size(t.text.h4)
                        .color(c.text),
                    text("L'hôte sera retiré de la liste. Cette action est définitive.")
                        .size(t.text.md)
                        .color(c.text_muted),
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
                local,
                remote,
                ..
            } => {
                let target = match direction {
                    Direction::Upload => format!("le fichier distant {remote}"),
                    Direction::Download => format!("le fichier local {}", local.display()),
                };
                column![
                    text("Remplacer le fichier ?").size(t.text.h4).color(c.text),
                    text(format!("{target} existe déjà. Il sera remplacé."))
                        .size(t.text.md)
                        .color(c.text_muted),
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
                let mut content = column![
                    text("Clé d'hôte inconnue").size(t.text.h4).color(c.text),
                    text(format!(
                        "Première connexion à {label}. Vérifiez cette empreinte auprès de \
                         l'administrateur du serveur avant de continuer."
                    ))
                    .size(t.text.md)
                    .color(c.text_muted),
                    ui::caption(t, key_type.as_str()),
                    text(fingerprint.as_str())
                        .font(fonts::MONO)
                        .size(t.text.md)
                        .color(c.text),
                ]
                .spacing(t.spacing.x(1.5));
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
                            ui::ghost_button(t, "Annuler", Some(Message::CancelModal)),
                            ui::primary_button(
                                t,
                                "Accepter et continuer",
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
                removal,
                replacement,
                confirm,
            } => {
                let host = self.host(*host_id);
                let label = host.map(Host::label).unwrap_or_default();
                let name = host.map_or("", |h| h.name.trim());
                // Remplacement volontaire : il faut retaper le nom exact de l'hôte.
                let replace: Element<'a, Message> = if replacement.is_some() {
                    let confirmed = crate::app::replace_confirmed(confirm, name);
                    column![
                        text(format!(
                            "Vous avez vérifié la nouvelle clé auprès de l'administrateur ? \
                             Tapez le nom de l'hôte « {name} » pour remplacer l'ancienne clé :"
                        ))
                        .size(t.text.sm)
                        .color(c.text_muted),
                        row![
                            container(ui::text_field(
                                t,
                                name,
                                confirm,
                                false,
                                Message::ReplaceConfirm
                            ))
                            .width(Length::Fill),
                            ui::danger_button(
                                t,
                                "Remplacer l'ancienne clé",
                                confirmed.then_some(Message::ReplaceHostKey)
                            ),
                        ]
                        .spacing(t.spacing.x(1.0))
                        .align_y(Alignment::Center),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .into()
                } else {
                    text(
                        "L'ancienne clé est dans un fichier que SSHRUST ne modifie pas \
                         (OpenSSH) : retirez-la avec la commande ci-dessus si le changement est \
                         légitime.",
                    )
                    .size(t.text.sm)
                    .color(c.text_muted)
                    .into()
                };
                column![
                    text("Connexion bloquée : la clé de l'hôte a changé")
                        .size(t.text.h4)
                        .color(c.error),
                    text(format!(
                        "La clé présentée par {label} ne correspond pas à celle enregistrée. \
                         Quelqu'un intercepte peut-être la connexion (attaque de l'homme du \
                         milieu). Il se peut aussi que le serveur ait été réinstallé : \
                         vérifiez auprès de son administrateur."
                    ))
                    .size(t.text.md)
                    .color(c.text),
                    ui::caption(t, "Clé reçue :"),
                    text(fingerprint.as_str())
                        .font(fonts::MONO)
                        .size(t.text.md)
                        .color(c.text),
                    text(removal.as_str())
                        .font(fonts::MONO)
                        .size(t.text.sm)
                        .color(c.text_muted),
                    replace,
                    row![
                        Space::new().width(Length::Fill),
                        ui::ghost_button(t, "Fermer", Some(Message::CancelModal)),
                    ],
                ]
                .spacing(t.spacing.x(1.5))
                .into()
            }
        };
        let blocking = matches!(modal, Modal::HostKeyChanged { .. });
        // Les modales de clé d'hôte affichent l'empreinte complète sur une seule ligne.
        let (width, border_color) = match modal {
            Modal::HostKeyChanged { .. } => (560, c.error),
            Modal::HostKeyUnknown { .. } => (540, c.border_strong),
            _ => (420, c.border_strong),
        };
        let radius = t.radius.lg;
        let card = container(card)
            .width(width)
            .padding(t.spacing.x(3.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(if blocking {
                    c.error_tint
                } else {
                    c.modal_nav
                })),
                border: Border {
                    color: border_color,
                    width: if blocking { 2.0 } else { 1.0 },
                    radius: radius.into(),
                },
                ..container::Style::default()
            });
        let backdrop = Color {
            a: 0.7,
            ..c.background
        };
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
