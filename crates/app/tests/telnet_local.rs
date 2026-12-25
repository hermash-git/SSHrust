//! Étape 24a, bout en bout SANS fenêtre, sur le serveur Telnet de test (busybox telnetd,
//! `docker/telnet/login.sh`, voir `docker/README.md`, 127.0.0.1:2323, faux login test / sshrust-test) : la VRAIE tâche
//! de session de l'app (`session::stream`, comme un onglet) ouvre la connexion, les actions
//! à la connexion tapent l'identifiant et le mot de passe, la taille du terminal arrive au
//! serveur (NAWS) et suit un redimensionnement, vim s'affiche à la bonne taille, le journal
//! est écrit sans séquence ANSI ni mot de passe, et `exit` termine la session normalement.
//!
//! `cargo test -p sshrust-app --test telnet_local -- --ignored --nocapture`

use std::time::{Duration, Instant};

use iced::futures::{Stream, StreamExt};
use sshrust_app::logon::{Event, LogonRun};
use sshrust_app::session::{self, Command, Connection, SecretSlot, SessionEvent, TabId};
use sshrust_app::session_log::LogSpec;
use sshrust_app::theme::Theme;
use sshrust_core::{CloseReason, HostAuth, HostKeyPolicy, LogonAction, Protocol, Target};
use sshrust_terminal::{Engine, Screen};
use tokio::sync::mpsc::UnboundedSender;

const PASSWORD: &str = "sshrust-test";

fn lines(s: &Screen) -> Vec<String> {
    (0..s.rows).map(|r| s.row_text(r)).collect()
}

struct Session<S> {
    events: std::pin::Pin<Box<S>>,
    commands: UnboundedSender<Command>,
    engine: Engine,
    run: Option<LogonRun>,
    closed: Option<CloseReason>,
}

impl<S: Stream<Item = (TabId, SessionEvent)>> Session<S> {
    /// Fait tourner la session comme l'onglet (sortie → moteur et actions, réponses du
    /// terminal renvoyées) jusqu'à `done(écran)` ou la fin de la session.
    async fn until(&mut self, what: &str, done: impl Fn(&Screen) -> bool) {
        let start = Instant::now();
        while !done(&self.engine.snapshot()) {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "{what} : délai dépassé\n{}",
                lines(&self.engine.snapshot()).join("\n")
            );
            if let Some(event) = self.run.as_ref().and_then(|r| r.tick(Instant::now())) {
                panic!("actions arrêtées : {event:?}");
            }
            let Ok(next) =
                tokio::time::timeout(Duration::from_millis(100), self.events.next()).await
            else {
                continue;
            };
            let (_, event) = next.expect("flux terminé");
            match event {
                SessionEvent::Output(bytes) => self.output(&bytes),
                SessionEvent::Closed(None, reason) => {
                    assert_eq!(what, "fin", "session fermée trop tôt : {reason:?}");
                    self.closed = Some(reason);
                    return;
                }
                other => panic!("{what} : événement inattendu {other:?}"),
            }
        }
    }

    fn output(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes);
        let replies = self.engine.take_replies();
        if !replies.is_empty() {
            self.send(&replies);
        }
        let Some(run) = self.run.as_mut() else { return };
        let (bytes, last) = match run.feed(bytes, Instant::now()) {
            Some(Event::Send { bytes, last }) => (bytes, last),
            // Dans l'app : invite de secret à chaque fois pour Telnet (jamais le trousseau).
            Some(Event::NeedSecret { .. }) => {
                let (bytes, last) = run.secret(PASSWORD, Instant::now());
                (bytes.to_vec(), last)
            }
            Some(other) => panic!("actions arrêtées : {other:?}"),
            None => return,
        };
        self.send(&bytes);
        if last {
            self.run = None;
        }
    }

    fn send(&self, bytes: &[u8]) {
        self.commands
            .send(Command::Write(bytes.to_vec()))
            .expect("session ouverte");
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.engine.resize(cols, rows);
        self.commands
            .send(Command::Resize(cols as u32, rows as u32))
            .expect("session ouverte");
    }
}

fn has_line(s: &Screen, line: &str) -> bool {
    lines(s).iter().any(|l| l.trim_end() == line)
}

#[tokio::test]
#[ignore = "nécessite le serveur Telnet de test (docker/README.md)"]
async fn a_telnet_session_logs_in_resizes_runs_vim_and_ends() {
    let dir = std::env::temp_dir().join(format!("sshrust-telnet-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let log_path = dir.join("telnet.log");
    let connection = Connection {
        host_id: 1,
        target: Target {
            host: "127.0.0.1".into(),
            port: 2323,
            user: String::new(),
            host_key: HostKeyPolicy::Fingerprint(String::new()),
        },
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: Some(Box::new(LogSpec {
            path: log_path.clone(),
            timestamps: false,
            max_bytes: 50 * 1024 * 1024,
            full_screen: "[plein écran]".into(),
            lost: "[perdus : {count}]".into(),
        })),
        protocol: Protocol::Telnet,
        serial: None,
        exec: None,
        local: None,
    };
    let mut events = Box::pin(session::stream(&(7, connection, SecretSlot::default())));

    // Comme l'onglet : `Ready` (sans algorithmes : pas de SSH), puis la vraie taille.
    let commands = match events.next().await {
        Some((7, SessionEvent::Ready(commands, None))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    match events.next().await {
        Some((7, SessionEvent::Log(Ok(path)))) => assert_eq!(path, log_path),
        other => panic!("journal attendu : {other:?}"),
    }
    let actions = vec![
        LogonAction {
            id: 1,
            expect: "login: ".into(),
            regex: false,
            send: "test".into(),
            secret: false,
            timeout_secs: 10,
        },
        LogonAction {
            id: 2,
            expect: "Password: ".into(),
            regex: false,
            send: String::new(),
            secret: true,
            timeout_secs: 10,
        },
    ];
    let mut s = Session {
        events,
        commands,
        engine: Engine::new(100, 30, Theme::dark().terminal_palette()),
        run: LogonRun::new(actions, Instant::now()),
        closed: None,
    };
    s.resize(100, 30);

    // Connexion par les deux actions, puis un shell qui répond (calcul fait par le shell :
    // l'écho de la commande ne contient pas le résultat).
    s.until("connexion", |sc| {
        lines(sc).iter().any(|l| l.trim_end().ends_with("$"))
    })
    .await;
    assert!(s.run.is_none(), "les deux actions ont tourné");
    s.send(b"echo PRET-$((40+2))\r");
    s.until("shell", |sc| has_line(sc, "PRET-42")).await;

    // Taille annoncée par NAWS, puis après un redimensionnement.
    s.send(b"stty size\r");
    s.until("taille 100x30", |sc| has_line(sc, "30 100")).await;
    s.resize(120, 40);
    s.send(b"clear; stty size\r");
    s.until("taille 120x40", |sc| has_line(sc, "40 120")).await;

    // vim à la taille du terminal : des « ~ » jusqu'à l'avant-dernière ligne, la dernière
    // réservée aux commandes.
    s.send(b"vim.basic -u NONE -N\r");
    s.until("vim", |sc| {
        let l = lines(sc);
        l[38].starts_with('~') && !l[39].starts_with('~')
    })
    .await;
    assert!(s.engine.input_mode().alt_screen, "vim en écran alternatif");
    s.send(b":q\r");
    // Attendre l'invite : vim jette la saisie tapée d'avance.
    s.until("invite après vim", |sc| {
        lines(sc)
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.trim_end().ends_with("$"))
    })
    .await;
    assert!(!s.engine.input_mode().alt_screen, "vim fermé");
    s.send(b"echo SORTI-$((1+1))\r");
    s.until("sortie de vim", |sc| has_line(sc, "SORTI-2")).await;

    // `exit` : fin normale (pas de coupure, donc pas de reconnexion).
    s.send(b"exit\r");
    s.until("fin", |_| false).await;
    assert_eq!(s.closed, Some(CloseReason::Exited));

    // Journal : texte lisible, sans séquence ANSI ni mot de passe (jamais affiché).
    let log = std::fs::read_to_string(&log_path).expect("journal");
    assert!(log.contains("PRET-42") && log.contains("40 120"), "{log}");
    assert!(log.contains("[plein écran]"), "{log}");
    assert!(!log.contains('\x1b'), "séquence ANSI dans le journal");
    assert!(
        !log.contains(PASSWORD),
        "mot de passe dans le journal\n{log}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
