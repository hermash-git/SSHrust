//! Barre latérale permanente (design FigCraft) : logo, pages, trousseau, réglages.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::app::{App, Message, Page};
use crate::locking::{VaultMessage, VaultState};
use crate::ui::{self, Status};

impl App {
    pub(crate) fn sidebar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let page = self.current_page();
        let count = |n: usize| (n > 0).then(|| n.to_string());
        let hosts = self.store.as_ref().map(|s| s.hosts().len()).unwrap_or(0);

        let workspace = column![
            ui::section_label(t, "Espace"),
            ui::nav_item(
                t,
                ">_",
                "Terminal",
                count(self.tabs.len()),
                page == Page::Terminal,
                Message::ShowPage(Page::Terminal),
            ),
            ui::nav_item(
                t,
                "☰",
                "Hôtes",
                count(hosts),
                page == Page::Hosts,
                Message::ShowPage(Page::Hosts),
            ),
            ui::nav_item(
                t,
                "⇅",
                "Fichiers SFTP",
                count(self.sftp_tabs.len()),
                page == Page::Sftp,
                Message::ShowPage(Page::Sftp),
            ),
        ]
        .spacing(t.spacing.x(0.5));

        // Trousseau : l'entrée déclenche l'action utile (créer, déverrouiller, verrouiller).
        let action = match &self.vault {
            VaultState::Absent => "créer",
            VaultState::Locked => "ouvrir",
            VaultState::Unlocked(_) => "verrouiller",
        };
        let mut security = column![ui::section_label(t, "Sécurité")].spacing(t.spacing.x(0.5));
        if self.paths.is_some() {
            security = security.push(ui::nav_item(
                t,
                "⚿",
                "Trousseau",
                Some(action.to_owned()),
                false,
                Message::Vault(VaultMessage::StatusClicked),
            ));
        }

        let content = column![
            container(ui::logo(t, 30.0, true)).padding([t.spacing.x(0.5), t.spacing.x(0.75)]),
            workspace,
            security,
            Space::new().height(Length::Fill),
            ui::nav_item(
                t,
                "⚙",
                "Réglages",
                None,
                page == Page::Settings,
                Message::ShowPage(Page::Settings),
            ),
            self.vault_card(),
        ]
        .spacing(t.spacing.x(3.0));

        container(content)
            .width(t.layout.sidebar_width)
            .height(Length::Fill)
            .padding([t.spacing.x(2.5), t.spacing.x(2.0)])
            .style(move |_| ui::surface(c.sidebar, None))
            .into()
    }

    /// Carte d'état du trousseau, en bas de la barre latérale.
    fn vault_card(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let (status, title, detail) = match &self.vault {
            VaultState::Absent => (
                Status::Idle,
                "Pas de trousseau".to_owned(),
                "Secrets non enregistrés".to_owned(),
            ),
            VaultState::Locked => (
                Status::Pending,
                "Trousseau verrouillé".to_owned(),
                "Mot de passe maître requis".to_owned(),
            ),
            VaultState::Unlocked(vault) => (
                Status::Ok,
                "Trousseau déverrouillé".to_owned(),
                match vault.len() {
                    0 => "Aucun secret · Ctrl+Maj+L".to_owned(),
                    1 => "1 secret · Ctrl+Maj+L".to_owned(),
                    n => format!("{n} secrets · Ctrl+Maj+L"),
                },
            ),
        };
        let radius = t.radius.md;
        container(
            row![
                ui::status_dot(t, status),
                column![
                    text(title).size(t.text.md).font(ui::SEMIBOLD).color(c.text),
                    text(detail).size(t.text.xs).color(c.text_subtle),
                ]
                .spacing(2),
            ]
            .spacing(t.spacing.x(1.25))
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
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
}
