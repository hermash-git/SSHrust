//! Écran Réglages (écran 5 de `docs/ecrans.md`) : sections à gauche, contenu à droite.

use iced::widget::{Space, button, column, container, pick_list, row, scrollable, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Task};
use sshrust_core::Zeroizing;
use sshrust_terminal::CellMetrics;
use sshrust_vault::check_master;
use sshrust_vault::secrecy::SecretString;

use crate::app::{App, Message, Page};
use crate::highlights::{self, Preset, RuleDraft, RuleEdit};
use crate::i18n::{self, Lang};
use crate::locking::VaultState;
use crate::settings::{
    AUTO_LOCK_CHOICES, CursorChoice, DEFAULT_FONT, FONT_SIZES, LanguageChoice, ThemeChoice,
};
use crate::t;
use crate::theme::Theme;
use crate::{fonts, ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Section {
    #[default]
    Appearance,
    Terminal,
    Highlighting,
    Logging,
    Security,
    Updates,
    Plugins,
}

#[derive(Debug, Clone)]
pub enum SettingsMsg {
    Section(Section),
    LocalShell(String),
    Language(LanguageChoice),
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
    ButtonBar(bool),
    PasswordPrompts(bool),
    LogAll(bool),
    LogTimestamps(bool),
    LogMaxMb(u32),
    LogName(String),
    LogBrowse,
    LogBrowsed(Option<std::path::PathBuf>),
    /// Retour au dossier par défaut.
    LogDefaultDir,
    Preset(Preset, bool),
    Rule(RuleEdit),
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
    /// Règle de surlignage en cours de saisie.
    pub rule_draft: RuleDraft,
}

/// Raccourcis affichés dans les réglages (ceux que l'application gère vraiment).
fn shortcuts() -> [(String, String); 13] {
    let shift = t!("key-shift");
    [
        (t!("shortcut-new-tab"), format!("Ctrl {shift} T")),
        (t!("shortcut-close-tab"), format!("Ctrl {shift} W")),
        (t!("shortcut-next-tab"), "Ctrl Tab".to_owned()),
        (t!("shortcut-copy"), format!("Ctrl {shift} C")),
        (t!("shortcut-paste"), format!("Ctrl {shift} V")),
        (t!("shortcut-lock"), format!("Ctrl {shift} L")),
        (t!("shortcut-button-bar"), format!("Ctrl {shift} B")),
        (t!("shortcut-split-right"), format!("Ctrl {shift} D")),
        (t!("shortcut-split-down"), format!("Ctrl {shift} E")),
        (t!("shortcut-close-pane"), format!("Ctrl {shift} X")),
        (t!("shortcut-broadcast"), format!("Ctrl {shift} I")),
        (t!("shortcut-snippets"), format!("Ctrl {shift} S")),
        (t!("palette-open-local"), format!("Ctrl {shift} N")),
    ]
}

fn lock_label(minutes: u32) -> String {
    match minutes {
        0 => t!("settings-lock-never"),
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
            SettingsMsg::Language(choice) => {
                self.settings.language = choice;
                i18n::set(choice.resolve());
                self.save_settings();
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
                    self.error(t!(
                        "settings-font-unreadable",
                        family = family.as_str(),
                        default = DEFAULT_FONT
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
            SettingsMsg::LogAll(on) => {
                self.settings.log_all = on;
                self.save_settings();
            }
            SettingsMsg::LogTimestamps(on) => {
                self.settings.log_timestamps = on;
                self.save_settings();
            }
            SettingsMsg::LogMaxMb(mb) => {
                self.settings.log_max_mb = mb;
                self.save_settings();
            }
            SettingsMsg::LogName(name) => {
                // Champ vide gardé pendant la saisie ; le modèle par défaut s'applique alors.
                self.settings.log_name = name;
                self.save_settings();
            }
            SettingsMsg::LogBrowse => {
                let start = self.log_dir();
                let title = t!("settings-log-choose");
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title(title)
                            .set_directory(start)
                            .pick_folder()
                            .await
                            .map(|dir| dir.path().to_owned())
                    },
                    |dir| Message::Settings(SettingsMsg::LogBrowsed(dir)),
                );
            }
            SettingsMsg::LogBrowsed(Some(dir)) => {
                self.settings.log_dir = Some(dir);
                self.save_settings();
            }
            SettingsMsg::LogBrowsed(None) => {}
            SettingsMsg::LogDefaultDir => {
                self.settings.log_dir = None;
                self.save_settings();
            }
            SettingsMsg::ButtonBar(on) => {
                if on != self.settings.show_button_bar {
                    self.toggle_button_bar();
                }
            }
            SettingsMsg::LocalShell(line) => {
                // Pris au prochain onglet local ; vide = shell du système.
                self.settings.local_shell = line;
                self.save_settings();
            }
            SettingsMsg::PasswordPrompts(on) => {
                self.settings.password_prompts = on;
                self.save_settings();
            }
            SettingsMsg::Preset(preset, on) => {
                self.settings.highlight_presets.retain(|p| *p != preset);
                if on {
                    self.settings.highlight_presets.push(preset);
                }
                self.refresh_highlights();
                self.save_settings();
            }
            SettingsMsg::Rule(edit) => {
                let Some(page) = &mut self.settings_page else {
                    return Task::none();
                };
                if page.rule_draft.apply(edit, &mut self.settings.highlights) {
                    self.refresh_highlights();
                    self.save_settings();
                }
            }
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
            Err(t!("settings-master-wrong"))
        } else {
            check_master(&page.master_new, &page.master_confirm).map_err(crate::errors::master)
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
                page.master_message = Some((t!("settings-master-changed"), false));
                self.request_vault_save()
            }
            Err(e) => {
                page.master_message = Some((crate::errors::vault(&e), true));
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
        let item = |label: String, section: Section| {
            ui::nav_item(
                t,
                label,
                None,
                page.section == section,
                Message::Settings(SettingsMsg::Section(section)),
            )
        };
        let sections = column![
            item(t!("settings-section-appearance"), Section::Appearance),
            item(t!("settings-section-terminal"), Section::Terminal),
            item(t!("settings-section-highlighting"), Section::Highlighting),
            item(t!("settings-section-logging"), Section::Logging),
            item(t!("settings-section-security"), Section::Security),
            item(t!("settings-section-updates"), Section::Updates),
            item(t!("settings-section-plugins"), Section::Plugins),
        ]
        .spacing(t.spacing.x(0.5))
        .width(216);

        let content: Element<'_, Message> = match page.section {
            Section::Appearance => self.appearance_section(),
            Section::Terminal => self.terminal_section(page),
            Section::Highlighting => self.highlighting_section(page),
            Section::Logging => self.logging_section(),
            Section::Security => self.security_section(page),
            Section::Updates => self.updates_section(),
            Section::Plugins => self.plugins_settings_link(),
        };
        let header = column![
            text(t!("page-settings")).size(t.text.h1).color(c.text),
            text(t!("settings-subtitle"))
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

    fn heading<'a>(&'a self, title: String, hint: String) -> Element<'a, Message> {
        let t = &self.theme;
        column![
            text(title).size(t.text.xl).color(t.colors.text),
            ui::caption(t, hint),
        ]
        .spacing(t.spacing.x(0.5))
        .into()
    }

    fn label<'a>(&self, label: String) -> Element<'a, Message> {
        text(label)
            .size(self.theme.text.md)
            .color(self.theme.colors.text_muted)
            .into()
    }

    fn appearance_section(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let languages = [
            (
                LanguageChoice::System,
                t!(
                    "settings-language-system",
                    lang = Lang::system().native_name()
                ),
            ),
            (LanguageChoice::Fr, Lang::Fr.native_name().to_owned()),
            (LanguageChoice::En, Lang::En.native_name().to_owned()),
        ];
        let language = container(ui::segmented(
            t,
            &languages,
            self.settings.language,
            |choice| Message::Settings(SettingsMsg::Language(choice)),
        ))
        .width(460);
        column![
            self.heading(t!("settings-language"), t!("settings-language-hint")),
            language,
            Space::new().height(t.spacing.x(1.0)),
            self.heading(t!("settings-theme"), t!("settings-theme-hint")),
            row![
                self.theme_card(t!("settings-theme-dark"), ThemeChoice::Dark, Theme::dark()),
                self.theme_card(
                    t!("settings-theme-light"),
                    ThemeChoice::Light,
                    Theme::light()
                ),
            ]
            .spacing(t.spacing.x(2.0)),
        ]
        .spacing(t.spacing.x(2.0))
        .into()
    }

    /// Carte de thème : aperçu miniature dans les couleurs du thème, nom, coche si choisi.
    fn theme_card<'a>(
        &'a self,
        label: String,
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
            label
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
                text(t!("settings-font-size", size = size))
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
            self.label(t!("settings-font")),
            row![picker, size_box]
                .spacing(t.spacing.x(2.0))
                .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(1.0));
        font = font.push(ui::caption(
            t,
            match &page.system_fonts {
                None => t!("settings-font-searching"),
                Some(_) => t!(
                    "settings-font-measured",
                    width = i18n::decimal(self.metrics.width, 1),
                    height = i18n::decimal(self.metrics.height, 0),
                    default = DEFAULT_FONT
                ),
            },
        ));
        let cursor = column![
            self.label(t!("settings-cursor")),
            container(ui::segmented(
                t,
                &[
                    (CursorChoice::Block, t!("settings-cursor-block")),
                    (CursorChoice::Beam, t!("settings-cursor-beam")),
                    (CursorChoice::Underline, t!("settings-cursor-underline")),
                ],
                self.settings.cursor,
                |choice| Message::Settings(SettingsMsg::Cursor(choice)),
            ))
            .width(300),
            ui::caption(t, t!("settings-cursor-hint")),
        ]
        .spacing(t.spacing.x(1.0));
        let button_bar = column![
            self.label(t!("settings-button-bar")),
            row![
                ui::switch(t, self.settings.show_button_bar, |on| Message::Settings(
                    SettingsMsg::ButtonBar(on)
                )),
                ui::caption(t, t!("settings-button-bar-hint", shift = t!("key-shift"))),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(1.0));
        column![
            self.heading(
                t!("settings-section-terminal"),
                t!("settings-terminal-hint")
            ),
            font,
            cursor,
            button_bar,
            column![
                self.label(t!("settings-password-prompts")),
                row![
                    ui::switch(t, self.settings.password_prompts, |on| Message::Settings(
                        SettingsMsg::PasswordPrompts(on)
                    )),
                    ui::caption(t, t!("settings-password-prompts-hint")),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            ]
            .spacing(t.spacing.x(1.0)),
            column![
                self.label(t!("settings-local-shell")),
                ui::text_field(
                    t,
                    &sshrust_core::local_shell::default_shell(),
                    &self.settings.local_shell,
                    false,
                    |v| Message::Settings(SettingsMsg::LocalShell(v))
                ),
                ui::caption(t, t!("settings-local-shell-hint", shift = t!("key-shift"))),
            ]
            .spacing(t.spacing.x(1.0)),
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
        let line = |s: String, color: Color| text(s).font(font).size(size).color(color);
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
                line("user@prod:~$ ls".into(), palette.normal[2]),
                line("app  logs  README".into(), palette.foreground),
                line(t!("settings-preview-warn"), palette.normal[3]),
                line(t!("settings-preview-error"), palette.normal[1]),
                Space::new().height(t.spacing.x(1.0)),
                row![line("user@prod:~$ ".into(), palette.normal[2]), cursor],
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
                text(t!("settings-preview")).size(t.text.lg).color(c.text),
                terminal,
                self.label(t!("settings-palette")),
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
        let mut list = column![text(t!("settings-shortcuts")).size(t.text.lg).color(c.text)]
            .spacing(t.spacing.x(1.75));
        for (action, keys) in shortcuts() {
            list = list.push(
                row![
                    text(action)
                        .size(t.text.md)
                        .color(c.text)
                        .width(Length::Fill),
                    text(keys).size(t.text.sm).color(c.text_subtle),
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

    /// Surlignage : préréglages réseau (interrupteurs, exemple dans la couleur du préréglage
    /// sur le fond du terminal), puis règles globales.
    fn highlighting_section<'a>(&'a self, page: &'a SettingsPage) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let palette = t.terminal_palette();
        let terminal_bg = palette.background;
        let terminal_bg = Color::from_rgb8(terminal_bg.r, terminal_bg.g, terminal_bg.b);
        let mut presets = column![].spacing(t.spacing.x(1.0));
        for preset in Preset::ALL {
            let on = self.settings.highlight_presets.contains(&preset);
            let color = palette.ansi[preset.color().ansi_index()];
            let sample = container(
                text(preset.sample())
                    .font(fonts::MONO)
                    .size(t.text.sm)
                    .color(Color::from_rgb8(color.r, color.g, color.b)),
            )
            .padding([t.spacing.x(0.25), t.spacing.x(1.0)])
            .style(move |_| ui::surface(terminal_bg, None));
            presets = presets.push(
                row![
                    ui::switch(t, on, move |on| Message::Settings(SettingsMsg::Preset(
                        preset, on
                    ))),
                    text(preset.label())
                        .size(t.text.md)
                        .color(c.text)
                        .width(200),
                    sample,
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            );
        }
        column![
            self.heading(t!("settings-hl-presets"), t!("settings-hl-presets-hint")),
            presets,
            Space::new().height(t.spacing.x(1.0)),
            self.heading(t!("settings-hl-rules"), t!("settings-hl-rules-hint")),
            highlights::editor(
                t,
                &self.settings.highlights,
                &page.rule_draft,
                "settings-hl-pattern",
                |edit| Message::Settings(SettingsMsg::Rule(edit)),
            ),
        ]
        .spacing(t.spacing.x(1.5))
        .max_width(720)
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
            VaultState::Absent => ui::caption(t, t!("settings-master-no-vault")),
            VaultState::Locked => ui::caption(t, t!("settings-master-locked")),
            VaultState::Unlocked(_) => {
                let submit = Message::Settings(SettingsMsg::ChangeMaster);
                let mut col = column![
                    ui::secret_field(
                        t,
                        &t!("settings-master-current"),
                        &page.master_current,
                        "settings-master-current",
                        |v| Message::Settings(SettingsMsg::MasterCurrent(v)),
                        submit.clone(),
                    ),
                    ui::secret_field(
                        t,
                        &t!("settings-master-new"),
                        &page.master_new,
                        "settings-master-new",
                        |v| Message::Settings(SettingsMsg::MasterNew(v)),
                        submit.clone(),
                    ),
                    ui::secret_field(
                        t,
                        &t!("settings-master-confirm"),
                        &page.master_confirm,
                        "settings-master-confirm",
                        |v| Message::Settings(SettingsMsg::MasterConfirm(v)),
                        submit.clone(),
                    ),
                    ui::primary_button(t, t!("settings-master-change"), Some(submit)),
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
            self.heading(t!("settings-auto-lock"), t!("settings-auto-lock-hint")),
            locks,
            Space::new().height(t.spacing.x(2.0)),
            self.heading(t!("settings-master"), t!("settings-master-hint")),
            master,
        ]
        .spacing(t.spacing.x(1.5))
        .into()
    }
}

impl App {
    /// Dossier des journaux (réglé, ou celui par défaut).
    pub(crate) fn log_dir(&self) -> std::path::PathBuf {
        self.settings.log_dir.clone().unwrap_or_else(|| {
            let home = self
                .paths
                .as_ref()
                .map(|p| p.home.clone())
                .unwrap_or_default();
            crate::session_log::default_dir(&home)
        })
    }

    /// Réglages › Journaux : activation globale, dossier, nom, horodatage, rotation.
    fn logging_section(&self) -> Element<'_, Message> {
        use crate::session_log::{SIZE_CHOICES_MB, VARIABLES, file_name};
        let t = &self.theme;
        let c = t.colors;
        let s = &self.settings;
        let switch_row = |on: bool, label: String, msg: fn(bool) -> SettingsMsg| {
            row![
                ui::switch(t, on, move |on| Message::Settings(msg(on))),
                text(label).size(t.text.base).color(c.text),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center)
        };
        let folder = column![
            self.label(t!("settings-log-folder")),
            row![
                container(
                    text(self.log_dir().display().to_string())
                        .font(fonts::MONO)
                        .size(t.text.md)
                        .color(c.text),
                )
                .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
                .width(Length::Fill)
                .style(move |_| ui::surface(c.background, Some(c.border))),
                ui::secondary_button(
                    t,
                    t!("settings-log-choose"),
                    Some(Message::Settings(SettingsMsg::LogBrowse))
                ),
                ui::ghost_button(
                    t,
                    t!("settings-log-default"),
                    s.log_dir
                        .is_some()
                        .then_some(Message::Settings(SettingsMsg::LogDefaultDir)),
                ),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        ]
        .spacing(t.spacing.x(1.0));
        let example = file_name(&s.log_name, "web-01", "deploy", &jiff::ZonedDateTime::now());
        let name = column![
            self.label(t!("settings-log-name")),
            ui::text_field(
                t,
                crate::session_log::DEFAULT_TEMPLATE,
                &s.log_name,
                false,
                |v| { Message::Settings(SettingsMsg::LogName(v)) }
            ),
            ui::caption(
                t,
                t!(
                    "settings-log-name-hint",
                    variables = VARIABLES.join(" "),
                    example = example
                )
            ),
        ]
        .spacing(t.spacing.x(1.0));
        let sizes: Vec<(u32, String)> = SIZE_CHOICES_MB
            .iter()
            .map(|&mb| (mb, t!("settings-log-size", size = mb)))
            .collect();
        let size = column![
            self.label(t!("settings-log-rotation")),
            container(ui::segmented(t, &sizes, s.log_max_mb, |mb| {
                Message::Settings(SettingsMsg::LogMaxMb(mb))
            }))
            .width(360),
            ui::caption(t, t!("settings-log-rotation-hint")),
        ]
        .spacing(t.spacing.x(1.0));
        column![
            self.heading(t!("settings-section-logging"), t!("settings-log-hint")),
            ui::warning_box(t, t!("log-warning")),
            switch_row(s.log_all, t!("settings-log-all"), SettingsMsg::LogAll),
            ui::caption(t, t!("settings-log-per-host")),
            folder,
            name,
            switch_row(
                s.log_timestamps,
                t!("settings-log-timestamps"),
                SettingsMsg::LogTimestamps
            ),
            size,
        ]
        .spacing(t.spacing.x(2.5))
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

    #[test]
    fn choosing_a_language_applies_it_at_once_and_keeps_it() {
        let mut app = App::demo().expect("application de démonstration");
        let _ = app.update(Message::OpenSettings);
        assert_eq!(t!("page-settings"), "Réglages");
        let _ = app.update(Message::Settings(SettingsMsg::Language(LanguageChoice::En)));
        assert_eq!(app.settings.language, LanguageChoice::En);
        assert_eq!(i18n::current(), Lang::En);
        assert_eq!(t!("page-settings"), "Settings");
        assert_eq!(lock_label(0), "Never");
        assert_eq!(shortcuts()[0].1, "Ctrl Shift T");
        // La vue se construit dans la nouvelle langue sans redémarrer.
        let _ = app.view();
        let _ = app.update(Message::Settings(SettingsMsg::Language(LanguageChoice::Fr)));
        assert_eq!(t!("page-settings"), "Réglages");
        assert_eq!(shortcuts()[0].1, "Ctrl Maj T");
    }
}
