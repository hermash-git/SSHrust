//! Barre latérale permanente (design FigCraft) : logo, pages, trousseau, réglages.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length};

use crate::app::{App, Message, Page};
use crate::locking::VaultState;
use crate::t;
use crate::ui::{self, Status};

impl App {
    pub(crate) fn sidebar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let page = self.current_page();
        let count = |n: usize| (n > 0).then(|| n.to_string());
        let hosts = self.store.as_ref().map(|s| s.hosts().len()).unwrap_or(0);

        let workspace = column![
            ui::section_label(t, &t!("nav-workspace")),
            ui::nav_item(
                t,
                t!("page-terminal"),
                count(self.tabs.len()),
                page == Page::Terminal,
                Message::ShowPage(Page::Terminal),
            ),
            ui::nav_item(
                t,
                t!("page-hosts"),
                count(hosts),
                page == Page::Hosts,
                Message::ShowPage(Page::Hosts),
            ),
            ui::nav_item(
                t,
                t!("page-sftp"),
                count(self.sftp_tabs.len()),
                page == Page::Sftp,
                Message::ShowPage(Page::Sftp),
            ),
            ui::nav_item(
                t,
                t!("page-tunnels"),
                count(
                    self.tunnels
                        .runs
                        .keys()
                        .filter(|key| self.tunnels.is_on(**key))
                        .count()
                ),
                page == Page::Tunnels,
                Message::ShowPage(Page::Tunnels),
            ),
        ]
        .spacing(t.spacing.x(0.5));

        // Trousseau : une PAGE (état, secrets, verrouillage), jamais une action directe —
        // sinon un clic verrouille le trousseau qu'on voulait consulter.
        let snippets = self.store.as_ref().map(|s| s.snippets().len()).unwrap_or(0);
        let tools = column![
            ui::section_label(t, &t!("nav-tools")),
            ui::nav_item(
                t,
                t!("page-snippets"),
                count(snippets),
                page == Page::Snippets,
                Message::ShowPage(Page::Snippets),
            ),
        ]
        .spacing(t.spacing.x(0.5));

        let secrets = self.vault.vault().map(|v| v.len()).and_then(count);
        let security = column![
            ui::section_label(t, &t!("nav-security")),
            ui::nav_item(
                t,
                t!("page-keychain"),
                secrets,
                page == Page::Keychain,
                Message::ShowPage(Page::Keychain),
            ),
        ]
        .spacing(t.spacing.x(0.5));

        // Groupe « Plugins » toujours visible : la page de gestion d'abord, puis les sections
        // des plugins, sous leur propre séparateur, jamais mêlées aux pages de SSHRUST (un
        // plugin ne doit pas pouvoir passer pour l'une d'elles).
        let mut plugins = column![
            ui::section_label(t, &t!("nav-plugins")),
            ui::nav_item(
                t,
                t!("page-plugins"),
                // Mises à jour disponibles, sinon le nombre de plugins.
                match self.plugins.update_count() {
                    0 => count(self.plugins.entries.len()),
                    updates => Some(t!("nav-plugin-updates", count = updates)),
                },
                page == Page::Plugins,
                Message::ShowPage(Page::Plugins),
            ),
        ]
        .spacing(t.spacing.x(0.5));
        for (section, title) in self.plugins.sections() {
            let open = page == Page::Plugin(section) || self.plugin_popup == Some(section);
            // Pastille donnée par le plugin (API 0.4), couleur choisie dans le thème.
            let badge = self
                .plugins
                .entries
                .get(usize::from(section.entry))
                .and_then(|e| e.run.as_ref()?.badge.as_ref())
                .map(|badge| {
                    let color = match badge.tone {
                        sshrust_plugin::api::Tone::Neutral => c.text_subtle,
                        sshrust_plugin::api::Tone::Success => c.success,
                        sshrust_plugin::api::Tone::Warning => c.warning,
                        sshrust_plugin::api::Tone::Error => c.error,
                        sshrust_plugin::api::Tone::Info => c.accent,
                        sshrust_plugin::api::Tone::Accent => c.violet,
                    };
                    (badge.text.clone(), color)
                });
            plugins = plugins.push(ui::nav_item_with(
                t,
                title,
                badge,
                open,
                Message::ShowPage(Page::Plugin(section)),
            ));
        }

        let content = column![
            container(ui::logo(t, 30.0, true)).padding([t.spacing.x(0.5), t.spacing.x(0.75)]),
            workspace,
            tools,
            security,
            plugins,
            Space::new().height(Length::Fill),
            // Carte « mise à jour disponible » (rien quand il n'y en a pas).
            self.update_card(),
            ui::nav_item(
                t,
                t!("page-settings"),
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
                t!("vault-card-absent"),
                t!("vault-card-absent-detail"),
            ),
            VaultState::Locked => (
                Status::Pending,
                t!("vault-card-locked"),
                t!("vault-card-locked-detail"),
            ),
            VaultState::Unlocked(vault) => (
                Status::Ok,
                t!("vault-card-unlocked"),
                t!("vault-card-secrets", count = vault.len()),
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
