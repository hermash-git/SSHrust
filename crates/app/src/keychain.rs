//! Page Trousseau (partie v1 de la maquette) : état, verrouillage, secrets enregistrés.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Length};
use sshrust_core::HostAuth;

use crate::app::{App, Message};
use crate::locking::{VaultMessage, VaultState};
use crate::settings_view::Section;
use crate::ui::{self, Status};

impl App {
    pub(crate) fn keychain_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let header = column![
            text("Trousseau").size(t.text.h1).color(c.text),
            text(
                "Mots de passe et passphrases chiffrés localement (age, scrypt), protégés par \
                 votre mot de passe maître."
            )
            .size(t.text.md)
            .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));
        let action = Message::Vault(VaultMessage::StatusClicked);
        let enabled = self.paths.is_some();
        let body: Element<'_, Message> = match &self.vault {
            VaultState::Absent => self.keychain_card(
                Status::Idle,
                "Aucun trousseau",
                "Créez un trousseau pour ne plus retaper vos mots de passe et passphrases. \
                 Sans lui, ils sont demandés à chaque connexion.",
                ui::primary_button(t, "Créer le trousseau", enabled.then_some(action)),
            ),
            VaultState::Locked => self.keychain_card(
                Status::Pending,
                "Trousseau verrouillé",
                "Les secrets enregistrés restent chiffrés tant que le trousseau est verrouillé.",
                ui::primary_button(t, "Déverrouiller", enabled.then_some(action)),
            ),
            VaultState::Unlocked(vault) => {
                let delay = match self.settings.auto_lock_minutes {
                    0 => "Verrouillage automatique désactivé".to_owned(),
                    60 => "Verrouillage automatique après 1 h d'inactivité".to_owned(),
                    m => format!("Verrouillage automatique après {m} min d'inactivité"),
                };
                let state = self.keychain_card(
                    Status::Ok,
                    "Trousseau déverrouillé",
                    &delay,
                    ui::link_button(t, "Verrouiller maintenant (Ctrl+Maj+L)", Some(action)),
                );
                let count = match vault.len() {
                    0 => "Aucun secret".to_owned(),
                    1 => "1 secret".to_owned(),
                    n => format!("{n} secrets"),
                };
                let summary = container(
                    column![
                        text(count).size(t.text.h2).color(c.text),
                        ui::link_button(
                            t,
                            "Changer le mot de passe maître",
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
        title: &'a str,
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
        let mut list = column![text("Secrets enregistrés").size(t.text.lg).color(c.text)]
            .spacing(t.spacing.x(1.75));
        let hosts = self.store.as_ref().map(|s| s.hosts()).unwrap_or_default();
        let mut any = false;
        for host in hosts.iter().filter(|h| self.vault_contains(h.id)) {
            any = true;
            let kind = match host.auth {
                HostAuth::Key { .. } => "passphrase de la clé",
                _ => "mot de passe",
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
                        "Oublier",
                        Some(Message::Vault(VaultMessage::Forget(host.id)))
                    ),
                ]
                .spacing(t.spacing.x(2.0))
                .align_y(Alignment::Center),
            );
        }
        if !any {
            list = list.push(ui::caption(
                t,
                "Aucun secret enregistré : cochez « Enregistrer dans le trousseau » quand un mot \
                 de passe ou une passphrase est demandé à la connexion.",
            ));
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
