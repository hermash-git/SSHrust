//! Écran Réglages (écran 5 de `docs/ecrans.md`) : sections à gauche, contenu à droite.

use iced::widget::{Space, column, container, pick_list, row, scrollable, text};
use iced::{Alignment, Element, Length, Task};
use sshrust_core::Zeroizing;
use sshrust_terminal::CellMetrics;
use sshrust_vault::check_master;
use sshrust_vault::secrecy::SecretString;

use crate::app::{App, Message, Page};
use crate::locking::VaultState;
use crate::settings::{AUTO_LOCK_CHOICES, DEFAULT_FONT, FONT_SIZES, ThemeChoice};
use crate::{fonts, ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Appearance,
    Terminal,
    Security,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    Section(Section),
    Theme(ThemeChoice),
    Font(String),
    FontSize(i32),
    AutoLock(u32),
    SystemFonts(Vec<String>),
    FontMeasured {
        family: String,
        size: u16,
        metrics: Option<CellMetrics>,
    },
    MasterCurrent(String),
    MasterNew(String),
    MasterConfirm(String),
    ChangeMaster,
}

/// État de l'écran (champs du changement de mot de passe maître effacés à la fermeture).
#[derive(Default)]
pub struct SettingsPage {
    pub section: Section,
    /// Polices système (chargées en arrière-plan à la première ouverture).
    pub system_fonts: Option<Vec<String>>,
    pub master_current: Zeroizing<String>,
    pub master_new: Zeroizing<String>,
    pub master_confirm: Zeroizing<String>,
    pub master_message: Option<(String, bool)>,
}

fn lock_label(minutes: u32) -> String {
    match minutes {
        0 => "Jamais".into(),
        60 => "1 h".into(),
        m => format!("{m} min"),
    }
}

impl App {
    /// Ouvre la page Réglages (et lance le chargement des polices système une fois).
    pub(crate) fn open_settings(&mut self) -> Task<Message> {
        self.active = None;
        self.page = Page::Settings;
        let first = self.settings_page.is_none();
        let page = self.settings_page.get_or_insert_with(SettingsPage::default);
        if first || page.system_fonts.is_none() {
            return Task::perform(
                async {
                    tokio::task::spawn_blocking(fonts::system_monospace_families)
                        .await
                        .unwrap_or_default()
                },
                |list| Message::Settings(SettingsMsg::SystemFonts(list)),
            );
        }
        Task::none()
    }

    /// Mesure une police en arrière-plan (lecture des polices système).
    pub(crate) fn measure_font(&self, family: String, size: u16) -> Task<Message> {
        Task::perform(
            async move {
                let name = family.clone();
                let metrics = tokio::task::spawn_blocking(move || {
                    fonts::measure_family(&name, f32::from(size))
                })
                .await
                .ok()
                .flatten();
                (family, size, metrics)
            },
            |(family, size, metrics)| {
                Message::Settings(SettingsMsg::FontMeasured {
                    family,
                    size,
                    metrics,
                })
            },
        )
    }

    pub(crate) fn settings_update(&mut self, message: SettingsMsg) -> Task<Message> {
        match message {
            SettingsMsg::Section(section) => {
                if let Some(page) = &mut self.settings_page {
                    page.section = section;
                }
            }
            SettingsMsg::Theme(choice) => self.set_theme(choice),
            SettingsMsg::Font(family) => {
                let size = self.settings.terminal_font_size;
                return self.measure_font(family, size);
            }
            SettingsMsg::FontSize(delta) => {
                let size = (i32::from(self.settings.terminal_font_size) + delta)
                    .clamp(i32::from(*FONT_SIZES.start()), i32::from(*FONT_SIZES.end()))
                    as u16;
                return self.measure_font(self.settings.terminal_font.clone(), size);
            }
            SettingsMsg::FontMeasured {
                family,
                size,
                metrics,
            } => match metrics {
                Some(metrics) => self.apply_terminal_font(&family, size, metrics),
                None => {
                    self.error(format!(
                        "Police « {family} » illisible : retour à {DEFAULT_FONT}."
                    ));
                    let metrics = fonts::terminal_metrics(f32::from(size));
                    self.apply_terminal_font(DEFAULT_FONT, size, metrics);
                }
            },
            SettingsMsg::AutoLock(minutes) => {
                self.settings.auto_lock_minutes = minutes;
                self.auto_lock_after = crate::locking::auto_lock_after(self.settings.auto_lock());
                self.save_settings();
            }
            SettingsMsg::SystemFonts(list) => {
                if let Some(page) = &mut self.settings_page {
                    page.system_fonts = Some(list);
                }
            }
            SettingsMsg::MasterCurrent(v) => {
                if let Some(page) = &mut self.settings_page {
                    page.master_current = Zeroizing::new(v);
                }
            }
            SettingsMsg::MasterNew(v) => {
                if let Some(page) = &mut self.settings_page {
                    page.master_new = Zeroizing::new(v);
                }
            }
            SettingsMsg::MasterConfirm(v) => {
                if let Some(page) = &mut self.settings_page {
                    page.master_confirm = Zeroizing::new(v);
                }
            }
            SettingsMsg::ChangeMaster => return self.change_master(),
        }
        Task::none()
    }

    fn change_master(&mut self) -> Task<Message> {
        let Some(page) = &mut self.settings_page else {
            return Task::none();
        };
        let VaultState::Unlocked(vault) = &mut self.vault else {
            return Task::none();
        };
        let result = if !vault.verify_master(&page.master_current) {
            Err("Mot de passe maître actuel incorrect.".to_owned())
        } else {
            check_master(&page.master_new, &page.master_confirm).map_err(str::to_owned)
        };
        if let Err(error) = result {
            page.master_message = Some((error, true));
            return Task::none();
        }
        let master = SecretString::from(page.master_new.as_str().to_owned());
        match vault.change_master(master) {
            Ok(_) => {
                page.master_current = Zeroizing::new(String::new());
                page.master_new = Zeroizing::new(String::new());
                page.master_confirm = Zeroizing::new(String::new());
                page.master_message = Some((
                    "Mot de passe maître changé (coffre rechiffré).".into(),
                    false,
                ));
                self.request_vault_save()
            }
            Err(e) => {
                page.master_message = Some((e.to_string(), true));
                Task::none()
            }
        }
    }

    pub(crate) fn settings_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let Some(page) = &self.settings_page else {
            return Space::new().into();
        };
        let section_button = |label: &'static str, section: Section| {
            let msg = Some(Message::Settings(SettingsMsg::Section(section)));
            if page.section == section {
                ui::primary_button(t, label, msg)
            } else {
                ui::ghost_button(t, label, msg)
            }
        };
        let sections = container(
            column![
                text("Réglages").size(t.text.h3).color(c.text),
                section_button("Apparence", Section::Appearance),
                section_button("Terminal", Section::Terminal),
                section_button("Sécurité", Section::Security),
            ]
            .spacing(t.spacing.x(1.0)),
        )
        .width(t.layout.sidebar_width)
        .height(Length::Fill)
        .padding(t.spacing.x(2.0))
        .style(move |_| ui::surface(c.sidebar, Some(c.border)));

        let content: Element<'_, Message> = match page.section {
            Section::Appearance => self.appearance_section(),
            Section::Terminal => self.terminal_section(page),
            Section::Security => self.security_section(page),
        };
        row![
            sections,
            container(scrollable(
                container(content).padding(t.spacing.x(4.0)).max_width(720)
            ))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| ui::surface(c.background, None)),
        ]
        .height(Length::Fill)
        .into()
    }

    fn heading<'a>(&'a self, title: &'a str, hint: &'a str) -> Element<'a, Message> {
        let t = &self.theme;
        column![
            text(title).size(t.text.h4).color(t.colors.text),
            ui::caption(t, hint),
        ]
        .spacing(t.spacing.x(0.5))
        .into()
    }

    fn appearance_section(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let choice = |label: &'static str, value: ThemeChoice| {
            let msg = Some(Message::Settings(SettingsMsg::Theme(value)));
            if self.settings.theme == value {
                ui::primary_button(t, label, msg)
            } else {
                ui::ghost_button(t, label, msg)
            }
        };
        column![
            self.heading(
                "Thème",
                "S'applique immédiatement, terminaux ouverts compris."
            ),
            row![
                choice("Sombre", ThemeChoice::Dark),
                choice("Clair", ThemeChoice::Light)
            ]
            .spacing(t.spacing.x(1.0)),
        ]
        .spacing(t.spacing.x(2.0))
        .into()
    }

    fn terminal_section<'a>(&'a self, page: &'a SettingsPage) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut options = vec![DEFAULT_FONT.to_owned()];
        if let Some(list) = &page.system_fonts {
            options.extend(list.iter().cloned());
        }
        let picker = pick_list(options, Some(self.settings.terminal_font.clone()), |f| {
            Message::Settings(SettingsMsg::Font(f))
        })
        .text_size(t.text.md);
        let loading = page
            .system_fonts
            .is_none()
            .then(|| ui::caption(t, "Recherche des polices installées…"));
        let size = self.settings.terminal_font_size;
        let palette = self.theme.ansi;
        let preview = container(
            column![
                text("test@docker:~$ ls --color")
                    .font(self.terminal_font)
                    .size(f32::from(size))
                    .color(palette.foreground),
                row![
                    text("Documents  ")
                        .font(self.terminal_font)
                        .size(f32::from(size))
                        .color(palette.normal[4]),
                    text("script.sh  ")
                        .font(self.terminal_font)
                        .size(f32::from(size))
                        .color(palette.normal[2]),
                    text("erreur.log")
                        .font(self.terminal_font)
                        .size(f32::from(size))
                        .color(palette.normal[1]),
                ],
                text("0O 1lI {}[] => -> ≠ ✓")
                    .font(self.terminal_font)
                    .size(f32::from(size))
                    .color(palette.normal[6]),
            ]
            .spacing(t.spacing.x(0.5)),
        )
        .padding(t.spacing.x(2.0))
        .width(Length::Fill)
        .style(move |_| ui::surface(palette.background, Some(c.border)));
        let mut col = column![
            self.heading(
                "Police du terminal",
                "Chaque police est mesurée pour aligner la grille ; une police illisible fait \
                 revenir à JetBrains Mono."
            ),
            picker,
        ]
        .spacing(t.spacing.x(1.5));
        if let Some(loading) = loading {
            col = col.push(loading);
        }
        col.push(
            row![
                ui::ghost_button(t, "−", Some(Message::Settings(SettingsMsg::FontSize(-1)))),
                text(format!("{size} px")).size(t.text.base).color(c.text),
                ui::ghost_button(t, "+", Some(Message::Settings(SettingsMsg::FontSize(1)))),
                ui::caption(
                    t,
                    format!(
                        "cellule {:.1} × {:.0} px",
                        self.metrics.width, self.metrics.height
                    )
                ),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        )
        .push(preview)
        .into()
    }

    fn security_section<'a>(&'a self, page: &'a SettingsPage) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let lock_choice = |minutes: u32| {
            let msg = Some(Message::Settings(SettingsMsg::AutoLock(minutes)));
            if self.settings.auto_lock_minutes == minutes {
                ui::primary_button(t, lock_label(minutes), msg)
            } else {
                ui::ghost_button(t, lock_label(minutes), msg)
            }
        };
        let mut locks = row![].spacing(t.spacing.x(1.0));
        for minutes in AUTO_LOCK_CHOICES {
            locks = locks.push(lock_choice(minutes));
        }
        let master: Element<'a, Message> = match &self.vault {
            VaultState::Absent => {
                ui::caption(t, "Aucun coffre : créez-en un depuis la barre du bas.")
            }
            VaultState::Locked => ui::caption(
                t,
                "Déverrouillez le coffre pour changer son mot de passe maître.",
            ),
            VaultState::Unlocked(_) => {
                let submit = Message::Settings(SettingsMsg::ChangeMaster);
                let mut col = column![
                    ui::secret_field(
                        t,
                        "Mot de passe maître actuel",
                        &page.master_current,
                        "settings-master-current",
                        |v| Message::Settings(SettingsMsg::MasterCurrent(v)),
                        submit.clone(),
                    ),
                    ui::secret_field(
                        t,
                        "Nouveau mot de passe maître (10 caractères minimum)",
                        &page.master_new,
                        "settings-master-new",
                        |v| Message::Settings(SettingsMsg::MasterNew(v)),
                        submit.clone(),
                    ),
                    ui::secret_field(
                        t,
                        "Confirmation",
                        &page.master_confirm,
                        "settings-master-confirm",
                        |v| Message::Settings(SettingsMsg::MasterConfirm(v)),
                        submit.clone(),
                    ),
                    ui::primary_button(t, "Changer le mot de passe maître", Some(submit)),
                ]
                .spacing(t.spacing.x(1.0))
                .max_width(420);
                if let Some((message, is_error)) = &page.master_message {
                    col = col.push(text(message.as_str()).size(t.text.sm).color(if *is_error {
                        c.error
                    } else {
                        c.success
                    }));
                }
                col.into()
            }
        };
        column![
            self.heading(
                "Verrouillage automatique",
                "Après cette durée sans clavier, clic ni molette, le coffre se verrouille."
            ),
            locks,
            Space::new().height(t.spacing.x(2.0)),
            self.heading(
                "Mot de passe maître",
                "Le coffre est rechiffré avec le nouveau mot de passe."
            ),
            master,
        ]
        .spacing(t.spacing.x(1.5))
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_tab_opens_and_hosts_tab_closes_the_page() {
        let mut app = App::demo().expect("application de démonstration");
        app.active = Some(100);
        let _ = app.update(Message::OpenSettings);
        assert_eq!(
            app.page,
            Page::Settings,
            "le bouton Réglages doit afficher la page"
        );
        assert_eq!(app.active, None);
        assert!(app.settings_page.is_some());
        let _ = app.update(Message::ShowHome);
        assert_eq!(app.page, Page::Hosts);
    }
}
