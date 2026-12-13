//! Mises à jour dans l'application : vérification (au démarrage, au plus une fois par jour,
//! ou à la demande), annonce, téléchargement vérifié puis installation (voir `update.rs`).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use iced::widget::{column, container, progress_bar, row, text};
use iced::{Alignment, Background, Border, Element, Length, Task};

use crate::app::{App, Message};
use crate::settings_view::Section;
use crate::storage;
use crate::ui::{self, Status};
use crate::update::{self, Download, Installed, Platform, Release};

/// Où en est la mise à jour.
#[derive(Debug, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading {
        release: Release,
        progress: Arc<Download>,
    },
    Done {
        release: Release,
        installed: Installed,
    },
    Failed(String),
}

impl UpdateState {
    /// Version annoncée dans la barre latérale (disponible, en cours ou installée).
    fn announced(&self) -> Option<&Release> {
        match self {
            Self::Available(release)
            | Self::Downloading { release, .. }
            | Self::Done { release, .. } => Some(release),
            _ => None,
        }
    }

    pub fn is_downloading(&self) -> bool {
        matches!(self, Self::Downloading { .. })
    }
}

#[derive(Debug, Clone)]
pub enum UpdateMsg {
    Check,
    Checked(Result<Option<Release>, String>),
    Install,
    Installed(Result<Installed, String>),
    Restart,
    Auto(bool),
    Notes,
}

impl App {
    /// Vérification automatique au démarrage, si elle est active et date de plus d'un jour.
    pub(crate) fn startup_update_check(&mut self) -> Task<Message> {
        let due = storage::now_secs().saturating_sub(self.settings.last_update_check)
            >= update::CHECK_EVERY.as_secs();
        if self.settings.check_updates && due {
            self.check_update()
        } else {
            Task::none()
        }
    }

    fn check_update(&mut self) -> Task<Message> {
        if matches!(
            self.update,
            UpdateState::Checking | UpdateState::Downloading { .. }
        ) {
            return Task::none();
        }
        self.update = UpdateState::Checking;
        self.settings.last_update_check = storage::now_secs();
        self.save_settings();
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| update::check(Platform::current()))
                    .await
                    .unwrap_or_else(|_| Err("vérification interrompue".to_owned()))
            },
            |result| Message::Update(UpdateMsg::Checked(result)),
        )
    }

    pub(crate) fn update_msg(&mut self, message: UpdateMsg) -> Task<Message> {
        match message {
            UpdateMsg::Check => return self.check_update(),
            UpdateMsg::Checked(result) => {
                self.update = match result {
                    Ok(Some(release)) => UpdateState::Available(release),
                    Ok(None) => UpdateState::UpToDate,
                    Err(error) => UpdateState::Failed(error),
                };
            }
            UpdateMsg::Install => {
                let UpdateState::Available(release) = &self.update else {
                    return Task::none();
                };
                let Some(package) = release.package.clone() else {
                    return Task::none();
                };
                let progress = Arc::new(Download::default());
                let shared = progress.clone();
                self.update = UpdateState::Downloading {
                    release: release.clone(),
                    progress,
                };
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            // La signature est vérifiée dans `download`, AVANT `install`.
                            let bytes = update::download(&package, &shared)?;
                            update::install(&package, &bytes)
                        })
                        .await
                        .unwrap_or_else(|_| Err("installation interrompue".to_owned()))
                    },
                    |result| Message::Update(UpdateMsg::Installed(result)),
                );
            }
            UpdateMsg::Installed(result) => {
                let UpdateState::Downloading { release, .. } = std::mem::take(&mut self.update)
                else {
                    return Task::none();
                };
                match result {
                    // L'installateur Windows remplace l'application : elle doit se fermer.
                    Ok(Installed::Launched) => return iced::exit(),
                    Ok(installed) => self.update = UpdateState::Done { release, installed },
                    Err(error) => self.update = UpdateState::Failed(error),
                }
            }
            UpdateMsg::Restart => {
                if let UpdateState::Done {
                    installed: Installed::Restart(path),
                    ..
                } = &self.update
                {
                    match std::process::Command::new(path).spawn() {
                        Ok(_) => return iced::exit(),
                        Err(e) => {
                            self.update = UpdateState::Failed(format!(
                                "relance impossible ({e}) : relancez SSHRUST vous-même"
                            ));
                        }
                    }
                }
            }
            UpdateMsg::Auto(on) => {
                self.settings.check_updates = on;
                self.save_settings();
            }
            UpdateMsg::Notes => {
                if let Some(release) = self.update.announced() {
                    return crate::app::open_link(release.page.clone());
                }
            }
        }
        Task::none()
    }

    /// Section « Mises à jour » des réglages.
    pub(crate) fn updates_section(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let busy = matches!(
            self.update,
            UpdateState::Checking | UpdateState::Downloading { .. }
        );
        let auto = row![
            column![
                text("Vérifier au démarrage")
                    .size(t.text.md)
                    .color(c.text),
                ui::caption(
                    t,
                    "Au plus une fois par jour ; contacte api.github.com, rien d'autre n'est envoyé."
                ),
            ]
            .spacing(t.spacing.x(0.25))
            .width(Length::Fill),
            ui::switch(t, self.settings.check_updates, |on| {
                Message::Update(UpdateMsg::Auto(on))
            }),
        ]
        .align_y(Alignment::Center)
        .spacing(t.spacing.x(2.0));

        let status: Element<'_, Message> = match &self.update {
            UpdateState::Idle => ui::caption(t, "Aucune vérification depuis le lancement."),
            UpdateState::Checking => ui::caption(t, "Recherche en cours…"),
            UpdateState::UpToDate => text("SSHRUST est à jour.")
                .size(t.text.md)
                .color(c.success)
                .into(),
            UpdateState::Failed(error) => text(format!("Échec : {error}"))
                .size(t.text.md)
                .color(c.error)
                .into(),
            UpdateState::Available(release) => {
                let mut col = column![
                    text(format!("SSHRUST {} est disponible", release.version))
                        .size(t.text.lg)
                        .color(c.text),
                ]
                .spacing(t.spacing.x(1.0));
                col = match &release.package {
                    Some(package) => col
                        .push(ui::caption(
                            t,
                            format!(
                                "{} · {} · la signature est vérifiée avant toute installation.",
                                package.name,
                                crate::sftp_tab::human_size(package.size)
                            ),
                        ))
                        .push(
                            row![
                                ui::primary_button(
                                    t,
                                    "Télécharger et installer",
                                    Some(Message::Update(UpdateMsg::Install))
                                ),
                                ui::link_button(
                                    t,
                                    "Notes de version",
                                    Some(Message::Update(UpdateMsg::Notes))
                                ),
                            ]
                            .spacing(t.spacing.x(2.0))
                            .align_y(Alignment::Center),
                        ),
                    None => col
                        .push(ui::caption(
                            t,
                            "Aucun paquet signé pour ce système : installation manuelle depuis \
                             la page de la version.",
                        ))
                        .push(ui::link_button(
                            t,
                            "Ouvrir la page de la version",
                            Some(Message::Update(UpdateMsg::Notes)),
                        )),
                };
                col.into()
            }
            UpdateState::Downloading { release, progress } => {
                let done = progress.done.load(Ordering::Relaxed);
                let total = progress.total.load(Ordering::Relaxed);
                let ratio = if total == 0 {
                    0.0
                } else {
                    done as f32 / total as f32
                };
                column![
                    text(format!("Téléchargement de SSHRUST {}…", release.version))
                        .size(t.text.md)
                        .color(c.text),
                    progress_bar(0.0..=1.0, ratio).girth(6).style(move |_| {
                        progress_bar::Style {
                            background: Background::Color(c.surface_2),
                            bar: Background::Color(c.primary),
                            border: Border {
                                radius: 3.0.into(),
                                ..Border::default()
                            },
                        }
                    }),
                    ui::caption(
                        t,
                        format!(
                            "{:.0} % · {} sur {} · puis vérification de la signature",
                            ratio * 100.0,
                            crate::sftp_tab::human_size(done),
                            crate::sftp_tab::human_size(total)
                        )
                    ),
                ]
                .spacing(t.spacing.x(1.0))
                .max_width(520)
                .into()
            }
            UpdateState::Done { release, installed } => {
                let title = text(format!("SSHRUST {} : signature vérifiée", release.version))
                    .size(t.text.md)
                    .color(c.success);
                match installed {
                    Installed::Restart(_) => column![
                        title,
                        ui::caption(t, "La nouvelle version est installée."),
                        ui::primary_button(
                            t,
                            "Redémarrer SSHRUST",
                            Some(Message::Update(UpdateMsg::Restart))
                        ),
                    ],
                    Installed::Opened(path) => column![
                        title,
                        ui::caption(
                            t,
                            format!(
                                "Image disque ouverte ({}) : glissez SSHRUST dans Applications, \
                                 puis relancez-le.",
                                path.display()
                            )
                        ),
                    ],
                    Installed::Saved { path, command } => column![
                        title,
                        ui::caption(
                            t,
                            format!(
                                "Paquet enregistré dans {}. Installez-le dans un terminal :",
                                path.display()
                            )
                        ),
                        text(command.as_str())
                            .font(crate::fonts::MONO)
                            .size(t.text.sm)
                            .color(c.text),
                    ],
                    Installed::Launched => column![title],
                }
                .spacing(t.spacing.x(1.0))
                .into()
            }
        };

        column![
            column![
                text("Mises à jour").size(t.text.xl).color(c.text),
                ui::caption(t, format!("Version installée : {}", update::CURRENT)),
            ]
            .spacing(t.spacing.x(0.5)),
            auto,
            row![ui::secondary_button(
                t,
                "Rechercher maintenant",
                (!busy).then_some(Message::Update(UpdateMsg::Check))
            )],
            status,
        ]
        .spacing(t.spacing.x(2.5))
        .into()
    }

    /// Carte « mise à jour disponible » de la barre latérale (rien sinon).
    pub(crate) fn update_card(&self) -> Option<Element<'_, Message>> {
        let release = self.update.announced()?;
        let t = &self.theme;
        let c = t.colors;
        let detail = match &self.update {
            UpdateState::Downloading { .. } => "Téléchargement…",
            UpdateState::Done { .. } => "Prête à finir",
            _ => "Voir dans les réglages",
        };
        let radius = t.radius.md;
        let card = container(
            row![
                ui::status_dot(t, Status::Ok),
                column![
                    text(format!("Version {} disponible", release.version))
                        .size(t.text.md)
                        .font(ui::SEMIBOLD)
                        .color(c.text),
                    text(detail).size(t.text.xs).color(c.text_subtle),
                ]
                .spacing(2),
            ]
            .spacing(t.spacing.x(1.25))
            .align_y(Alignment::Center),
        )
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.primary_tint)),
            border: Border {
                color: c.primary,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        Some(
            iced::widget::mouse_area(card)
                .on_press(Message::OpenSettingsAt(Section::Updates))
                .interaction(iced::mouse::Interaction::Pointer)
                .into(),
        )
    }
}
