//! Un onglet de session : moteur de terminal, état de la connexion, saisie.

use std::time::{Duration, Instant};

use iced::keyboard::{Key, Location, Modifiers, key::Named};
use sshrust_core::Zeroizing;
use sshrust_terminal::{
    Engine, MouseAction, Palette, Screen, SearchStatus, TerminalEvent, encode_key, encode_mouse,
    encode_paste, key_for_terminal,
};
use tokio::sync::mpsc::UnboundedSender;

use crate::logon::{self, LogonRun};
use crate::session::{Command, Connection, SecretSlot, SessionEvent, TabId};

/// Durée d'une image à 60 Hz.
const FRAME: Duration = Duration::from_millis(16);
use crate::t;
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
    /// Touche tapée dans la session (octets envoyés) : à répéter dans les autres volets
    /// quand la saisie partagée est active.
    Typed,
    Copy(String),
    Paste,
}

/// Délai avant l'essai automatique n° `attempt` (1, 2, 3), `None` au-delà : 2 s, 5 s, 10 s.
pub fn retry_delay(attempt: u8) -> Option<Duration> {
    match attempt {
        1 => Some(Duration::from_secs(2)),
        2 => Some(Duration::from_secs(5)),
        3 => Some(Duration::from_secs(10)),
        _ => None,
    }
}

/// Prochain essai automatique de reconnexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// Numéro de l'essai (1 à 3).
    pub attempt: u8,
    pub at: Instant,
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
    /// Algorithmes négociés de la connexion en cours.
    pub algorithms: Option<sshrust_core::Algorithms>,
    /// Essai automatique programmé (connexion perdue).
    pub retry: Option<Retry>,
    /// Essais automatiques déjà faits depuis la dernière connexion réussie.
    attempts: u8,
    /// La connexion en cours est une reconnexion (messages adaptés).
    reconnecting: bool,
    /// Onglet de démonstration (mode capture) : aucune connexion n'est lancée.
    pub demo: bool,
    /// Sortie reçue pas encore copiée dans `screen` (flot rapide : une copie par image).
    stale: bool,
    last_refresh: Instant,
    /// Barre de recherche ouverte (Ctrl+Maj+F) : texte cherché et compteur.
    pub search: Option<SearchBar>,
    /// Fichier du journal de session, une fois ouvert.
    pub log: Option<std::path::PathBuf>,
    /// Actions à la connexion en cours (étape 23).
    pub logon: Option<LogonRun>,
    /// Action dont le texte est apparu et qui attend son secret (lu par l'application).
    secret_request: Option<u64>,
    /// Ligne du curseur au dernier rafraîchissement, et ligne dont la proposition de mot de
    /// passe a été écartée (étape 25).
    prompt_line: Option<String>,
    prompt_dismissed: Option<String>,
}

/// Barre de recherche d'un onglet. Le compteur est mis à jour à chaque action de recherche
/// (pas à chaque octet reçu : lister 10 000 lignes coûte quelques dizaines de ms).
#[derive(Debug, Clone, Default)]
pub struct SearchBar {
    pub text: String,
    pub status: SearchStatus,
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
            algorithms: None,
            log: None,
            logon: None,
            secret_request: None,
            prompt_line: None,
            prompt_dismissed: None,
            retry: None,
            attempts: 0,
            reconnecting: false,
            demo: false,
            search: None,
            stale: false,
            last_refresh: Instant::now(),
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

    /// Affiche des octets comme s'ils venaient du serveur (démonstration).
    pub fn show(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes);
        self.refresh();
    }

    /// Nouvelle palette (changement de thème) : l'écran est recalculé avec ses couleurs.
    pub fn set_palette(&mut self, palette: Palette) {
        self.engine.set_palette(palette);
        self.refresh();
    }

    /// Règles de surlignage (hôte, globales, préréglages), dans l'ordre de priorité.
    pub fn set_highlights(&mut self, rules: &[sshrust_terminal::Highlight]) {
        self.engine.set_highlights(rules);
        self.refresh();
    }

    /// Forme du curseur par défaut (réglages).
    pub fn set_cursor(&mut self, shape: sshrust_terminal::CursorShape) {
        self.engine.set_default_cursor(shape);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.screen = self.engine.snapshot();
        self.stale = false;
        self.last_refresh = Instant::now();
        // Ligne où le serveur attend la saisie (invite de mot de passe éventuelle).
        self.prompt_line = crate::passwords::cursor_line(&self.screen);
        if self.prompt_line.is_none() {
            self.prompt_dismissed = None;
        }
    }

    /// Sortie du serveur : copie de l'écran tout de suite (écho d'une frappe), sauf si la
    /// précédente date de moins d'une image. Pendant un flot, l'app recopie alors l'écran
    /// à chaque image (`refresh_if_stale`) : le surlignage, recalculé à chaque copie, n'est
    /// pas payé pour chaque paquet reçu.
    fn output_refresh(&mut self) {
        if self.last_refresh.elapsed() >= FRAME {
            self.refresh();
        } else {
            self.stale = true;
        }
    }

    /// Des octets reçus attendent d'être affichés.
    pub fn is_stale(&self) -> bool {
        self.stale
    }

    pub fn refresh_if_stale(&mut self) {
        if self.stale {
            self.refresh();
        }
    }

    /// Message local affiché dans le terminal (fermeture, erreur).
    fn notice(&mut self, text: &str) {
        self.engine
            .feed(format!("\r\n\x1b[0m[{text}]\r\n").as_bytes());
        self.refresh();
    }

    pub fn on_session(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Ready(commands, algorithms) => {
                self.algorithms = algorithms;
                if self.reconnecting {
                    self.notice(&t!("tab-reconnected"));
                }
                self.reconnecting = false;
                self.attempts = 0;
                self.retry = None;
                self.commands = Some(commands);
                self.state = TabState::Connected {
                    since: Instant::now(),
                };
                let (cols, rows) = self.engine.size();
                self.send(Command::Resize(cols as u32, rows as u32));
            }
            SessionEvent::Output(bytes) => {
                self.engine.feed(&bytes);
                // Une nouvelle ligne : une invite qui suit (même texte, après « Sorry, try
                // again. ») sera proposée de nouveau.
                if bytes.contains(&b'\n') {
                    self.prompt_dismissed = None;
                }
                let replies = self.engine.take_replies();
                if !replies.is_empty() {
                    self.send(Command::Write(replies));
                }
                self.output_refresh();
                let event = self
                    .logon
                    .as_mut()
                    .and_then(|run| run.feed(&bytes, Instant::now()));
                if let Some(event) = event {
                    self.logon_event(event);
                }
            }
            SessionEvent::Log(Ok(path)) => self.log = Some(path),
            SessionEvent::Log(Err(why)) => {
                self.log = None;
                self.notice(&t!("log-failed", error = why.as_str()));
            }
            SessionEvent::Closed(code, reason) => {
                self.commands = None;
                self.logon = None;
                self.secret_request = None;
                if reason.is_unexpected() {
                    let why = crate::errors::close(&reason);
                    self.notice(&why);
                    self.state = TabState::Lost(why);
                } else {
                    self.notice(&t!("tab-exited", code = format!("{code:?}")));
                    self.state = TabState::Exited(code);
                }
            }
            SessionEvent::Failed { message, .. } => {
                self.logon = None;
                self.secret_request = None;
                self.notice(&t!("tab-error", error = message.as_str()));
                self.state = TabState::Failed(message);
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

    /// Vrai si une reconnexion automatique est pertinente après cet événement : connexion
    /// perdue, ou échec passager d'une reconnexion déjà en cours. Jamais après un `exit`.
    pub fn wants_auto_reconnect(&self, event: &SessionEvent) -> bool {
        // Telnet et série : jamais (décision de l'étape 24 ; reconnexion manuelle seulement).
        if !self.connection.is_ssh() {
            return false;
        }
        match event {
            SessionEvent::Closed(_, reason) => reason.is_unexpected(),
            SessionEvent::Failed { retryable, .. } => *retryable && self.reconnecting,
            _ => false,
        }
    }

    /// Programme l'essai automatique suivant ; `false` si les 3 essais sont épuisés.
    pub fn schedule_retry(&mut self, now: Instant) -> bool {
        let attempt = self.attempts + 1;
        match retry_delay(attempt) {
            Some(delay) => {
                self.retry = Some(Retry {
                    attempt,
                    at: now + delay,
                });
                true
            }
            None => {
                self.retry = None;
                false
            }
        }
    }

    /// Relance la session dans le même onglet (le terminal garde son contenu).
    /// `automatic` : compte comme un essai automatique.
    pub fn restart(&mut self, secret: SecretSlot, automatic: bool) {
        if automatic {
            self.attempts += 1;
        } else {
            self.attempts = 0;
        }
        self.retry = None;
        self.reconnecting = true;
        self.commands = None;
        self.logon = None;
        self.secret_request = None;
        self.state = TabState::Connecting;
        // Nouvel emplacement de secret = nouvelle identité d'abonnement : iced lance une
        // nouvelle tâche de session.
        self.secret = secret;
        self.engine
            .feed(format!("\r\n\x1b[0m── {} ──\r\n", t!("tab-reconnecting")).as_bytes());
        self.refresh();
    }

    /// Lance les actions à la connexion (session qui vient de s'ouvrir).
    pub fn start_logon(&mut self, actions: Vec<sshrust_core::LogonAction>) {
        self.secret_request = None;
        self.logon = LogonRun::new(actions, Instant::now());
    }

    fn logon_event(&mut self, event: logon::Event) {
        match event {
            logon::Event::Send { bytes, last } => {
                self.send(Command::Write(bytes));
                if last {
                    self.logon = None;
                }
            }
            logon::Event::NeedSecret { action } => self.secret_request = Some(action),
            logon::Event::TimedOut {
                index,
                expect,
                secs,
            } => self.stop_logon(&t!(
                "logon-timed-out",
                index = index,
                expect = expect.as_str(),
                secs = secs
            )),
            logon::Event::Invalid { index, error } => {
                self.stop_logon(&t!("logon-invalid", index = index, error = error.as_str()))
            }
        }
    }

    /// Délai des actions dépassé ?
    pub fn logon_tick(&mut self, now: Instant) {
        if let Some(event) = self.logon.as_ref().and_then(|run| run.tick(now)) {
            self.logon_event(event);
        }
    }

    /// Arrête les actions, avec un message dans le terminal.
    pub fn stop_logon(&mut self, why: &str) {
        if self.logon.take().is_some() {
            self.secret_request = None;
            self.notice(why);
        }
    }

    /// Action qui attend son secret (une seule fois par demande).
    pub fn take_secret_request(&mut self) -> Option<u64> {
        self.secret_request.take()
    }

    /// Envoie le secret de l'action qui l'attend, à cette session seulement.
    pub fn logon_secret(&mut self, secret: &str) {
        let Some(run) = self.logon.as_mut().filter(|run| run.waiting_secret()) else {
            return;
        };
        let (bytes, last) = run.secret(secret, Instant::now());
        self.send(Command::WriteSecret(Zeroizing::new(bytes.to_vec())));
        if last {
            self.logon = None;
        }
    }

    /// Tape un mot de passe à la demande (étape 25) dans CETTE session seulement : jamais par
    /// la saisie partagée des volets. La proposition de la ligne en cours est close.
    pub fn send_password(&mut self, secret: &str, enter: bool) {
        self.engine.scroll_to_bottom();
        self.refresh();
        self.prompt_dismissed = self.prompt_line.clone();
        self.send(Command::WriteSecret(crate::passwords::encode(
            secret, enter,
        )));
    }

    /// Ligne d'invite à proposer : celle du curseur, sauf si l'utilisateur l'a écartée (ou
    /// y a déjà envoyé un mot de passe). Seulement pour une session connectée.
    pub fn password_prompt(&self) -> Option<&str> {
        self.prompt_line
            .as_deref()
            .filter(|line| self.prompt_dismissed.as_deref() != Some(*line))
            .filter(|_| self.is_connected())
    }

    /// Écarte la proposition pour la ligne en cours.
    pub fn dismiss_password_prompt(&mut self) {
        self.prompt_dismissed = self.prompt_line.clone();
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

        if self.type_key(key, modified_key, location, modifiers, text) {
            KeyOutcome::Typed
        } else {
            KeyOutcome::Handled
        }
    }

    /// Tape une touche dans la session, encodée selon le mode de CE terminal (curseur
    /// applicatif de vim, etc.) ; sans aucun raccourci. `true` si des octets sont partis.
    pub fn type_key(
        &mut self,
        key: &Key,
        modified_key: &Key,
        location: Location,
        modifiers: Modifiers,
        text: Option<&str>,
    ) -> bool {
        let key = key_for_terminal(key, modified_key, location);
        let Some(bytes) = encode_key(key, modifiers, text, self.engine.input_mode()) else {
            return false;
        };
        self.engine.scroll_to_bottom();
        self.refresh();
        self.send(Command::Write(bytes));
        true
    }

    /// Ouvre la barre de recherche (ou la garde ouverte avec son texte).
    pub fn open_search(&mut self) {
        if self.search.is_none() {
            self.search = Some(SearchBar::default());
        }
    }

    /// Nouveau texte cherché : la correspondance la plus récente devient la courante.
    pub fn set_search_text(&mut self, text: String) {
        let status = self.engine.search(&text);
        self.search = Some(SearchBar { text, status });
        self.refresh();
    }

    /// Correspondance suivante : `older` = vers le haut (plus ancienne).
    pub fn search_step(&mut self, older: bool) {
        if let Some(bar) = self.search.as_mut() {
            bar.status = self.engine.search_step(older);
            self.refresh();
        }
    }

    /// Ferme la recherche et revient en bas (là où le shell écrit).
    pub fn close_search(&mut self) {
        if self.search.take().is_some() {
            self.engine.clear_search();
            self.engine.scroll_to_bottom();
            self.refresh();
        }
    }

    fn scroll(&mut self, lines: i32) -> KeyOutcome {
        self.engine.scroll(lines);
        self.refresh();
        KeyOutcome::Handled
    }

    /// Tape un snippet dans la session (`encode_snippet` : sans séquence de contrôle).
    pub fn send_snippet(&mut self, command: &str, run: bool) {
        self.engine.scroll_to_bottom();
        self.refresh();
        self.send(Command::Write(sshrust_terminal::encode_snippet(
            command, run,
        )));
    }

    pub fn paste(&mut self, text: &str) {
        let bytes = encode_paste(text, self.engine.input_mode().bracketed_paste);
        self.engine.scroll_to_bottom();
        self.refresh();
        self.send(Command::Write(bytes));
    }

    /// Applique un événement du widget. Renvoie le lien à ouvrir (Ctrl+clic), déjà filtré
    /// par `is_openable` : seulement `http(s)://` et `mailto:`.
    pub fn terminal_event(&mut self, event: TerminalEvent) -> Option<String> {
        match event {
            TerminalEvent::LinkHover { row, col } => {
                let before = self.engine.hovered_link().map(str::to_owned);
                if self.engine.hover_link(row, col).map(str::to_owned) != before {
                    self.refresh();
                }
            }
            TerminalEvent::LinkLeave => {
                if self.engine.hovered_link().is_some() {
                    self.engine.clear_link_hover();
                    self.refresh();
                }
            }
            TerminalEvent::OpenLink => {
                return self
                    .engine
                    .hovered_link()
                    .filter(|uri| sshrust_terminal::is_openable(uri))
                    .map(str::to_owned);
            }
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
            TerminalEvent::Mouse {
                action,
                row,
                col,
                modifiers,
            } => {
                let protocol = self.engine.input_mode().mouse;
                if let Some(bytes) = encode_mouse(action, col, row, modifiers, protocol) {
                    // L'application gère la souris : la sélection locale n'a plus de sens.
                    self.engine.clear_selection();
                    self.refresh();
                    self.send(Command::Write(bytes));
                }
            }
            TerminalEvent::MouseWheel {
                lines,
                row,
                col,
                modifiers,
            } => {
                let protocol = self.engine.input_mode().mouse;
                let action = if lines > 0 {
                    MouseAction::WheelUp
                } else {
                    MouseAction::WheelDown
                };
                if let Some(bytes) = encode_mouse(action, col, row, modifiers, protocol) {
                    self.send(Command::Write(bytes.repeat(lines.unsigned_abs() as usize)));
                }
            }
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use sshrust_core::{CloseReason, HostAuth, HostKeyPolicy, Target};

    pub(crate) fn tab() -> Tab {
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
        let palette = Palette {
            foreground: Default::default(),
            background: Default::default(),
            cursor: Default::default(),
            selection: Default::default(),
            search_match: Default::default(),
            search_focus: Default::default(),
            search_focus_text: Default::default(),
            ansi: Default::default(),
        };
        Tab::new(
            1,
            "Docker".into(),
            connection,
            SecretSlot::default(),
            (80, 24),
            palette,
        )
    }

    fn lost() -> SessionEvent {
        SessionEvent::Closed(
            None,
            CloseReason::ConnectionLost(sshrust_core::LostReason::Keepalive),
        )
    }

    fn network_failure() -> SessionEvent {
        SessionEvent::Failed {
            message: "réseau".into(),
            retryable: true,
        }
    }

    #[test]
    fn search_bar_counts_steps_and_returns_to_the_bottom() {
        let mut t = tab();
        let lines: String = (0..200).map(|i| format!("ligne {i}\r\n")).collect();
        t.engine.feed(lines.as_bytes());
        t.open_search();
        t.set_search_text("ligne 1".into());
        // « ligne 1 », « ligne 10 »…« ligne 19 », « ligne 100 »…« ligne 199 » : 111.
        let bar = t.search.clone().unwrap();
        assert_eq!((bar.status.current, bar.status.total), (Some(111), 111));
        t.search_step(true);
        assert_eq!(t.search.as_ref().unwrap().status.current, Some(110));
        // Texte absent : aucun résultat.
        t.set_search_text("ligne 1000".into());
        assert_eq!(t.search.as_ref().unwrap().status.total, 0);
        t.set_search_text("ligne 12".into());
        t.search_step(true);
        assert!(t.screen.display_offset > 0);
        t.close_search();
        assert!(t.search.is_none());
        assert_eq!(t.screen.display_offset, 0);
    }

    #[test]
    fn auto_reconnect_only_after_an_unexpected_loss() {
        let mut t = tab();
        assert!(t.wants_auto_reconnect(&lost()));
        assert!(!t.wants_auto_reconnect(&SessionEvent::Closed(Some(0), CloseReason::Exited)));
        // Échec réseau à la PREMIÈRE connexion : bandeau, pas de boucle automatique.
        assert!(!t.wants_auto_reconnect(&network_failure()));
        // Pendant une reconnexion : un échec passager relance, un refus non.
        t.restart(SecretSlot::new(None), true);
        assert!(t.wants_auto_reconnect(&network_failure()));
        let refused = SessionEvent::Failed {
            message: "clé d'hôte modifiée".into(),
            retryable: false,
        };
        assert!(!t.wants_auto_reconnect(&refused));
        // Telnet : jamais de reconnexion automatique (bandeau « Reconnecter » seulement).
        t.connection.protocol = sshrust_core::Protocol::Telnet;
        assert!(!t.wants_auto_reconnect(&lost()));
        assert!(!t.wants_auto_reconnect(&network_failure()));
        // Série non plus (câble débranché : rebrancher puis « Reconnecter »).
        t.connection.protocol = sshrust_core::Protocol::Serial;
        assert!(!t.wants_auto_reconnect(&lost()));
    }

    #[test]
    fn three_automatic_attempts_then_manual() {
        let mut t = tab();
        let now = Instant::now();
        t.on_session(lost());
        assert!(matches!(t.state, TabState::Lost(_)));
        for (attempt, delay) in [(1, 2), (2, 5), (3, 10)] {
            assert!(t.schedule_retry(now));
            assert_eq!(
                t.retry,
                Some(Retry {
                    attempt,
                    at: now + Duration::from_secs(delay)
                })
            );
            t.restart(SecretSlot::new(None), true);
            assert_eq!(t.state, TabState::Connecting);
            t.on_session(network_failure());
        }
        assert!(
            !t.schedule_retry(now),
            "plus d'essai automatique après le 3e"
        );
        assert_eq!(t.retry, None);
    }

    #[test]
    fn manual_restart_resets_the_attempt_counter() {
        let mut t = tab();
        t.restart(SecretSlot::new(None), true);
        t.restart(SecretSlot::new(None), true);
        t.restart(SecretSlot::new(None), false);
        assert!(t.schedule_retry(Instant::now()));
        assert_eq!(t.retry.map(|r| r.attempt), Some(1));
    }

    #[test]
    fn retry_schedule_is_2_5_10_seconds_then_stops() {
        assert_eq!(retry_delay(1), Some(Duration::from_secs(2)));
        assert_eq!(retry_delay(2), Some(Duration::from_secs(5)));
        assert_eq!(retry_delay(3), Some(Duration::from_secs(10)));
        assert_eq!(retry_delay(4), None);
        assert_eq!(retry_delay(0), None);
    }
}
