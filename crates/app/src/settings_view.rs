//! Écran Réglages (écran 5 de `docs/ecrans.md`) : sections à gauche, contenu à droite.

use iced::widget::{Space, button, column, container, pick_list, row, scrollable, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Task};
use sshrust_core::Zeroizing;
use sshrust_terminal::CellMetrics;
use sshrust_vault::check_master;
use sshrust_vault::secrecy::SecretString;

use crate::app::{App, Message, Page};
use crate::locking::VaultState;
use crate::settings::{AUTO_LOCK_CHOICES, CursorChoice, DEFAULT_FONT, FONT_SIZES, ThemeChoice};
use crate::theme::Theme;
use crate::{fonts, ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Appearance,
    Terminal,
    Security,
    Updates,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    Section(Section),
    Theme(ThemeChoice),
    Cursor(CursorChoice),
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

/// Raccourcis affichés dans les réglages (ceux que l'application gère vraiment).
const SHORTCUTS: &[(&str, &str)] = &[
    ("Nouvel onglet", "Ctrl Maj T"),
    ("Fermer l'onglet", "Ctrl Maj W"),
    ("Onglet suivant", "Ctrl Tab"),
    ("Copier la sélection", "Ctrl Maj C"),
    ("Coller", "Ctrl Maj V"),
    ("Verrouiller le trousseau", "Ctrl Maj L"),
];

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
            SettingsMsg::Cursor(choice) => self.set_cursor(choice),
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
                    "Mot de passe maître changé (trousseau rechiffré).".into(),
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
        let item = |label: &'static str, section: Section| {
            ui::nav_item(
                t,
                label,
                None,
                page.section == section,
                Message::Settings(SettingsMsg::Section(section)),
            )
        };
        let sections = column![
            item("Apparence", Section::Appearance),
            item("Terminal", Section::Terminal),
            item("Sécurité", Section::Security),
            item("Mises à jour", Section::Updates),
        ]
        .spacing(t.spacing.x(0.5))
        .width(216);

        let content: Element<'_, Message> = match page.section {
            Section::Appearance => self.appearance_section(),
            Section::Terminal => self.terminal_section(page),
            Section::Security => self.security_section(page),
            Section::Updates => self.updates_section(),
        };
        let header = column![
            text("Réglages").size(t.text.h1).color(c.text),
            text("Les changements s'appliquent immédiatement et sont enregistrés.")
                .size(t.text.md)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));
        let body = row![
            sections,
            scrollable(container(content).padding(iced::Padding {
                right: t.spacing.x(2.0),
                ..iced::Padding::ZERO
            }))
            .width(Length::Fill)
            .height(Length::Fill),
            scrollable(
                column![self.preview_card(), self.shortcuts_card()].spacing(t.spacing.x(2.5))
            )
            .width(324)
            .height(Length::Fill),
        ]
        .spacing(t.spacing.x(3.5));
        container(column![header, body].spacing(t.spacing.x(3.0)))
            .padding([t.spacing.x(3.5), t.spacing.x(4.0)])
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn heading<'a>(&'a self, title: &'a str, hint: &'a str) -> Element<'a, Message> {
        let t = &self.theme;
        column![
            text(title).size(t.text.xl).color(t.colors.text),
            ui::caption(t, hint),
        ]
        .spacing(t.spacing.x(0.5))
        .into()
    }

    fn label<'a>(&self, label: &'a str) -> Element<'a, Message> {
        text(label)
            .size(self.theme.text.md)
            .color(self.theme.colors.text_muted)
            .into()
    }

    fn appearance_section(&self) -> Element<'_, Message> {
        let t = &self.theme;
        column![
            self.heading(
                "Thème",
                "S'applique immédiatement, terminaux ouverts compris."
            ),
            row![
                self.theme_card("Sombre", ThemeChoice::Dark, Theme::dark()),
                self.theme_card("Clair", ThemeChoice::Light, Theme::light()),
            ]
            .spacing(t.spacing.x(2.0)),
        ]
        .spacing(t.spacing.x(2.0))
        .into()
    }

    /// Carte de thème : aperçu miniature dans les couleurs du thème, nom, coche si choisi.
    fn theme_card<'a>(
        &'a self,
        label: &'a str,
        value: ThemeChoice,
        preview: Theme,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let p = preview.colors;
        let selected = self.settings.theme == value;
        let bar = |width: f32, height: f32, color: Color| {
            container(Space::new())
                .width(width)
                .height(height)
                .style(move |_| container::Style {
                    background: Some(Background::Color(color)),
                    border: Border {
                        radius: (height / 2.0).into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                })
        };
        let mini = container(
            column![bar(60.0, 6.0, p.primary), bar(100.0, 4.0, p.border_strong)]
                .spacing(t.spacing.x(1.25)),
        )
        .padding([t.spacing.x(1.5), t.spacing.x(1.25)])
        .width(Length::Fill)
        .height(52)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.surface)),
            border: Border {
                color: p.border,
                width: 1.0,
                radius: t.radius.sm.into(),
            },
            ..container::Style::default()
        });
        let name = if selected {
            format!("{label}  ✓")
        } else {
            label.to_owned()
        };
        let radius = t.radius.md;
        button(
            column![
                mini,
                text(name)
                    .size(t.text.md)
                    .color(if selected { c.text } else { c.text_muted })
            ]
            .spacing(t.spacing.x(1.25)),
        )
        .width(168)
        .padding(t.spacing.x(1.25))
        .on_press(Message::Settings(SettingsMsg::Theme(value)))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(c.surface)),
            text_color: c.text,
            border: Border {
                color: match (selected, status) {
                    (true, _) => c.primary,
                    (false, button::Status::Hovered | button::Status::Pressed) => c.border_strong,
                    _ => c.border,
                },
                width: 1.0,
                radius: radius.into(),
            },
            ..button::Style::default()
        })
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
        .text_size(t.text.base)
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
        .width(Length::Fill)
        .style(move |_, status| pick_list::Style {
            text_color: c.text,
            placeholder_color: c.text_subtle,
            handle_color: c.text_muted,
            background: Background::Color(c.background),
            border: Border {
                color: match status {
                    pick_list::Status::Opened { .. } => c.primary,
                    pick_list::Status::Hovered => c.border_strong,
                    pick_list::Status::Active => c.border,
                },
                width: 1.0,
                radius: t.radius.md.into(),
            },
        });
        let size = self.settings.terminal_font_size;
        let radius = t.radius.md;
        let size_box = container(
            row![
                ui::ghost_button(t, "−", Some(Message::Settings(SettingsMsg::FontSize(-1)))),
                text(format!("{size} pt"))
                    .size(t.text.base)
                    .color(c.text)
                    .width(Length::Fill)
                    .align_x(Alignment::Center),
                ui::ghost_button(t, "+", Some(Message::Settings(SettingsMsg::FontSize(1)))),
            ]
            .align_y(Alignment::Center),
        )
        .width(144)
        .padding(2)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.background)),
            border: Border {
                color: c.border,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        let mut font = column![
            self.label("Police et taille"),
            row![picker, size_box]
                .spacing(t.spacing.x(2.0))
                .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(1.0));
        font = font.push(ui::caption(
            t,
            match &page.system_fonts {
                None => "Recherche des polices installées…".to_owned(),
                Some(_) => format!(
                    "Cellule mesurée : {:.1} × {:.0} px. Une police illisible fait revenir à \
                     {DEFAULT_FONT}.",
                    self.metrics.width, self.metrics.height
                ),
            },
        ));
        let cursor = column![
            self.label("Forme du curseur"),
            container(ui::segmented(
                t,
                &[
                    (CursorChoice::Block, "Bloc"),
                    (CursorChoice::Beam, "Barre"),
                    (CursorChoice::Underline, "Souligné"),
                ],
                self.settings.cursor,
                |choice| Message::Settings(SettingsMsg::Cursor(choice)),
            ))
            .width(300),
            ui::caption(
                t,
                "vim ou tmux peuvent la changer le temps de leur exécution."
            ),
        ]
        .spacing(t.spacing.x(1.0));
        column![
            self.heading(
                "Terminal",
                "Police, taille et curseur de tous les terminaux."
            ),
            font,
            cursor,
        ]
        .spacing(t.spacing.x(3.0))
        .into()
    }

    /// Colonne de droite : aperçu du terminal avec la police, la taille, le curseur et la
    /// palette actuels.
    fn preview_card(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let palette = t.ansi;
        let size = f32::from(self.settings.terminal_font_size);
        let font = self.terminal_font;
        let line = |s: &'static str, color: Color| text(s).font(font).size(size).color(color);
        let (cw, ch) = (self.metrics.width, self.metrics.height);
        let (cursor_w, cursor_h) = match self.settings.cursor {
            CursorChoice::Block => (cw, ch),
            CursorChoice::Beam => (2.0, ch),
            CursorChoice::Underline => (cw, 2.0),
        };
        let cursor = container(
            container(Space::new())
                .width(cursor_w)
                .height(cursor_h)
                .style(move |_| ui::surface(c.primary, None)),
        )
        .height(ch)
        .align_y(Alignment::End);
        let terminal = container(
            column![
                line("user@prod:~$ ls", palette.normal[2]),
                line("app  logs  README", palette.foreground),
                line("[WARN] disque à 80 %", palette.normal[3]),
                line("[ERR] délai dépassé", palette.normal[1]),
                Space::new().height(t.spacing.x(1.0)),
                row![line("user@prod:~$ ", palette.normal[2]), cursor],
            ]
            .spacing(2),
        )
        .padding(t.spacing.x(2.0))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(palette.background)),
            border: Border {
                radius: t.radius.md.into(),
                ..Border::default()
            },
            ..container::Style::default()
        });
        let mut swatches = row![].spacing(t.spacing.x(0.75));
        for color in palette.normal.iter().skip(1).chain([&palette.bright[7]]) {
            let color = *color;
            swatches = swatches.push(container(Space::new()).width(26).height(26).style(
                move |_| container::Style {
                    background: Some(Background::Color(color)),
                    border: Border {
                        radius: 6.0.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                },
            ));
        }
        container(
            column![
                text("Aperçu en direct").size(t.text.lg).color(c.text),
                terminal,
                self.label("Palette du terminal"),
                swatches,
            ]
            .spacing(t.spacing.x(2.0)),
        )
        .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
        .width(Length::Fill)
        .style(move |_| ui::card(t))
        .into()
    }

    /// Colonne de droite : raccourcis clavier de l'application.
    fn shortcuts_card(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut list = column![text("Raccourcis clavier").size(t.text.lg).color(c.text)]
            .spacing(t.spacing.x(1.75));
        for (action, keys) in SHORTCUTS {
            list = list.push(
                row![
                    text(*action)
                        .size(t.text.md)
                        .color(c.text)
                        .width(Length::Fill),
                    text(*keys).size(t.text.sm).color(c.text_subtle),
                ]
                .align_y(Alignment::Center),
            );
        }
        container(list)
            .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
            .width(Length::Fill)
            .style(move |_| ui::card(t))
            .into()
    }

    fn security_section<'a>(&'a self, page: &'a SettingsPage) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let options: Vec<(u32, String)> = AUTO_LOCK_CHOICES
            .iter()
            .map(|&m| (m, lock_label(m)))
            .collect();
        let locks = container(ui::segmented(
            t,
            &options,
            self.settings.auto_lock_minutes,
            |m| Message::Settings(SettingsMsg::AutoLock(m)),
        ))
        .width(460);
        let master: Element<'a, Message> = match &self.vault {
            VaultState::Absent => ui::caption(
                t,
                "Aucun trousseau : créez-en un depuis la barre latérale (Trousseau).",
            ),
            VaultState::Locked => ui::caption(
                t,
                "Déverrouillez le trousseau pour changer son mot de passe maître.",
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
                "Après cette durée sans clavier, clic ni molette, le trousseau se verrouille."
            ),
            locks,
            Space::new().height(t.spacing.x(2.0)),
            self.heading(
                "Mot de passe maître",
                "Le trousseau est rechiffré avec le nouveau mot de passe."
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
