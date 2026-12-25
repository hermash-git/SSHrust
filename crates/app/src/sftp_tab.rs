//! Onglet SFTP : deux volets (local / distant) et un transfert à la fois (écran 7).
//! Sélection multiple (Ctrl+clic, Maj+clic) ; un transfert peut contenir des dossiers entiers.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use iced::widget::{
    Space, column, container, mouse_area, progress_bar, row, scrollable, text, text_input,
};
use iced::{Alignment, Background, Border, Element, Length, keyboard};
use sshrust_core::sftp::{list_local, remote_join, remote_parent};
use sshrust_core::{BatchProgress, BatchSummary, CancelFlag, Entry};
use tokio::sync::mpsc::UnboundedSender;

use crate::i18n::{self, Lang};
use crate::session::{Connection, SecretSlot, TabId};
use crate::sftp_session::{Direction, SftpCommand, SftpEvent};
use crate::theme::Theme;
use crate::ui::{self, Status};
use crate::{fonts, storage, t};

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
    /// Demander confirmation avant de remplacer `conflicts`, puis relancer le transfert.
    ConfirmOverwrite {
        direction: Direction,
        local_dir: PathBuf,
        remote_dir: String,
        names: Vec<String>,
        conflicts: Vec<String>,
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
    /// Noms sélectionnés, et point de départ d'une sélection par Maj+clic.
    pub selected: BTreeSet<String>,
    pub anchor: Option<String>,
    pub error: Option<String>,
}

impl Pane {
    /// Éléments sélectionnés, dans l'ordre affiché.
    pub fn selection(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.name))
            .collect()
    }

    fn names(&self) -> Vec<String> {
        self.selection().iter().map(|e| e.name.clone()).collect()
    }

    /// Clic sur `name` : seul (clic), ajouté ou retiré (Ctrl), plage depuis l'ancre (Maj).
    fn click(&mut self, name: String, modifiers: keyboard::Modifiers) {
        let position = |n: &str| self.entries.iter().position(|e| e.name == n);
        if modifiers.shift()
            && let Some(from) = self.anchor.as_deref().and_then(position)
            && let Some(to) = position(&name)
        {
            let (a, b) = (from.min(to), from.max(to));
            self.selected = self.entries[a..=b].iter().map(|e| e.name.clone()).collect();
            return;
        }
        if modifiers.command() {
            if !self.selected.remove(&name) {
                self.selected.insert(name.clone());
            }
        } else {
            self.selected = BTreeSet::from([name.clone()]);
        }
        self.anchor = Some(name);
    }

    fn set_entries(&mut self, path: String, entries: Vec<Entry>) {
        self.entries = entries;
        self.error = None;
        self.path = path.clone();
        self.path_input = path;
        self.selected.clear();
        self.anchor = None;
    }

    /// « 3 éléments · 12,0 Mo » (la taille des dossiers n'est connue qu'au transfert).
    fn selection_label(&self) -> String {
        let items = self.selection();
        let dirs = items.iter().filter(|e| e.is_dir()).count();
        let bytes: u64 = items.iter().filter(|e| !e.is_dir()).map(|e| e.size).sum();
        match items.as_slice() {
            [] => t!("sftp-nothing-selected"),
            [one] if one.is_dir() => t!("sftp-whole-folder", name = one.name.as_str()),
            [one] => format!("{} · {}", one.name, human_size(one.size)),
            many => t!(
                "sftp-selection",
                count = many.len(),
                folders = dirs,
                size = human_size(bytes)
            ),
        }
    }
}

/// Transfert en cours.
pub struct Transfer {
    pub direction: Direction,
    /// Nom de l'élément, ou « 3 éléments ».
    pub name: String,
    pub progress: BatchProgress,
    pub started: Instant,
    pub cancel: CancelFlag,
    /// Dossier de destination (affiché dans le panneau des transferts).
    pub destination: String,
}

/// Transfert terminé (panneau « Transferts »).
pub struct Finished {
    pub direction: Direction,
    pub name: String,
    pub destination: String,
    /// Bilan, ou erreur.
    pub result: Result<BatchSummary, String>,
}

/// Transferts terminés gardés à l'écran.
const HISTORY: usize = 4;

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
    /// Derniers transferts terminés, le plus récent d'abord.
    pub history: Vec<Finished>,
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
            history: Vec::new(),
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
    pub fn restart(&mut self, secret: SecretSlot) {
        self.secret = secret;
        self.state = SftpState::Connecting;
        self.commands = None;
        self.transfer = None;
    }

    pub fn close(&self) {
        self.send(SftpCommand::Close);
    }

    fn list_local(&mut self, path: String) {
        match list_local(Path::new(&path)) {
            Ok(entries) => self.local.set_entries(path, entries),
            Err(e) => {
                self.local.error = Some(crate::errors::core(&e));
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

    /// Lance le transfert de `names` entre les deux dossiers. Ce qui existe déjà à la
    /// destination est vérifié par la tâche (confirmation), sauf si `overwrite`.
    pub fn start_transfer(
        &mut self,
        direction: Direction,
        local_dir: PathBuf,
        remote_dir: String,
        names: Vec<String>,
        overwrite: bool,
    ) {
        if self.transfer.is_some() || names.is_empty() {
            return;
        }
        let name = match names.as_slice() {
            [one] => one.clone(),
            many => t!("sftp-items", count = many.len()),
        };
        let cancel = CancelFlag::default();
        let destination = match direction {
            Direction::Upload => remote_dir.clone(),
            Direction::Download => local_dir.display().to_string(),
        };
        self.transfer = Some(Transfer {
            direction,
            destination,
            name,
            progress: BatchProgress {
                done: 0,
                total: 0,
                index: 0,
                count: 0,
                current: String::new(),
            },
            started: Instant::now(),
            cancel: cancel.clone(),
        });
        self.last_result = None;
        self.send(SftpCommand::Transfer {
            direction,
            local_dir,
            remote_dir,
            names,
            overwrite,
            cancel,
        });
    }

    /// Transfère la sélection d'un volet vers l'autre.
    fn transfer_selection(&mut self, direction: Direction) {
        let names = match direction {
            Direction::Upload => self.local.names(),
            Direction::Download => self.remote.names(),
        };
        let (local_dir, remote_dir) = (PathBuf::from(&self.local.path), self.remote.path.clone());
        self.start_transfer(direction, local_dir, remote_dir, names, false);
    }

    /// `modifiers` : touches tenues pendant un clic (sélection multiple).
    pub fn update(&mut self, message: SftpMsg, modifiers: keyboard::Modifiers) -> SftpAction {
        match message {
            SftpMsg::Select(side, name) => self.pane(side).click(name, modifiers),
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
            SftpMsg::Upload => self.transfer_selection(Direction::Upload),
            SftpMsg::Download => self.transfer_selection(Direction::Download),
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
                Ok(entries) => self.remote.set_entries(path, entries),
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
            SftpEvent::NeedsOverwrite {
                direction,
                local_dir,
                remote_dir,
                names,
                conflicts,
            } => {
                self.transfer = None;
                return SftpAction::ConfirmOverwrite {
                    direction,
                    local_dir,
                    remote_dir,
                    names,
                    conflicts,
                };
            }
            SftpEvent::TransferDone(result) => {
                let transfer = self.transfer.take();
                let name = transfer.as_ref().map_or(String::new(), |t| t.name.clone());
                if let Some(t) = &transfer {
                    self.history.insert(
                        0,
                        Finished {
                            direction: t.direction,
                            name: name.clone(),
                            destination: t.destination.clone(),
                            result: result.clone(),
                        },
                    );
                    self.history.truncate(HISTORY);
                }
                self.last_result = Some(match result {
                    Ok(summary) => (
                        t!(
                            "sftp-transferred",
                            name = name.as_str(),
                            summary = summary_text(&summary)
                        ),
                        false,
                    ),
                    Err(error) => (
                        t!(
                            "sftp-transfer-error",
                            name = name.as_str(),
                            error = error.as_str()
                        ),
                        true,
                    ),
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

        let header = column![
            text(t!("page-sftp")).size(t.text.h1).color(c.text),
            text(t!("sftp-subtitle"))
                .size(t.text.md)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.5));

        let local_title: Element<'a, SftpMsg> = text(t!("sftp-this-computer"))
            .size(t.text.lg)
            .color(c.text)
            .into();
        let (status, detail) = match &self.state {
            SftpState::Connecting => (Status::Pending, t!("sftp-connecting")),
            SftpState::Ready => (
                Status::Ok,
                format!("SFTP · {}", self.connection.target.host),
            ),
            SftpState::Failed(_) => (Status::Error, t!("sftp-disconnected")),
            SftpState::Closed => (Status::Idle, t!("sftp-closed")),
        };
        let host_name = self.title.strip_prefix("SFTP · ").unwrap_or(&self.title);
        let remote_title: Element<'a, SftpMsg> = row![
            ui::status_dot(t, status),
            text(host_name).size(t.text.lg).color(c.text),
            text(detail).size(t.text.sm).color(c.text_subtle),
        ]
        .spacing(t.spacing.x(1.25))
        .align_y(Alignment::Center)
        .into();
        let panes = row![
            pane_view(t, local_title, &self.local, Side::Local, true),
            pane_view(t, remote_title, &self.remote, Side::Remote, connected),
        ]
        .spacing(t.spacing.x(2.0))
        .height(Length::Fill);

        let actions = row![
            row![
                ui::primary_button(
                    t,
                    t!("sftp-upload"),
                    (connected && !busy && !self.local.selected.is_empty())
                        .then_some(SftpMsg::Upload)
                ),
                ui::caption(t, self.local.selection_label()),
            ]
            .spacing(t.spacing.x(2.0))
            .align_y(Alignment::Center)
            .width(Length::Fill),
            row![
                ui::secondary_button(
                    t,
                    t!("sftp-download"),
                    (connected && !busy && !self.remote.selected.is_empty())
                        .then_some(SftpMsg::Download)
                ),
                ui::caption(t, self.remote.selection_label()),
            ]
            .spacing(t.spacing.x(2.0))
            .align_y(Alignment::Center)
            .width(Length::Fill),
        ]
        .spacing(t.spacing.x(2.0));

        container(
            column![header, panes, actions, self.transfers_panel(t)].spacing(t.spacing.x(2.5)),
        )
        .padding([t.spacing.x(3.0), t.spacing.x(4.0)])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| ui::surface(c.background, None))
        .into()
    }

    /// Panneau « Transferts » : transfert en cours (progression, débit, temps restant,
    /// Annuler) puis les derniers transferts terminés.
    fn transfers_panel<'a>(&'a self, t: &'a Theme) -> Element<'a, SftpMsg> {
        let c = t.colors;
        let done = self.history.iter().filter(|f| f.result.is_ok()).count();
        let failed = self.history.len() - done;
        let mut summary = Vec::new();
        if self.transfer.is_some() {
            summary.push(t!("sftp-in-progress"));
        }
        if done > 0 {
            summary.push(t!("sftp-done-count", count = done));
        }
        if failed > 0 {
            summary.push(t!("sftp-failed-count", count = failed));
        }
        let mut title = row![
            text(t!("sftp-transfers")).size(t.text.lg).color(c.text),
            ui::caption(t, summary.join(" · ")),
            Space::new().width(Length::Fill),
        ]
        .spacing(t.spacing.x(2.0))
        .align_y(Alignment::Center);
        if self.transfer.is_some() {
            title = title.push(ui::link_button(
                t,
                t!("common-cancel"),
                Some(SftpMsg::Cancel),
            ));
        }

        let mut rows = column![].spacing(t.spacing.x(2.0));
        if let Some(transfer) = &self.transfer {
            let BatchProgress {
                done,
                total,
                index,
                count,
                ref current,
            } = transfer.progress;
            let ratio = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            let elapsed = transfer.started.elapsed().as_secs_f64().max(0.001);
            let speed = done as f64 / elapsed;
            let eta = if speed > 0.0 && total > done {
                format!(
                    " · {}",
                    t!(
                        "sftp-remaining",
                        time = human_duration((total - done) as f64 / speed)
                    )
                )
            } else {
                String::new()
            };
            // Plusieurs fichiers : le fichier en cours suit le nom du lot.
            let name = if count > 1 {
                t!(
                    "sftp-current-file",
                    name = transfer.name.as_str(),
                    index = index,
                    count = count,
                    current = current.as_str()
                )
            } else {
                transfer.name.clone()
            };
            rows = rows.push(transfer_row(
                t,
                transfer.direction,
                name,
                &transfer.destination,
                ratio,
                c.primary,
                t!(
                    "sftp-progress",
                    percent = format!("{:.0}", ratio * 100.0),
                    speed = human_size(speed as u64),
                    eta = eta
                ),
                c.text_muted,
            ));
        }
        for finished in &self.history {
            let (ratio, bar, label, color) = match &finished.result {
                Ok(summary) => (
                    1.0,
                    c.success,
                    t!("sftp-finished", summary = summary_text(summary)),
                    c.success,
                ),
                Err(error) => (0.0, c.error, error.clone(), c.error),
            };
            rows = rows.push(transfer_row(
                t,
                finished.direction,
                finished.name.clone(),
                &finished.destination,
                ratio,
                bar,
                label,
                color,
            ));
        }
        if self.transfer.is_none() && self.history.is_empty() {
            rows = rows.push(ui::caption(t, t!("sftp-no-transfer")));
        }
        let rows = container(rows).padding(iced::Padding {
            right: t.spacing.x(2.0),
            ..iced::Padding::ZERO
        });
        container(column![title, scrollable(rows)].spacing(t.spacing.x(2.0)))
            .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
            .width(Length::Fill)
            .height(TRANSFERS_HEIGHT)
            .style(move |_| ui::card(t))
            .into()
    }
}

/// Hauteur fixe du panneau des transferts (les volets prennent le reste).
const TRANSFERS_HEIGHT: f32 = 220.0;

/// Une ligne du panneau des transferts : nom → destination, barre, état.
#[allow(clippy::too_many_arguments)]
fn transfer_row<'a>(
    t: &'a Theme,
    direction: Direction,
    name: String,
    destination: &'a str,
    ratio: f32,
    bar: iced::Color,
    label: String,
    label_color: iced::Color,
) -> Element<'a, SftpMsg> {
    let c = t.colors;
    let arrow = match direction {
        Direction::Upload => "→",
        Direction::Download => "←",
    };
    column![
        row![
            text(name).size(t.text.base).color(c.text),
            text(arrow).size(t.text.base).color(c.text_muted),
            text(destination).size(t.text.base).color(c.text_muted),
        ]
        .spacing(t.spacing.x(1.0)),
        row![
            container(progress_bar(0.0..=1.0, ratio).girth(6).style(move |_| {
                progress_bar::Style {
                    background: Background::Color(c.surface_2),
                    bar: Background::Color(bar),
                    border: Border {
                        radius: 3.0.into(),
                        ..Border::default()
                    },
                }
            }))
            .width(Length::FillPortion(3)),
            text(label)
                .size(t.text.sm)
                .color(label_color)
                .width(Length::FillPortion(1)),
        ]
        .spacing(t.spacing.x(2.5))
        .align_y(Alignment::Center),
    ]
    .spacing(t.spacing.x(1.0))
    .into()
}

fn pane_view<'a>(
    t: &'a Theme,
    title: Element<'a, SftpMsg>,
    pane: &'a Pane,
    side: Side,
    enabled: bool,
) -> Element<'a, SftpMsg> {
    let c = t.colors;
    let header = row![
        title,
        Space::new().width(Length::Fill),
        ui::ghost_button(
            t,
            t!("sftp-parent"),
            enabled.then_some(SftpMsg::Parent(side))
        ),
        ui::ghost_button(
            t,
            t!("sftp-refresh"),
            enabled.then_some(SftpMsg::Refresh(side))
        ),
    ]
    .spacing(t.spacing.x(0.5))
    .align_y(Alignment::Center);
    let path = text_input(&t!("sftp-path"), &pane.path_input)
        .on_input(move |v| SftpMsg::PathInput(side, v))
        .on_submit_maybe(enabled.then_some(SftpMsg::PathSubmit(side)))
        .font(fonts::MONO)
        .size(t.text.sm)
        .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
        .style(move |_, status| text_input::Style {
            background: Background::Color(c.background),
            border: Border {
                color: match status {
                    _ if pane.error.is_some() => c.error,
                    text_input::Status::Focused { .. } => c.primary,
                    _ => c.border,
                },
                width: 1.0,
                radius: t.radius.md.into(),
            },
            icon: c.text_muted,
            placeholder: c.text_subtle,
            value: c.text,
            selection: c.primary_tint,
        });

    let column_header = |label: String| text(label).size(t.text.xs).color(c.text_subtle);
    let headers = row![
        column_header(t!("sftp-col-name")).width(Length::Fill),
        column_header(t!("sftp-col-size")).width(SIZE_WIDTH),
        column_header(t!("sftp-col-modified")).width(DATE_WIDTH),
        column_header(t!("sftp-col-permissions")).width(MODE_WIDTH),
    ]
    .spacing(t.spacing.x(1.0))
    .padding([0.0, t.spacing.x(1.25)]);

    let mut list = column![].spacing(2);
    if let Some(error) = &pane.error {
        list = list.push(text(error.as_str()).size(t.text.sm).color(c.error));
    }
    for entry in &pane.entries {
        let selected = pane.selected.contains(&entry.name);
        let radius = t.radius.sm;
        let (name, size, name_color) = if entry.is_dir() {
            (format!("{}/", entry.name), "—".to_owned(), c.accent)
        } else {
            (
                entry.name.clone(),
                human_size(entry.size),
                if selected { c.primary } else { c.text },
            )
        };
        let date = entry
            .modified
            .map(|m| storage::relative_time(storage::now_secs(), m))
            .unwrap_or_default();
        let mode = entry
            .permissions
            .map(sshrust_core::sftp::permissions_string)
            .unwrap_or_default();
        // Fichier lisible ou modifiable par tous : droits en couleur d'alerte.
        let mode_color = match entry.permissions {
            Some(p) if !entry.is_dir() && p & 0o002 != 0 => c.warning,
            _ => c.text_subtle,
        };
        list = list.push(
            mouse_area(
                container(
                    row![
                        text(name)
                            .size(t.text.md)
                            .color(name_color)
                            .width(Length::Fill),
                        text(size)
                            .size(t.text.sm)
                            .color(c.text_muted)
                            .width(SIZE_WIDTH),
                        text(date)
                            .size(t.text.sm)
                            .color(c.text_muted)
                            .width(DATE_WIDTH),
                        text(mode)
                            .size(t.text.xs)
                            .font(fonts::MONO)
                            .color(mode_color)
                            .width(MODE_WIDTH),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .align_y(Alignment::Center),
                )
                .padding([t.spacing.x(0.875), t.spacing.x(1.25)])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: selected.then_some(Background::Color(c.primary_tint)),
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

    container(
        column![header, path, headers, scrollable(list).height(Length::Fill)]
            .spacing(t.spacing.x(1.5)),
    )
    .padding([t.spacing.x(2.0), t.spacing.x(2.0)])
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| ui::card(t))
    .into()
}

/// Largeurs des colonnes TAILLE, MODIFIÉ et DROITS.
const SIZE_WIDTH: f32 = 72.0;
const DATE_WIDTH: f32 = 96.0;
const MODE_WIDTH: f32 = 84.0;

/// « 12,3 Mo », « 512 o » en français ; « 12.3 MB », « 512 B » en anglais.
pub fn human_size(bytes: u64) -> String {
    let units: [&str; 5] = match i18n::current() {
        Lang::Fr => ["o", "Ko", "Mo", "Go", "To"],
        Lang::En => ["B", "KB", "MB", "GB", "TB"],
    };
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", units[0])
    } else {
        format!("{} {}", i18n::decimal(value as f32, 1), units[unit])
    }
}

/// « 12,0 Mo », « 3 fichiers · 12,0 Mo · 1 ignoré ».
fn summary_text(summary: &BatchSummary) -> String {
    let mut parts = Vec::new();
    if summary.files != 1 || summary.dirs > 0 {
        parts.push(t!("sftp-file-count", count = summary.files));
    }
    parts.push(human_size(summary.bytes));
    if summary.skipped > 0 {
        parts.push(t!("sftp-skipped-count", count = summary.skipped));
    }
    parts.join(" · ")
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
            jumps: Vec::new(),
            log: None,
            protocol: sshrust_core::Protocol::Ssh,
            serial: None,
            exec: None,
            local: None,
        };
        SftpTab::new(1, "SFTP".into(), connection, SecretSlot::default(), home)
    }

    fn file(name: &str) -> Entry {
        Entry {
            name: name.into(),
            kind: EntryKind::File,
            size: 10,
            modified: None,
            permissions: None,
        }
    }

    const NONE: keyboard::Modifiers = keyboard::Modifiers::empty();

    fn summary(files: usize, bytes: u64) -> BatchSummary {
        BatchSummary {
            files,
            bytes,
            ..BatchSummary::default()
        }
    }

    #[test]
    fn local_pane_starts_at_home_and_navigates() {
        let home = temp_home();
        let mut t = tab(&home);
        assert_eq!(t.local.path, home.display().to_string());
        assert_eq!(t.local.entries[0].name, "dossier", "dossiers d'abord");
        t.update(SftpMsg::Open(Side::Local, "dossier".into()), NONE);
        assert!(t.local.path.ends_with("dossier"));
        t.update(SftpMsg::Parent(Side::Local), NONE);
        assert_eq!(t.local.path, home.display().to_string());
    }

    #[test]
    fn ctrl_and_shift_select_several_items() {
        let home = temp_home();
        let mut t = tab(&home);
        let names = ["a", "b", "c", "d"];
        t.on_event(SftpEvent::Listing {
            path: "/srv".into(),
            result: Ok(names.iter().map(|n| file(n)).collect()),
        });
        let click = |t: &mut SftpTab, name: &str, m| {
            t.update(SftpMsg::Select(Side::Remote, name.into()), m);
            t.remote.names()
        };
        assert_eq!(click(&mut t, "b", NONE), ["b"]);
        assert_eq!(click(&mut t, "d", keyboard::Modifiers::COMMAND), ["b", "d"]);
        assert_eq!(click(&mut t, "b", keyboard::Modifiers::COMMAND), ["d"]);
        // Maj+clic : plage depuis le dernier clic (« b »), dans l'ordre affiché.
        assert_eq!(click(&mut t, "a", keyboard::Modifiers::SHIFT), ["a", "b"]);
        assert_eq!(click(&mut t, "c", NONE), ["c"]);
        assert_eq!(t.remote.selection_label(), "c · 10 o");
        click(&mut t, "d", keyboard::Modifiers::SHIFT);
        assert_eq!(t.remote.selection_label(), "2 éléments · 20 o");
        // Une nouvelle liste efface la sélection.
        t.on_event(SftpEvent::Listing {
            path: "/srv".into(),
            result: Ok(vec![file("a")]),
        });
        assert!(t.remote.selected.is_empty());
    }

    #[test]
    fn a_selection_with_folders_is_sent_as_one_transfer() {
        let home = temp_home();
        let mut t = tab(&home);
        // Le dossier et le fichier locaux sont choisis ensemble.
        t.update(SftpMsg::Select(Side::Local, "dossier".into()), NONE);
        t.update(
            SftpMsg::Select(Side::Local, "local.txt".into()),
            keyboard::Modifiers::COMMAND,
        );
        assert_eq!(t.local.selection_label(), "2 éléments dont 1 dossier · 3 o");
        t.remote.path = "/srv".into();
        t.update(SftpMsg::Upload, NONE);
        let transfer = t.transfer.as_ref().expect("transfert lancé");
        assert_eq!(transfer.name, "2 éléments");
        assert_eq!(transfer.destination, "/srv");
        // Un seul transfert à la fois.
        t.start_transfer(
            Direction::Download,
            home.clone(),
            "/srv".into(),
            vec!["x".into()],
            false,
        );
        assert_eq!(
            t.transfer.as_ref().map(|x| x.direction),
            Some(Direction::Upload)
        );
        // La tâche signale des éléments existants : confirmation, transfert arrêté.
        let action = t.on_event(SftpEvent::NeedsOverwrite {
            direction: Direction::Upload,
            local_dir: home.clone(),
            remote_dir: "/srv".into(),
            names: vec!["dossier".into(), "local.txt".into()],
            conflicts: vec!["dossier".into()],
        });
        assert!(matches!(
            action,
            SftpAction::ConfirmOverwrite { ref conflicts, .. } if conflicts == &["dossier"]
        ));
        assert!(t.transfer.is_none());
    }

    #[test]
    fn transfer_end_reports_result_and_failures_disconnect() {
        let home = temp_home();
        let mut t = tab(&home);
        t.start_transfer(
            Direction::Upload,
            home.clone(),
            "/tmp".into(),
            vec!["local.txt".into()],
            false,
        );
        t.on_event(SftpEvent::Progress(BatchProgress {
            done: 1,
            total: 3,
            index: 1,
            count: 1,
            current: "local.txt".into(),
        }));
        assert_eq!(t.transfer.as_ref().unwrap().progress.done, 1);
        t.on_event(SftpEvent::TransferDone(Err("transfert annulé".into())));
        assert!(t.transfer.is_none());
        assert_eq!(
            t.last_result,
            Some(("« local.txt » : transfert annulé".into(), true))
        );
        // Historique du panneau « Transferts » : destination = dossier distant.
        assert_eq!(t.history.len(), 1);
        assert_eq!(t.history[0].destination, "/tmp");
        assert_eq!(t.history[0].result, Err("transfert annulé".into()));
        t.on_event(SftpEvent::Failed {
            message: "réseau".into(),
            retryable: true,
        });
        assert_eq!(t.state, SftpState::Failed("réseau".into()));
        assert_eq!(t.status(), Status::Error);
    }

    #[test]
    fn summaries_name_files_and_skipped_items() {
        assert_eq!(summary_text(&summary(1, 2048)), "2,0 Ko");
        assert_eq!(
            summary_text(&BatchSummary {
                files: 3,
                dirs: 1,
                bytes: 512,
                skipped: 2,
            }),
            "3 fichiers · 512 o · 2 ignorés"
        );
        assert_eq!(summary_text(&summary(0, 0)), "0 fichier · 0 o");
    }

    #[test]
    fn sizes_and_durations_are_human() {
        assert_eq!(human_size(512), "512 o");
        assert_eq!(human_size(1536), "1,5 Ko");
        assert_eq!(human_size(100 * 1024 * 1024), "100,0 Mo");
        assert_eq!(human_duration(4.2), "5 s");
        assert_eq!(human_duration(185.0), "3 min 05 s");
        // Unités et séparateur décimal suivent la langue.
        i18n::set(Lang::En);
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(summary_text(&summary(0, 0)), "0 files · 0 B");
        i18n::set(Lang::Fr);
    }
}
