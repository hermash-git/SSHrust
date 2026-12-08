//! Onglet SFTP : deux volets (local / distant) et un transfert à la fois (écran 7, v1).

use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::widget::{Space, column, container, mouse_area, progress_bar, row, scrollable, text};
use iced::{Alignment, Background, Border, Element, Length};
use sshrust_core::sftp::{list_local, remote_join, remote_parent};
use sshrust_core::{CancelFlag, Entry, Progress};
use tokio::sync::mpsc::UnboundedSender;

use crate::session::{Connection, SecretSlot, TabId};
use crate::sftp_session::{Direction, SftpCommand, SftpEvent};
use crate::storage;
use crate::theme::Theme;
use crate::ui::{self, Status};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Local,
    Remote,
}

#[derive(Debug, Clone)]
pub enum SftpMsg {
    Select(Side, String),
    Open(Side, String),
    Parent(Side),
    Refresh(Side),
    PathInput(Side, String),
    PathSubmit(Side),
    Upload,
    Download,
    Cancel,
}

/// Ce que l'application doit faire après un message ou un événement de l'onglet.
pub enum SftpAction {
    None,
    /// Demander confirmation avant d'écraser `target`, puis relancer le transfert.
    ConfirmOverwrite {
        direction: Direction,
        local: PathBuf,
        remote: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpState {
    Connecting,
    Ready,
    Failed(String),
    Closed,
}

/// Un volet : chemin, contenu, sélection.
#[derive(Debug, Default)]
pub struct Pane {
    pub path: String,
    pub path_input: String,
    pub entries: Vec<Entry>,
    pub selected: Option<String>,
    pub error: Option<String>,
}

impl Pane {
    fn selected_file(&self) -> Option<&Entry> {
        let name = self.selected.as_ref()?;
        self.entries.iter().find(|e| &e.name == name && !e.is_dir())
    }
}

/// Transfert en cours.
pub struct Transfer {
    pub direction: Direction,
    pub name: String,
    pub progress: Progress,
    pub started: Instant,
    pub cancel: CancelFlag,
}

pub struct SftpTab {
    pub id: TabId,
    pub title: String,
    pub connection: Connection,
    pub secret: SecretSlot,
    pub state: SftpState,
    commands: Option<UnboundedSender<SftpCommand>>,
    pub local: Pane,
    pub remote: Pane,
    pub transfer: Option<Transfer>,
    /// Résultat du dernier transfert (message, erreur ?).
    pub last_result: Option<(String, bool)>,
    /// Onglet de démonstration (mode capture) : aucune connexion n'est lancée.
    pub demo: bool,
}

impl SftpTab {
    pub fn new(
        id: TabId,
        title: String,
        connection: Connection,
        secret: SecretSlot,
        home: &Path,
    ) -> Self {
        let mut tab = Self {
            id,
            title,
            connection,
            secret,
            state: SftpState::Connecting,
            commands: None,
            local: Pane::default(),
            remote: Pane::default(),
            transfer: None,
            last_result: None,
            demo: false,
        };
        tab.list_local(home.display().to_string());
        tab
    }

    pub fn status(&self) -> Status {
        match self.state {
            SftpState::Connecting => Status::Pending,
            SftpState::Ready => Status::Ok,
            SftpState::Failed(_) => Status::Error,
            SftpState::Closed => Status::Idle,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.state == SftpState::Ready
    }

    fn send(&self, command: SftpCommand) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// Relance la connexion (nouvel emplacement de secret = nouvel abonnement).
    pub fn restart(&mut self, secret: Option<sshrust_core::Zeroizing<String>>) {
        self.secret = SecretSlot::new(secret);
        self.state = SftpState::Connecting;
        self.commands = None;
        self.transfer = None;
    }

    pub fn close(&self) {
        self.send(SftpCommand::Close);
    }

    fn list_local(&mut self, path: String) {
        match list_local(Path::new(&path)) {
            Ok(entries) => {
                self.local.entries = entries;
                self.local.error = None;
                self.local.path = path.clone();
                self.local.path_input = path;
                self.local.selected = None;
            }
            Err(e) => {
                self.local.error = Some(e.to_string());
                self.local.path_input = self.local.path.clone();
            }
        }
    }

    fn list(&mut self, side: Side, path: String) {
        match side {
            Side::Local => self.list_local(path),
            Side::Remote => self.send(SftpCommand::List(path)),
        }
    }

    fn pane(&mut self, side: Side) -> &mut Pane {
        match side {
            Side::Local => &mut self.local,
            Side::Remote => &mut self.remote,
        }
    }

    /// Lance un transfert (sans vérifier l'écrasement : déjà confirmé ou inutile).
    pub fn start_transfer(
        &mut self,
        direction: Direction,
        local: PathBuf,
        remote: String,
        overwrite: bool,
    ) {
        if self.transfer.is_some() {
            return;
        }
        let name = match direction {
            Direction::Upload => local.file_name().map(|n| n.to_string_lossy().into_owned()),
            Direction::Download => remote.rsplit('/').next().map(str::to_owned),
        }
        .unwrap_or_default();
        let cancel = CancelFlag::default();
        self.transfer = Some(Transfer {
            direction,
            name,
            progress: Progress { done: 0, total: 0 },
            started: Instant::now(),
            cancel: cancel.clone(),
        });
        self.last_result = None;
        self.send(SftpCommand::Transfer {
            direction,
            local,
            remote,
            overwrite,
            cancel,
        });
    }

    pub fn update(&mut self, message: SftpMsg) -> SftpAction {
        match message {
            SftpMsg::Select(side, name) => self.pane(side).selected = Some(name),
            SftpMsg::Open(side, name) => {
                let pane = self.pane(side);
                let is_dir = pane.entries.iter().any(|e| e.name == name && e.is_dir());
                if is_dir {
                    let path = match side {
                        Side::Local => Path::new(&pane.path).join(&name).display().to_string(),
                        Side::Remote => remote_join(&pane.path, &name),
                    };
                    self.list(side, path);
                }
            }
            SftpMsg::Parent(side) => {
                let path = match side {
                    Side::Local => Path::new(&self.local.path)
                        .parent()
                        .map_or_else(|| self.local.path.clone(), |p| p.display().to_string()),
                    Side::Remote => remote_parent(&self.remote.path),
                };
                self.list(side, path);
            }
            SftpMsg::Refresh(side) => {
                let path = self.pane(side).path.clone();
                self.list(side, path);
            }
            SftpMsg::PathInput(side, value) => self.pane(side).path_input = value,
            SftpMsg::PathSubmit(side) => {
                let path = self.pane(side).path_input.trim().to_owned();
                if !path.is_empty() {
                    self.list(side, path);
                }
            }
            SftpMsg::Upload => {
                if let Some(file) = self.local.selected_file() {
                    let local = Path::new(&self.local.path).join(&file.name);
                    let remote = remote_join(&self.remote.path, &file.name);
                    // L'existence distante est vérifiée par la tâche (confirmation si besoin).
                    self.start_transfer(Direction::Upload, local, remote, false);
                }
            }
            SftpMsg::Download => {
                if let Some(file) = self.remote.selected_file() {
                    let remote = remote_join(&self.remote.path, &file.name);
                    let local = Path::new(&self.local.path).join(&file.name);
                    if local.exists() {
                        return SftpAction::ConfirmOverwrite {
                            direction: Direction::Download,
                            local,
                            remote,
                        };
                    }
                    self.start_transfer(Direction::Download, local, remote, false);
                }
            }
            SftpMsg::Cancel => {
                if let Some(transfer) = &self.transfer {
                    transfer.cancel.cancel();
                }
            }
        }
        SftpAction::None
    }

    pub fn on_event(&mut self, event: SftpEvent) -> SftpAction {
        match event {
            SftpEvent::Ready { commands, home } => {
                self.commands = Some(commands);
                self.state = SftpState::Ready;
                self.remote.path = home.clone();
                self.remote.path_input = home;
            }
            SftpEvent::Listing { path, result } => match result {
                Ok(entries) => {
                    self.remote.entries = entries;
                    self.remote.error = None;
                    self.remote.path = path.clone();
                    self.remote.path_input = path;
                    self.remote.selected = None;
                }
                Err(error) => {
                    self.remote.error = Some(error);
                    self.remote.path_input = self.remote.path.clone();
                }
            },
            SftpEvent::Progress(progress) => {
                if let Some(transfer) = &mut self.transfer {
                    transfer.progress = progress;
                }
            }
            SftpEvent::NeedsOverwrite { local, remote } => {
                self.transfer = None;
                return SftpAction::ConfirmOverwrite {
                    direction: Direction::Upload,
                    local,
                    remote,
                };
            }
            SftpEvent::TransferDone(result) => {
                let transfer = self.transfer.take();
                let name = transfer.as_ref().map_or(String::new(), |t| t.name.clone());
                self.last_result = Some(match result {
                    Ok(bytes) => (
                        format!("« {name} » transféré ({})", human_size(bytes)),
                        false,
                    ),
                    Err(error) => (format!("« {name} » : {error}"), true),
                });
                // Actualise le volet de destination.
                match transfer.map(|t| t.direction) {
                    Some(Direction::Upload) => {
                        self.send(SftpCommand::List(self.remote.path.clone()))
                    }
                    Some(Direction::Download) => self.list_local(self.local.path.clone()),
                    None => {}
                }
            }
            SftpEvent::Failed { message, .. } => {
                self.transfer = None;
                self.commands = None;
                self.state = SftpState::Failed(message);
            }
            SftpEvent::Closed => {
                self.commands = None;
                self.state = SftpState::Closed;
            }
        }
        SftpAction::None
    }

    pub fn view<'a>(&'a self, t: &'a Theme) -> Element<'a, SftpMsg> {
        let c = t.colors;
        let connected = self.is_connected();
        let busy = self.transfer.is_some();
        let actions = column![
            ui::primary_button(
                t,
                "Envoyer →",
                (connected && !busy && self.local.selected_file().is_some())
                    .then_some(SftpMsg::Upload)
            ),
            ui::primary_button(
                t,
                "← Télécharger",
                (connected && !busy && self.remote.selected_file().is_some())
                    .then_some(SftpMsg::Download)
            ),
        ]
        .spacing(t.spacing.x(1.0))
        .align_x(Alignment::Center);

        let remote_title = match &self.state {
            SftpState::Connecting => "Distant (connexion…)".to_owned(),
            SftpState::Ready => format!("Distant · {}", self.connection.label()),
            SftpState::Failed(_) => "Distant (déconnecté)".to_owned(),
            SftpState::Closed => "Distant (fermé)".to_owned(),
        };
        let panes = row![
            pane_view(t, "Local", &self.local, Side::Local, true),
            container(actions).center_y(Length::Fill),
            pane_view(t, remote_title, &self.remote, Side::Remote, connected),
        ]
        .spacing(t.spacing.x(1.5))
        .height(Length::Fill);

        container(column![panes, self.transfer_bar(t)].spacing(t.spacing.x(1.5)))
            .padding(t.spacing.x(2.0))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| ui::surface(c.background, None))
            .into()
    }

    /// Barre du bas : transfert en cours (progression, débit, temps restant, Annuler) ou
    /// résultat du dernier transfert.
    fn transfer_bar<'a>(&'a self, t: &'a Theme) -> Element<'a, SftpMsg> {
        let c = t.colors;
        let content: Element<'a, SftpMsg> = match &self.transfer {
            Some(transfer) => {
                let Progress { done, total } = transfer.progress;
                let ratio = if total == 0 {
                    0.0
                } else {
                    done as f32 / total as f32
                };
                let elapsed = transfer.started.elapsed().as_secs_f64().max(0.001);
                let speed = done as f64 / elapsed;
                let eta = if speed > 0.0 && total > done {
                    format!(" · reste {}", human_duration((total - done) as f64 / speed))
                } else {
                    String::new()
                };
                let arrow = match transfer.direction {
                    Direction::Upload => "↑",
                    Direction::Download => "↓",
                };
                row![
                    text(format!("{arrow} {}", transfer.name))
                        .size(t.text.md)
                        .color(c.text),
                    container(progress_bar(0.0..=1.0, ratio).girth(8)).width(Length::Fill),
                    ui::caption(
                        t,
                        format!(
                            "{:.0} % · {} / {} · {}/s{eta}",
                            ratio * 100.0,
                            human_size(done),
                            human_size(total),
                            human_size(speed as u64)
                        )
                    ),
                    ui::ghost_button(t, "Annuler", Some(SftpMsg::Cancel)),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center)
                .into()
            }
            None => match &self.last_result {
                Some((message, is_error)) => text(message.as_str())
                    .size(t.text.md)
                    .color(if *is_error { c.error } else { c.success })
                    .into(),
                None => match &self.state {
                    SftpState::Failed(error) => {
                        text(error.as_str()).size(t.text.md).color(c.error).into()
                    }
                    _ => ui::caption(
                        t,
                        "Sélectionnez un fichier, puis « Envoyer → » ou « ← Télécharger ».",
                    ),
                },
            },
        };
        let radius = t.radius.md;
        container(content)
            .padding([t.spacing.x(1.25), t.spacing.x(2.0)])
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
}

fn pane_view<'a>(
    t: &'a Theme,
    title: impl text::IntoFragment<'a>,
    pane: &'a Pane,
    side: Side,
    enabled: bool,
) -> Element<'a, SftpMsg> {
    let c = t.colors;
    let header = row![
        text(title).size(t.text.base).color(c.text),
        Space::new().width(Length::Fill),
        ui::ghost_button(t, "↑ Parent", enabled.then_some(SftpMsg::Parent(side))),
        ui::ghost_button(t, "Actualiser", enabled.then_some(SftpMsg::Refresh(side))),
    ]
    .spacing(t.spacing.x(0.5))
    .align_y(Alignment::Center);
    let path = ui::text_field(
        t,
        "Chemin",
        &pane.path_input,
        pane.error.is_some(),
        move |v| SftpMsg::PathInput(side, v),
    );
    let path_row = row![
        container(path).width(Length::Fill),
        ui::ghost_button(t, "Aller", enabled.then_some(SftpMsg::PathSubmit(side))),
    ]
    .spacing(t.spacing.x(0.5))
    .align_y(Alignment::Center);

    let mut list = column![].spacing(t.spacing.x(0.25));
    if let Some(error) = &pane.error {
        list = list.push(text(error.as_str()).size(t.text.sm).color(c.error));
    }
    for entry in &pane.entries {
        let selected = pane.selected.as_deref() == Some(entry.name.as_str());
        let radius = t.radius.sm;
        let (icon, size) = if entry.is_dir() {
            ("▸", String::new())
        } else {
            (" ", human_size(entry.size))
        };
        let date = entry
            .modified
            .map(|m| storage::relative_time(storage::now_secs(), m))
            .unwrap_or_default();
        list = list.push(
            mouse_area(
                container(
                    row![
                        text(icon).size(t.text.md).color(c.primary).width(16),
                        text(entry.name.as_str())
                            .size(t.text.md)
                            .color(if entry.is_dir() { c.text } else { c.text_muted })
                            .width(Length::Fill),
                        text(size).size(t.text.sm).color(c.text_subtle).width(90),
                        text(date).size(t.text.sm).color(c.text_subtle).width(110),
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
            .on_press(SftpMsg::Select(side, entry.name.clone()))
            .on_double_click(SftpMsg::Open(side, entry.name.clone())),
        );
    }

    let radius = t.radius.md;
    container(
        column![header, path_row, scrollable(list).height(Length::Fill)].spacing(t.spacing.x(1.0)),
    )
    .padding(t.spacing.x(1.5))
    .width(Length::Fill)
    .height(Length::Fill)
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

/// « 12,3 Mo », « 512 o »…
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} o")
    } else {
        format!("{value:.1} {}", UNITS[unit]).replace('.', ",")
    }
}

/// « 42 s », « 3 min 05 s ».
pub fn human_duration(secs: f64) -> String {
    let s = secs.ceil() as u64;
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use sshrust_core::{EntryKind, HostAuth, HostKeyPolicy, Target};

    fn temp_home() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-sftptab-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("dossier")).unwrap();
        std::fs::write(dir.join("local.txt"), b"abc").unwrap();
        dir
    }

    fn tab(home: &Path) -> SftpTab {
        let connection = Connection {
            host_id: 1,
            target: Target {
                host: "127.0.0.1".into(),
                port: 2222,
                user: "test".into(),
                host_key: HostKeyPolicy::Fingerprint("SHA256:x".into()),
            },
            auth: HostAuth::Password,
        };
        SftpTab::new(1, "SFTP".into(), connection, SecretSlot::default(), home)
    }

    fn file(name: &str) -> Entry {
        Entry {
            name: name.into(),
            kind: EntryKind::File,
            size: 10,
            modified: None,
        }
    }

    #[test]
    fn local_pane_starts_at_home_and_navigates() {
        let home = temp_home();
        let mut t = tab(&home);
        assert_eq!(t.local.path, home.display().to_string());
        assert_eq!(t.local.entries[0].name, "dossier", "dossiers d'abord");
        t.update(SftpMsg::Open(Side::Local, "dossier".into()));
        assert!(t.local.path.ends_with("dossier"));
        t.update(SftpMsg::Parent(Side::Local));
        assert_eq!(t.local.path, home.display().to_string());
    }

    #[test]
    fn remote_listing_and_download_confirmation() {
        let home = temp_home();
        let mut t = tab(&home);
        t.on_event(SftpEvent::Listing {
            path: "/config".into(),
            result: Ok(vec![file("local.txt"), file("nouveau.txt")]),
        });
        assert_eq!(t.remote.path, "/config");
        // Fichier local déjà présent : confirmation demandée, aucun transfert lancé.
        t.update(SftpMsg::Select(Side::Remote, "local.txt".into()));
        let action = t.update(SftpMsg::Download);
        assert!(matches!(
            action,
            SftpAction::ConfirmOverwrite {
                direction: Direction::Download,
                ..
            }
        ));
        assert!(t.transfer.is_none());
        // Fichier absent localement : le transfert démarre directement.
        t.update(SftpMsg::Select(Side::Remote, "nouveau.txt".into()));
        assert!(matches!(t.update(SftpMsg::Download), SftpAction::None));
        assert_eq!(
            t.transfer.as_ref().map(|x| x.name.as_str()),
            Some("nouveau.txt")
        );
        // Un seul transfert à la fois.
        t.start_transfer(
            Direction::Upload,
            home.join("local.txt"),
            "/config/x".into(),
            false,
        );
        assert_eq!(
            t.transfer.as_ref().map(|x| x.direction),
            Some(Direction::Download)
        );
    }

    #[test]
    fn transfer_end_reports_result_and_failures_disconnect() {
        let home = temp_home();
        let mut t = tab(&home);
        t.start_transfer(
            Direction::Upload,
            home.join("local.txt"),
            "/tmp/local.txt".into(),
            false,
        );
        t.on_event(SftpEvent::Progress(Progress { done: 1, total: 3 }));
        assert_eq!(t.transfer.as_ref().unwrap().progress.done, 1);
        t.on_event(SftpEvent::TransferDone(Err("transfert annulé".into())));
        assert!(t.transfer.is_none());
        assert_eq!(
            t.last_result,
            Some(("« local.txt » : transfert annulé".into(), true))
        );
        t.on_event(SftpEvent::Failed {
            message: "réseau".into(),
            retryable: true,
        });
        assert_eq!(t.state, SftpState::Failed("réseau".into()));
        assert_eq!(t.status(), Status::Error);
    }

    #[test]
    fn sizes_and_durations_are_human() {
        assert_eq!(human_size(512), "512 o");
        assert_eq!(human_size(1536), "1,5 Ko");
        assert_eq!(human_size(100 * 1024 * 1024), "100,0 Mo");
        assert_eq!(human_duration(4.2), "5 s");
        assert_eq!(human_duration(185.0), "3 min 05 s");
    }
}
