//! Un onglet de session : moteur de terminal, état de la connexion, saisie.

use std::time::{Duration, Instant};

use iced::keyboard::{Key, Location, Modifiers, key::Named};
use sshrust_terminal::{
    Engine, Palette, Screen, TerminalEvent, encode_key, encode_paste, key_for_terminal,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::session::{Command, Connection, SecretSlot, SessionEvent, TabId};
use crate::ui::Status;

/// État de la connexion d'un onglet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabState {
    Connecting,
    Connected {
        since: Instant,
    },
    /// Fin normale (`exit`) : code de sortie éventuel.
    Exited(Option<u32>),
    /// Connexion perdue sans que l'utilisateur l'ait demandé (keepalive, réseau, serveur).
    Lost(String),
    /// Échec de connexion (authentification, réseau, clé d'hôte…).
    Failed(String),
}

/// Ce que l'application doit faire après une touche (le presse-papiers passe par des `Task`).
#[derive(Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    Handled,
    Copy(String),
    Paste,
}

pub struct Tab {
    pub id: TabId,
    /// Nom de l'hôte, affiché dans l'onglet.
    pub title: String,
    pub connection: Connection,
    /// Secret de la session, lu (et vidé) par la tâche à la connexion.
    pub secret: SecretSlot,
    pub engine: Engine,
    pub screen: Screen,
    pub state: TabState,
    commands: Option<UnboundedSender<Command>>,
}

impl Tab {
    pub fn new(
        id: TabId,
        title: String,
        connection: Connection,
        secret: SecretSlot,
        grid: (usize, usize),
        palette: Palette,
    ) -> Self {
        let engine = Engine::new(grid.0, grid.1, palette);
        let screen = engine.snapshot();
        Self {
            id,
            title,
            connection,
            secret,
            engine,
            screen,
            state: TabState::Connecting,
            commands: None,
        }
    }

    pub fn status(&self) -> Status {
        match self.state {
            TabState::Connecting => Status::Pending,
            TabState::Connected { .. } => Status::Ok,
            TabState::Exited(_) => Status::Idle,
            TabState::Lost(_) | TabState::Failed(_) => Status::Error,
        }
    }

    /// Vrai si la session est connectée.
    pub fn is_connected(&self) -> bool {
        matches!(self.state, TabState::Connected { .. })
    }

    /// Durée de la session connectée.
    pub fn uptime(&self) -> Option<Duration> {
        match self.state {
            TabState::Connected { since } => Some(since.elapsed()),
            _ => None,
        }
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            // La tâche peut être terminée : on ignore l'erreur.
            let _ = commands.send(command);
        }
    }

    fn refresh(&mut self) {
        self.screen = self.engine.snapshot();
    }

    /// Message local affiché dans le terminal (fermeture, erreur).
    fn notice(&mut self, text: &str) {
        self.engine
            .feed(format!("\r\n\x1b[0m[{text}]\r\n").as_bytes());
        self.refresh();
    }

    pub fn on_session(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Ready(commands) => {
                self.commands = Some(commands);
                self.state = TabState::Connected {
                    since: Instant::now(),
                };
                let (cols, rows) = self.engine.size();
                self.send(Command::Resize(cols as u32, rows as u32));
            }
            SessionEvent::Output(bytes) => {
                self.engine.feed(&bytes);
                let replies = self.engine.take_replies();
                if !replies.is_empty() {
                    self.send(Command::Write(replies));
                }
                self.refresh();
            }
            SessionEvent::Closed(code, reason) => {
                self.commands = None;
                if reason.is_unexpected() {
                    let why = reason.describe();
                    self.notice(&why);
                    self.state = TabState::Lost(why);
                } else {
                    self.notice(&format!("session terminée, code de sortie : {code:?}"));
                    self.state = TabState::Exited(code);
                }
            }
            SessionEvent::Failed(error) => {
                self.notice(&format!("erreur : {error}"));
                self.state = TabState::Failed(error);
                self.commands = None;
            }
        }
    }

    pub fn resize(&mut self, (cols, rows): (usize, usize)) {
        if (cols, rows) != self.engine.size() {
            self.engine.resize(cols, rows);
            self.refresh();
            self.send(Command::Resize(cols as u32, rows as u32));
        }
    }

    /// Demande la fermeture propre de la connexion (avant de retirer l'onglet).
    pub fn close(&self) {
        self.send(Command::Close);
    }

    pub fn key(
        &mut self,
        key: &Key,
        modified_key: &Key,
        location: Location,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> KeyOutcome {
        let mode = self.engine.input_mode();
        let is = |c: &str| matches!(key, Key::Character(k) if k.eq_ignore_ascii_case(c));
        let ctrl_shift = modifiers.control() && modifiers.shift();

        // Raccourcis interceptés AVANT l'encodage.
        if ctrl_shift && is("c") {
            return self
                .engine
                .selection_text()
                .map_or(KeyOutcome::Handled, KeyOutcome::Copy);
        }
        if (ctrl_shift && is("v")) || (modifiers.shift() && *key == Key::Named(Named::Insert)) {
            return KeyOutcome::Paste;
        }
        // Dans l'écran alternatif (vim, less…), Maj+PageHaut/Bas reste au programme.
        if modifiers.shift() && !mode.alt_screen {
            let page = self.engine.size().1 as i32;
            match key {
                Key::Named(Named::PageUp) => return self.scroll(page),
                Key::Named(Named::PageDown) => return self.scroll(-page),
                _ => {}
            }
        }

        let key = key_for_terminal(key, modified_key, location);
        if let Some(bytes) = encode_key(key, modifiers, text, mode) {
            self.engine.scroll_to_bottom();
            self.refresh();
            self.send(Command::Write(bytes));
        }
        KeyOutcome::Handled
    }

    fn scroll(&mut self, lines: i32) -> KeyOutcome {
        self.engine.scroll(lines);
        self.refresh();
        KeyOutcome::Handled
    }

    pub fn paste(&mut self, text: &str) {
        let bytes = encode_paste(text, self.engine.input_mode().bracketed_paste);
        self.engine.scroll_to_bottom();
        self.refresh();
        self.send(Command::Write(bytes));
    }

    pub fn terminal_event(&mut self, event: TerminalEvent) {
        match event {
            TerminalEvent::SelectionStart {
                row,
                col,
                right_half,
                kind,
            } => {
                self.engine.start_selection(row, col, right_half, kind);
                self.refresh();
            }
            TerminalEvent::SelectionUpdate {
                row,
                col,
                right_half,
            } => {
                self.engine.update_selection(row, col, right_half);
                self.refresh();
            }
            TerminalEvent::SelectionEnd => {}
            TerminalEvent::Scroll(lines) => {
                let mode = self.engine.input_mode();
                if mode.alt_screen {
                    // Pas d'historique dans l'écran alternatif : la molette envoie des flèches.
                    let arrow = if lines > 0 {
                        Named::ArrowUp
                    } else {
                        Named::ArrowDown
                    };
                    if let Some(bytes) =
                        encode_key(&Key::Named(arrow), Modifiers::empty(), None, mode)
                    {
                        self.send(Command::Write(bytes.repeat(lines.unsigned_abs() as usize)));
                    }
                } else {
                    self.scroll(lines);
                }
            }
        }
    }
}
