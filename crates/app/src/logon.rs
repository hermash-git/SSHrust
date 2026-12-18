//! Actions à la connexion (étape 23) : attendre un texte affiché par le serveur, puis
//! envoyer une commande ou un secret du trousseau, action après action.
//!
//! Le texte est cherché dans ce que le serveur affiche, séquences ANSI retirées (même
//! décodage que le journal de session), et seulement dans ce qui est arrivé APRÈS le dernier
//! envoi : la ligne qui suit un envoi (écho de la commande, retour à la ligne après un
//! secret) est ignorée jusqu'à son saut de ligne, pour qu'une ancienne invite ou l'écho d'une
//! commande ne déclenche jamais l'action suivante. Aucune action n'est envoyée ailleurs que
//! dans sa session (ni volets, ni saisie partagée).

use std::time::Instant;

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Length};
use regex_automata::meta::Regex;
use sshrust_core::{LogonAction, MAX_ACTION_TIMEOUT, MAX_ACTIONS, Zeroizing};
use sshrust_terminal::{LogText, encode_snippet};

use crate::fonts;
use crate::t;
use crate::theme::Theme;
use crate::ui;

/// Longueur maximale d'un texte attendu.
pub const MAX_PATTERN_LEN: usize = 256;

/// Texte reçu gardé pour la recherche (les derniers caractères suffisent pour une invite).
const WINDOW_CHARS: usize = 8 * 1024;

/// Taille maximale d'une regex compilée (garde-fou contre une expression énorme).
const REGEX_SIZE_LIMIT: usize = 1 << 20;

enum Matcher {
    Literal(String),
    Regex(Box<Regex>),
}

impl Matcher {
    fn new(expect: &str, regex: bool) -> Result<Self, String> {
        if expect.is_empty() {
            return Err(t!("logon-error-empty"));
        }
        if expect.chars().count() > MAX_PATTERN_LEN {
            return Err(t!("logon-error-long", max = MAX_PATTERN_LEN));
        }
        if !regex {
            return Ok(Self::Literal(expect.to_owned()));
        }
        Regex::builder()
            .configure(
                Regex::config()
                    .nfa_size_limit(Some(REGEX_SIZE_LIMIT))
                    .hybrid_cache_capacity(2 * REGEX_SIZE_LIMIT),
            )
            .build(expect)
            .map(|r| Self::Regex(Box::new(r)))
            .map_err(|e| t!("logon-error-regex", error = e.to_string()))
    }

    fn is_match(&self, haystack: &str) -> bool {
        match self {
            Self::Literal(literal) => haystack.contains(literal.as_str()),
            Self::Regex(regex) => regex.is_match(haystack),
        }
    }
}

/// Vérifie un texte attendu (formulaire) ; message traduit si invalide.
pub fn check(expect: &str, regex: bool) -> Result<(), String> {
    Matcher::new(expect, regex).map(|_| ())
}

/// Ce que l'onglet doit faire après de nouveaux octets ou un tic d'horloge.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Envoyer ces octets (commande et Entrée) ; `last` : c'était la dernière action.
    Send { bytes: Vec<u8>, last: bool },
    /// Le texte de l'action est apparu : fournir son secret ([`LogonRun::secret`]).
    NeedSecret { action: u64 },
    /// Texte jamais vu dans le délai : la chaîne s'arrête.
    TimedOut {
        index: usize,
        expect: String,
        secs: u64,
    },
    /// Texte attendu invalide (fichier modifié à la main) : la chaîne s'arrête.
    Invalid { index: usize, error: String },
}

/// Chaîne d'actions en cours dans une session.
pub struct LogonRun {
    actions: Vec<LogonAction>,
    index: usize,
    matcher: Option<Matcher>,
    /// `None` pendant l'attente d'un secret (l'utilisateur le tape peut-être).
    deadline: Option<Instant>,
    text: LogText,
    /// Lignes terminées depuis le dernier envoi (chacune suivie de `\n`).
    lines: String,
    /// Ligne de l'envoi précédent pas encore terminée : rien n'est cherché.
    skip_line: bool,
    /// Dernière action trouvée, en attente de son secret.
    waiting_secret: bool,
}

impl LogonRun {
    /// Démarre la chaîne ; `None` sans action.
    pub fn new(actions: Vec<LogonAction>, now: Instant) -> Option<Self> {
        if actions.is_empty() {
            return None;
        }
        let mut run = Self {
            actions: actions.into_iter().take(MAX_ACTIONS).collect(),
            index: 0,
            matcher: None,
            deadline: None,
            text: LogText::new(""),
            lines: String::new(),
            skip_line: false,
            waiting_secret: false,
        };
        run.arm(now);
        Some(run)
    }

    /// (action en cours, comptée à partir de 1 ; nombre d'actions).
    pub fn progress(&self) -> (usize, usize) {
        (self.index + 1, self.actions.len())
    }

    /// Action en cours.
    pub fn current(&self) -> &LogonAction {
        &self.actions[self.index]
    }

    /// Attend un secret (invite ouverte ou trousseau consulté).
    pub fn waiting_secret(&self) -> bool {
        self.waiting_secret
    }

    fn arm(&mut self, now: Instant) {
        let action = &self.actions[self.index];
        self.matcher = Matcher::new(&action.expect, action.regex).ok();
        self.deadline = Some(now + action.timeout());
    }

    /// Passe à l'action suivante après un envoi ; `true` si c'était la dernière.
    fn advance(&mut self, now: Instant) -> bool {
        self.lines.clear();
        self.skip_line = true;
        self.waiting_secret = false;
        if self.index + 1 >= self.actions.len() {
            self.deadline = None;
            return true;
        }
        self.index += 1;
        self.arm(now);
        false
    }

    /// Nouveaux octets du serveur.
    pub fn feed(&mut self, bytes: &[u8], now: Instant) -> Option<Event> {
        for line in self.text.feed(bytes) {
            if std::mem::take(&mut self.skip_line) {
                continue;
            }
            self.lines.push_str(&line);
            self.lines.push('\n');
        }
        let excess = self.lines.chars().count().saturating_sub(WINDOW_CHARS);
        if excess > 0 {
            let cut = self
                .lines
                .char_indices()
                .nth(excess)
                .map_or(self.lines.len(), |(i, _)| i);
            self.lines.drain(..cut);
        }
        if self.waiting_secret || self.skip_line {
            return None;
        }
        let action = &self.actions[self.index];
        let Some(matcher) = &self.matcher else {
            return Some(self.invalid());
        };
        let haystack = format!("{}{}", self.lines, self.text.current_line());
        if !matcher.is_match(&haystack) {
            return None;
        }
        if action.secret {
            self.waiting_secret = true;
            self.deadline = None;
            return Some(Event::NeedSecret { action: action.id });
        }
        let bytes = encode_snippet(&action.send, true);
        let last = self.advance(now);
        Some(Event::Send { bytes, last })
    }

    fn invalid(&self) -> Event {
        let action = &self.actions[self.index];
        let error = Matcher::new(&action.expect, action.regex)
            .err()
            .unwrap_or_default();
        Event::Invalid {
            index: self.index + 1,
            error,
        }
    }

    /// Secret de l'action trouvée : octets à envoyer (effacés après usage) ; `true` si
    /// c'était la dernière action.
    pub fn secret(&mut self, secret: &str, now: Instant) -> (Zeroizing<Vec<u8>>, bool) {
        let bytes = Zeroizing::new(encode_snippet(secret, true));
        let last = self.advance(now);
        (bytes, last)
    }

    /// Délai dépassé ?
    pub fn tick(&self, now: Instant) -> Option<Event> {
        let deadline = self.deadline?;
        if now < deadline {
            return None;
        }
        if self.matcher.is_none() {
            return Some(self.invalid());
        }
        let action = &self.actions[self.index];
        Some(Event::TimedOut {
            index: self.index + 1,
            expect: action.expect.clone(),
            secs: action.timeout().as_secs(),
        })
    }
}

/// Modification de la liste d'actions dans le formulaire.
#[derive(Debug, Clone)]
pub enum ActionEdit {
    Expect(String),
    Regex(bool),
    Send(String),
    Secret(bool),
    Timeout(String),
    Add,
    Remove(usize),
    Raise(usize),
}

/// Action en cours de saisie.
#[derive(Debug, Clone)]
pub struct ActionDraft {
    pub expect: String,
    pub regex: bool,
    pub send: String,
    pub secret: bool,
    pub timeout: String,
    pub error: Option<String>,
}

impl Default for ActionDraft {
    fn default() -> Self {
        Self {
            expect: String::new(),
            regex: false,
            send: String::new(),
            secret: false,
            timeout: sshrust_core::hosts::DEFAULT_ACTION_TIMEOUT.to_string(),
            error: None,
        }
    }
}

impl ActionDraft {
    /// Applique une modification ; `true` si la liste a changé.
    pub fn apply(&mut self, edit: ActionEdit, actions: &mut Vec<LogonAction>) -> bool {
        match edit {
            ActionEdit::Expect(v) => self.expect = v,
            ActionEdit::Regex(v) => self.regex = v,
            ActionEdit::Send(v) => self.send = v,
            ActionEdit::Secret(v) => self.secret = v,
            ActionEdit::Timeout(v) => self.timeout = v,
            ActionEdit::Add => match self.to_action(actions.len()) {
                Ok(action) => {
                    actions.push(action);
                    *self = Self::default();
                    return true;
                }
                Err(error) => {
                    self.error = Some(error);
                    return false;
                }
            },
            ActionEdit::Remove(i) if i < actions.len() => {
                actions.remove(i);
                return true;
            }
            ActionEdit::Raise(i) if i > 0 && i < actions.len() => {
                actions.swap(i - 1, i);
                return true;
            }
            ActionEdit::Remove(_) | ActionEdit::Raise(_) => return false,
        }
        self.error = None;
        false
    }

    fn to_action(&self, count: usize) -> Result<LogonAction, String> {
        if count >= MAX_ACTIONS {
            return Err(t!("logon-error-too-many", max = MAX_ACTIONS));
        }
        // Espaces gardés : « $ » et « # » d'une invite sont souvent suivis d'une espace.
        let expect = self.expect.trim_matches(['\r', '\n']).to_owned();
        check(&expect, self.regex)?;
        let send = self.send.trim().to_owned();
        if !self.secret && send.is_empty() {
            return Err(t!("logon-error-send"));
        }
        let timeout_secs = match self.timeout.trim().parse::<u32>() {
            Ok(secs) if (1..=MAX_ACTION_TIMEOUT).contains(&secs) => secs,
            _ => return Err(t!("logon-error-timeout", max = MAX_ACTION_TIMEOUT)),
        };
        Ok(LogonAction {
            id: 0,
            expect,
            regex: self.regex,
            send: if self.secret { String::new() } else { send },
            secret: self.secret,
            timeout_secs,
        })
    }
}

/// Éditeur de la liste d'actions (formulaire d'hôte et réglages de dossier).
pub fn editor<'a, M: Clone + 'a>(
    t: &Theme,
    actions: &'a [LogonAction],
    draft: &'a ActionDraft,
    on: impl Fn(ActionEdit) -> M + Clone + 'a,
) -> Element<'a, M> {
    let c = t.colors;
    let mut list = column![].spacing(t.spacing.x(0.75));
    for (i, action) in actions.iter().enumerate() {
        let send = if action.secret {
            t!("logon-sends-secret")
        } else {
            action.send.clone()
        };
        let kind = if action.regex {
            t!("hl-kind-regex")
        } else {
            t!("hl-kind-word")
        };
        list = list.push(
            row![
                text(format!("{}.", i + 1))
                    .size(t.text.md)
                    .color(c.text_muted)
                    .width(24),
                column![
                    text(t!(
                        "logon-waits",
                        expect = action.expect.as_str(),
                        kind = kind,
                        secs = action.timeout().as_secs()
                    ))
                    .size(t.text.sm)
                    .color(c.text_muted),
                    text(format!("→ {send}"))
                        .font(fonts::MONO)
                        .size(t.text.md)
                        .color(c.text),
                ]
                .spacing(2)
                .width(Length::Fill),
                ui::ghost_button(t, "↑", (i > 0).then(|| on(ActionEdit::Raise(i)))),
                ui::ghost_button(t, t!("common-delete"), Some(on(ActionEdit::Remove(i)))),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        );
    }
    if actions.is_empty() {
        list = list.push(ui::caption(t, t!("logon-none")));
    }

    let kinds = [(false, t!("hl-kind-word")), (true, t!("hl-kind-regex"))];
    let sends = [(false, t!("logon-command")), (true, t!("logon-secret"))];
    let expect = ui::text_field(t, &t!("logon-expect-placeholder"), &draft.expect, false, {
        let on = on.clone();
        move |v| on(ActionEdit::Expect(v))
    });
    let send: Element<'a, M> = if draft.secret {
        ui::caption(t, t!("logon-secret-hint"))
    } else {
        ui::text_field(t, &t!("logon-send-placeholder"), &draft.send, false, {
            let on = on.clone();
            move |v| on(ActionEdit::Send(v))
        })
    };
    let timeout = ui::text_field(t, "10", &draft.timeout, false, {
        let on = on.clone();
        move |v| on(ActionEdit::Timeout(v))
    });
    let mut add = column![
        row![
            text(t!("logon-wait-for"))
                .size(t.text.sm)
                .color(c.text_muted)
                .width(90),
            container(expect).width(Length::Fill),
            container(ui::segmented(t, &kinds, draft.regex, {
                let on = on.clone();
                move |r| on(ActionEdit::Regex(r))
            }))
            .width(200),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            text(t!("logon-then-send"))
                .size(t.text.sm)
                .color(c.text_muted)
                .width(90),
            container(send).width(Length::Fill),
            container(ui::segmented(t, &sends, draft.secret, {
                let on = on.clone();
                move |s| on(ActionEdit::Secret(s))
            }))
            .width(200),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            text(t!("logon-timeout"))
                .size(t.text.sm)
                .color(c.text_muted)
                .width(90),
            container(timeout).width(80),
            text(t!("logon-seconds"))
                .size(t.text.sm)
                .color(c.text_muted),
            Space::new().width(Length::Fill),
            ui::secondary_button(t, t!("logon-add"), Some(on(ActionEdit::Add))),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
    ]
    .spacing(t.spacing.x(1.0));
    if let Some(error) = &draft.error {
        add = add.push(text(error.as_str()).size(t.text.sm).color(c.error));
    }
    if draft.regex {
        add = add.push(ui::caption(t, t!("logon-regex-hint")));
    }
    column![list, add].spacing(t.spacing.x(2.0)).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn action(expect: &str, send: &str) -> LogonAction {
        LogonAction {
            id: 1,
            expect: expect.into(),
            regex: false,
            send: send.into(),
            secret: false,
            timeout_secs: 10,
        }
    }

    #[test]
    fn an_action_waits_for_its_text_then_sends_its_command() {
        let now = Instant::now();
        let mut run = LogonRun::new(vec![action("Router>", "enable")], now).unwrap();
        assert_eq!(run.feed(b"Welcome\r\nRout", now), None);
        // Invite coupée entre deux paquets, en couleur, sans retour à la ligne.
        assert_eq!(
            run.feed(b"\x1b[1;32mer>\x1b[0m ", now),
            Some(Event::Send {
                bytes: b"enable\r".to_vec(),
                last: true
            })
        );
    }

    #[test]
    fn the_echo_of_a_command_never_triggers_the_next_action() {
        let now = Instant::now();
        let mut run = LogonRun::new(
            vec![
                action("$ ", "read -s -p 'Secret: ' S"),
                LogonAction {
                    id: 7,
                    secret: true,
                    send: String::new(),
                    ..action("Secret: ", "")
                },
            ],
            now,
        )
        .unwrap();
        assert!(matches!(
            run.feed(b"test@box:~$ ", now),
            Some(Event::Send { last: false, .. })
        ));
        assert_eq!(run.progress(), (2, 2));
        // Écho de la commande : contient « Secret: » mais n'est pas l'invite attendue.
        assert_eq!(run.feed(b"read -s -p 'Secret: ' S", now), None);
        assert_eq!(
            run.feed(b"\r\nSecret: ", now),
            Some(Event::NeedSecret { action: 7 })
        );
        assert!(run.waiting_secret());
        // Pas de délai pendant que l'utilisateur tape le secret.
        assert_eq!(run.tick(now + Duration::from_secs(60)), None);
        let (bytes, last) = run.secret("s3cret", now);
        assert_eq!(bytes.as_slice(), b"s3cret\r");
        assert!(last);
    }

    #[test]
    fn an_old_prompt_does_not_count_for_the_next_action() {
        let now = Instant::now();
        let mut run = LogonRun::new(
            vec![
                action("#", "terminal length 0"),
                action("#", "show version"),
            ],
            now,
        )
        .unwrap();
        assert!(run.feed(b"sw1#", now).is_some());
        // Écho puis nouvelle invite : seule la nouvelle invite compte.
        assert_eq!(run.feed(b"terminal length 0", now), None);
        assert!(matches!(
            run.feed(b"\r\nsw1#", now),
            Some(Event::Send { last: true, .. })
        ));
    }

    #[test]
    fn a_text_never_seen_stops_the_chain_after_its_delay() {
        let now = Instant::now();
        let mut run = LogonRun::new(
            vec![LogonAction {
                timeout_secs: 3,
                ..action("jamais-vu", "x")
            }],
            now,
        )
        .unwrap();
        assert_eq!(run.feed(b"bonjour\r\n$ ", now), None);
        assert_eq!(run.tick(now + Duration::from_secs(2)), None);
        assert_eq!(
            run.tick(now + Duration::from_secs(3)),
            Some(Event::TimedOut {
                index: 1,
                expect: "jamais-vu".into(),
                secs: 3
            })
        );
    }

    #[test]
    fn regex_and_invalid_patterns() {
        let now = Instant::now();
        let regex = LogonAction {
            regex: true,
            ..action(r"[>#]\s*$", "enable")
        };
        let mut run = LogonRun::new(vec![regex], now).unwrap();
        assert_eq!(run.feed(b"sw1> trop tot\r\n", now), None);
        assert!(run.feed(b"sw1> ", now).is_some());

        let broken = LogonAction {
            regex: true,
            ..action("(", "x")
        };
        let mut run = LogonRun::new(vec![broken], now).unwrap();
        assert!(matches!(
            run.feed(b"x", now),
            Some(Event::Invalid { index: 1, .. })
        ));
        assert!(check("(", true).is_err());
        assert!(check("", false).is_err());
        assert!(check(&"a".repeat(MAX_PATTERN_LEN + 1), false).is_err());
    }

    #[test]
    fn the_form_draft_checks_every_field() {
        let mut actions = Vec::new();
        let mut draft = ActionDraft {
            expect: "Password:".into(),
            secret: true,
            ..ActionDraft::default()
        };
        assert!(draft.apply(ActionEdit::Add, &mut actions));
        assert!(actions[0].secret && actions[0].send.is_empty());

        let mut draft = ActionDraft {
            expect: "#".into(),
            ..ActionDraft::default()
        };
        assert!(!draft.apply(ActionEdit::Add, &mut actions));
        assert!(draft.error.is_some(), "commande vide refusée");
        draft.apply(ActionEdit::Send("terminal length 0".into()), &mut actions);
        draft.apply(ActionEdit::Timeout("500".into()), &mut actions);
        assert!(
            !draft.apply(ActionEdit::Add, &mut actions),
            "délai trop long"
        );
        draft.apply(ActionEdit::Timeout("5".into()), &mut actions);
        assert!(draft.apply(ActionEdit::Add, &mut actions));
        assert!(draft.apply(ActionEdit::Raise(1), &mut actions));
        assert_eq!(actions[0].expect, "#");
        assert!(draft.apply(ActionEdit::Remove(0), &mut actions));
        assert_eq!(actions.len(), 1);
    }

    mod in_the_app {
        use sshrust_core::{Folder, Host, HostAuth, HostStore};
        use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

        use super::*;
        use crate::app::{App, Message, Modal, SecretKind};
        use crate::session::{Command, SessionEvent};
        use crate::settings::Settings;

        fn host(name: &str) -> Host {
            Host {
                passwords: Vec::new(),
                id: 0,
                name: name.into(),
                address: format!("{name}.example"),
                port: 22,
                user: "admin".into(),
                auth: HostAuth::Agent,
                group: Some("Cisco".into()),
                tags: Vec::new(),
                fingerprint: None,
                last_connected: None,
                tunnels: Vec::new(),
                jump: None,
                import_jump: None,
                highlights: Vec::new(),
                buttons: Vec::new(),
                log: false,
                color: None,
                actions: Vec::new(),
                protocol: Default::default(),
                serial: None,
            }
        }

        /// Dossier « Cisco » : attendre « Password: », envoyer le secret, puis attendre
        /// « # » et envoyer `terminal length 0`. Deux hôtes du dossier, une session chacun.
        fn app() -> (App, Vec<UnboundedReceiver<Command>>) {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "sshrust-logon-{}-{}",
                std::process::id(),
                N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut store = HostStore::load(dir.join("hosts.toml")).unwrap();
            store.set_folder(Folder {
                path: "Cisco".into(),
                actions: vec![
                    LogonAction {
                        secret: true,
                        send: String::new(),
                        ..action("Password:", "")
                    },
                    LogonAction {
                        id: 0,
                        ..action("#", "terminal length 0")
                    },
                ],
                ..Folder::default()
            });
            let ids: Vec<u64> = [host("sw1"), host("sw2")]
                .into_iter()
                .map(|h| store.upsert(h))
                .collect();
            let mut app = App::with(None, Settings::default(), None);
            app.store = Ok(store);
            let mut receivers = Vec::new();
            for (tab_id, host_id) in [(1, ids[0]), (2, ids[1])] {
                let mut tab = crate::tab::tests::tab();
                tab.id = tab_id;
                tab.connection.host_id = host_id;
                app.tabs.push(tab);
                let (sender, receiver) = unbounded_channel();
                let _ = app.update(Message::Session((
                    tab_id,
                    SessionEvent::Ready(sender, None),
                )));
                receivers.push(receiver);
            }
            (app, receivers)
        }

        fn output(app: &mut App, tab: u64, text: &str) {
            let _ = app.update(Message::Session((
                tab,
                SessionEvent::Output(text.as_bytes().to_vec()),
            )));
        }

        fn written(receiver: &mut UnboundedReceiver<Command>) -> Vec<Vec<u8>> {
            let mut out = Vec::new();
            while let Ok(command) = receiver.try_recv() {
                match command {
                    Command::Write(bytes) => out.push(bytes),
                    Command::WriteSecret(bytes) => out.push(bytes.to_vec()),
                    _ => {}
                }
            }
            out
        }

        #[test]
        fn a_secret_is_asked_once_and_goes_to_its_session_only() {
            let (mut app, mut rx) = app();
            assert!(
                app.tabs.iter().all(|t| t.logon.is_some()),
                "actions du dossier"
            );
            output(&mut app, 1, "User Access Verification\r\nPassword: ");
            let Some(Modal::Secret(prompt)) = &app.modal else {
                panic!("invite de secret attendue");
            };
            assert!(matches!(prompt.kind, SecretKind::Action { tab: 1, .. }));
            let _ = app.update(Message::SecretInput("enable-pw".into()));
            let _ = app.update(Message::SecretRemember(true));
            let _ = app.update(Message::SecretSubmit);
            assert_eq!(written(&mut rx[0]), [b"enable-pw\r".to_vec()]);
            assert!(written(&mut rx[1]).is_empty(), "autre session");
            // Écho du retour à la ligne, puis invite : action 2.
            output(&mut app, 1, "\r\nsw1#");
            assert_eq!(written(&mut rx[0]), [b"terminal length 0\r".to_vec()]);
            assert!(app.tabs[0].logon.is_none(), "chaîne terminée");

            // Même action sur l'autre hôte : secret mémorisé, sans invite.
            output(&mut app, 2, "Password: ");
            assert!(app.modal.is_none());
            assert_eq!(written(&mut rx[1]), [b"enable-pw\r".to_vec()]);
        }

        /// Telnet : le secret part en clair, il est donc demandé à CHAQUE fois, même s'il est
        /// mémorisé pour une autre session, et jamais mémorisé ni enregistré lui-même.
        #[test]
        fn a_telnet_session_always_asks_the_secret_and_never_keeps_it() {
            let (mut app, mut rx) = app();
            app.tabs[1].connection.protocol = sshrust_core::Protocol::Telnet;
            // Session SSH : secret mémorisé.
            output(&mut app, 1, "Password: ");
            let _ = app.update(Message::SecretInput("enable-pw".into()));
            let _ = app.update(Message::SecretRemember(true));
            let _ = app.update(Message::SecretSubmit);
            assert_eq!(written(&mut rx[0]), [b"enable-pw\r".to_vec()]);
            let remembered = app.remembered_actions.len();

            // Session Telnet, même action : invite quand même, sans trousseau proposé.
            output(&mut app, 2, "Password: ");
            let Some(Modal::Secret(prompt)) = &app.modal else {
                panic!("invite attendue malgré le secret mémorisé");
            };
            assert!(!prompt.save_to_vault);
            assert!(written(&mut rx[1]).is_empty(), "rien envoyé sans saisie");
            let _ = app.update(Message::SecretInput("telnet-pw".into()));
            let _ = app.update(Message::SecretRemember(true));
            let _ = app.update(Message::SecretSaveToVault(true));
            let _ = app.update(Message::SecretSubmit);
            assert_eq!(written(&mut rx[1]), [b"telnet-pw\r".to_vec()]);
            assert_eq!(app.remembered_actions.len(), remembered);
            assert!(
                app.remembered_actions
                    .values()
                    .all(|s| s.as_str() == "enable-pw"),
                "secret Telnet jamais mémorisé"
            );
        }

        #[test]
        fn cancelling_the_prompt_or_stop_ends_the_chain() {
            let (mut app, mut rx) = app();
            output(&mut app, 1, "Password: ");
            let _ = app.update(Message::CancelModal);
            assert!(app.tabs[0].logon.is_none());
            assert!(written(&mut rx[0]).is_empty(), "rien envoyé");
            let screen = app.tabs[0].engine.snapshot();
            assert!(
                (0..screen.rows).any(|r| screen.row_text(r).contains("Action 1")),
                "raison affichée dans le terminal"
            );
            let _ = app.update(Message::StopLogon(2));
            assert!(app.tabs[1].logon.is_none());
            output(&mut app, 2, "Password: ");
            assert!(app.modal.is_none() && written(&mut rx[1]).is_empty());
        }
    }
}
