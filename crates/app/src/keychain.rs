//! Page Trousseau (partie v1 de la maquette) : état, verrouillage, secrets enregistrés.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Length};
use sshrust_core::HostAuth;

use crate::app::{App, Message};
use crate::locking::{VaultMessage, VaultState};
use crate::settings_view::Section;
use crate::t;
use crate::ui::{self, Status};

impl App {
    pub(crate) fn keychain_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let header = column![
            text(t!("page-keychain")).size(t.text.h1).color(c.text),
            text(t!("keychain-subtitle"))
                .size(t.text.md)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));
        let action = Message::Vault(VaultMessage::StatusClicked);
        let enabled = self.paths.is_some();
        let body: Element<'_, Message> = match &self.vault {
            VaultState::Absent => self.keychain_card(
                Status::Idle,
                t!("keychain-absent"),
                &t!("keychain-absent-detail"),
                ui::primary_button(t, t!("vault-create-title"), enabled.then_some(action)),
            ),
            VaultState::Locked => self.keychain_card(
                Status::Pending,
                t!("vault-card-locked"),
                &t!("keychain-locked-detail"),
                ui::primary_button(t, t!("vault-unlock"), enabled.then_some(action)),
            ),
            VaultState::Unlocked(vault) => {
                let delay = t!(
                    "auto-lock-status",
                    minutes = self.settings.auto_lock_minutes
                );
                let state = self.keychain_card(
                    Status::Ok,
                    t!("vault-card-unlocked"),
                    &delay,
                    ui::link_button(t, t!("keychain-lock-now"), Some(action)),
                );
                let count = t!("keychain-secret-count", count = vault.len());
                let summary = container(
                    column![
                        text(count).size(t.text.h2).color(c.text),
                        ui::link_button(
                            t,
                            t!("settings-master-change"),
                            Some(Message::OpenSettingsAt(Section::Security))
                        ),
                    ]
                    .spacing(t.spacing.x(1.0)),
                )
                .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| ui::card(t));
                column![
                    row![state, summary]
                        .spacing(t.spacing.x(2.5))
                        .height(Length::Shrink),
                    self.secrets_card(),
                ]
                .spacing(t.spacing.x(2.5))
                .into()
            }
        };
        container(column![header, body].spacing(t.spacing.x(3.0)))
            .padding([t.spacing.x(3.5), t.spacing.x(4.0)])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn keychain_card<'a>(
        &'a self,
        status: Status,
        title: String,
        detail: &str,
        action: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        container(
            column![
                row![
                    ui::status_dot(t, status),
                    text(title).size(t.text.lg).color(c.text),
                ]
                .spacing(t.spacing.x(1.25))
                .align_y(Alignment::Center),
                text(detail.to_owned()).size(t.text.md).color(c.text_muted),
                action,
            ]
            .spacing(t.spacing.x(1.25)),
        )
        .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
        .width(Length::Fill)
        .style(move |_| ui::card(t))
        .into()
    }

    /// Secrets enregistrés (jamais affichés) : hôte, type, « Oublier ».
    fn secrets_card(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut list = column![
            text(t!("keychain-saved-secrets"))
                .size(t.text.lg)
                .color(c.text)
        ]
        .spacing(t.spacing.x(1.75));
        let hosts = self.store.as_ref().map(|s| s.hosts()).unwrap_or_default();
        let mut any = false;
        for host in hosts.iter().filter(|h| self.vault_contains(h.id)) {
            any = true;
            let kind = match host.auth {
                HostAuth::Key { .. } => t!("keychain-kind-passphrase"),
                _ => t!("keychain-kind-password"),
            };
            list = list.push(
                row![
                    text(host.name.as_str())
                        .size(t.text.base)
                        .color(c.text)
                        .width(Length::FillPortion(2)),
                    text(kind)
                        .size(t.text.md)
                        .color(c.text_muted)
                        .width(Length::FillPortion(2)),
                    text("••••••••••")
                        .size(t.text.md)
                        .color(c.text_subtle)
                        .width(Length::FillPortion(1)),
                    ui::link_button(
                        t,
                        t!("keychain-forget"),
                        Some(Message::Vault(VaultMessage::Forget(host.id)))
                    ),
                ]
                .spacing(t.spacing.x(2.0))
                .align_y(Alignment::Center),
            );
        }
        // Secrets des actions à la connexion (étape 23).
        let actions = self
            .vault
            .vault()
            .map(|v| v.action_ids())
            .unwrap_or_default();
        for id in actions {
            // Même suite d'identifiants pour les actions et les mots de passe (étape 25).
            let store = self.store.as_ref().ok();
            let found = store.and_then(|s| {
                s.find_action(id)
                    .map(|(o, a)| (o, t!("keychain-kind-action", expect = a.expect.as_str())))
                    .or_else(|| {
                        s.find_password(id).map(|(o, p)| {
                            (
                                o,
                                t!("keychain-kind-session-password", name = p.name.as_str()),
                            )
                        })
                    })
            });
            let Some((owner, kind)) = found else {
                continue;
            };
            any = true;
            let owner = match owner {
                Ok(host) => host.to_owned(),
                Err(folder) => crate::form::folder_label(folder),
            };
            list = list.push(
                row![
                    text(owner)
                        .size(t.text.base)
                        .color(c.text)
                        .width(Length::FillPortion(2)),
                    text(kind)
                        .size(t.text.md)
                        .color(c.text_muted)
                        .width(Length::FillPortion(2)),
                    text("••••••••••")
                        .size(t.text.md)
                        .color(c.text_subtle)
                        .width(Length::FillPortion(1)),
                    ui::link_button(
                        t,
                        t!("keychain-forget"),
                        Some(Message::Vault(VaultMessage::ForgetAction(id)))
                    ),
                ]
                .spacing(t.spacing.x(2.0))
                .align_y(Alignment::Center),
            );
        }
        if !any {
            list = list.push(ui::caption(t, t!("keychain-no-secret")));
        }
        container(column![list, Space::new().height(0)])
            .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
            .width(Length::Fill)
            .style(move |_| ui::card(t))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{App, Message, Page};
    use crate::locking::VaultState;

    #[test]
    fn sidebar_entry_opens_the_page_without_locking_or_prompting() {
        let mut app = App::demo().expect("application de démonstration");
        // Trousseau absent : pas de modale de création ouverte d'office.
        let _ = app.update(Message::ShowPage(Page::Keychain));
        assert_eq!(app.current_page(), Page::Keychain);
        assert!(app.create_vault.is_none());
        // Trousseau verrouillé : la page s'affiche, sans écran de verrouillage imposé.
        app.vault = VaultState::Locked;
        let _ = app.update(Message::ShowPage(Page::Hosts));
        let _ = app.update(Message::ShowPage(Page::Keychain));
        assert_eq!(app.current_page(), Page::Keychain);
        assert!(app.lock_screen.is_none());
        assert!(matches!(app.vault, VaultState::Locked));
    }

    #[test]
    fn master_password_link_opens_security_settings() {
        let mut app = App::demo().expect("application de démonstration");
        let _ = app.update(Message::OpenSettingsAt(
            crate::settings_view::Section::Security,
        ));
        assert_eq!(app.current_page(), Page::Settings);
        assert_eq!(
            app.settings_page.as_ref().map(|p| p.section),
            Some(crate::settings_view::Section::Security)
        );
    }
}
