//! Étape 23, bout en bout SANS fenêtre, sur le serveur de test : une chaîne de 2 actions à
//! la connexion (`LogonRun`, comme `Tab::on_session`) s'exécute dans une vraie session, et
//! un texte jamais vu arrête la chaîne après son délai.
//!
//! Action 1 : attendre l'invite du shell, lancer `read -s -p 'Secret: '` (son écho contient
//! « Secret: » : il ne doit PAS déclencher l'action 2). Action 2 : attendre « Secret: »,
//! envoyer un secret (ici en dur, dans l'app : trousseau ou invite) ; le shell affiche sa
//! longueur, jamais le secret lui-même.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test logon_docker -- --ignored --nocapture`

use std::time::{Duration, Instant};

use sshrust_app::logon::{Event, LogonRun};
use sshrust_app::theme::Theme;
use sshrust_core::{
    Auth, HostKeyPolicy, LogonAction, Session, Shell, ShellEvent, Target, Zeroizing,
};
use sshrust_terminal::{Engine, Screen};

const COLS: usize = 100;
const ROWS: usize = 30;
const SECRET: &str = "s3cr3t-de-test";

fn target() -> Target {
    Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(
            std::env::var("SSHRUST_TEST_FP")
                .ok()
                .filter(|fp| !fp.is_empty())
                .expect("SSHRUST_TEST_FP absente ou vide (voir docker/README.md)"),
        ),
    }
}

fn lines(s: &Screen) -> Vec<String> {
    (0..s.rows).map(|r| s.row_text(r)).collect()
}

async fn open() -> (Session, Shell, Engine) {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let engine = Engine::new(COLS, ROWS, Theme::dark().terminal_palette());
    (session, shell, engine)
}

/// Fait tourner la chaîne comme l'onglet : sortie → moteur et chaîne, envois au shell,
/// tic d'horloge toutes les 100 ms. S'arrête quand `done(écran)` est vrai ou que la chaîne
/// s'arrête sur une erreur (renvoyée).
async fn drive(
    shell: &mut Shell,
    engine: &mut Engine,
    run: &mut Option<LogonRun>,
    limit: Duration,
    done: impl Fn(&Screen) -> bool,
) -> Option<Event> {
    let start = Instant::now();
    while !done(&engine.snapshot()) {
        assert!(
            start.elapsed() < limit,
            "délai dépassé\n{}",
            lines(&engine.snapshot()).join("\n")
        );
        let now = Instant::now();
        if let Some(event) = run.as_ref().and_then(|r| r.tick(now)) {
            *run = None;
            return Some(event);
        }
        let Ok(next) = tokio::time::timeout(Duration::from_millis(100), shell.next_event()).await
        else {
            continue;
        };
        let bytes = match next {
            Some(ShellEvent::Output(bytes)) => bytes,
            other => panic!("shell fermé : {other:?}"),
        };
        engine.feed(&bytes);
        let replies = engine.take_replies();
        if !replies.is_empty() {
            shell.write(&replies).await.unwrap();
        }
        let Some(r) = run.as_mut() else { continue };
        match r.feed(&bytes, Instant::now()) {
            Some(Event::Send { bytes, last }) => {
                shell.write(&bytes).await.unwrap();
                if last {
                    *run = None;
                }
            }
            Some(Event::NeedSecret { .. }) => {
                let (bytes, last) = r.secret(SECRET, Instant::now());
                shell.write(&bytes).await.unwrap();
                if last {
                    *run = None;
                }
            }
            Some(other) => {
                *run = None;
                return Some(other);
            }
            None => {}
        }
    }
    None
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn two_actions_run_in_order_and_the_secret_is_never_shown() {
    let (session, mut shell, mut engine) = open().await;
    let actions = vec![
        LogonAction {
            id: 1,
            expect: r"[$#] $".into(),
            regex: true,
            send: "read -s -p 'Secret: ' S; echo; echo LONGUEUR-${#S}".into(),
            secret: false,
            timeout_secs: 10,
        },
        LogonAction {
            id: 2,
            expect: "Secret: ".into(),
            regex: false,
            send: String::new(),
            secret: true,
            timeout_secs: 10,
        },
    ];
    let mut run = LogonRun::new(actions, Instant::now());
    let stopped = drive(
        &mut shell,
        &mut engine,
        &mut run,
        Duration::from_secs(20),
        |s| lines(s).iter().any(|l| l.starts_with("LONGUEUR-")),
    )
    .await;
    assert_eq!(stopped, None);
    let screen = lines(&engine.snapshot());
    let expected = format!("LONGUEUR-{}", SECRET.len());
    assert!(
        screen.contains(&expected),
        "le secret n'est pas arrivé entier\n{}",
        screen.join("\n")
    );
    assert!(
        !screen.iter().any(|l| l.contains(SECRET)),
        "secret affiché à l'écran\n{}",
        screen.join("\n")
    );
    assert!(run.is_none(), "chaîne terminée");
    let _ = session.disconnect().await;
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_text_never_seen_stops_the_chain_with_a_clear_reason() {
    let (session, mut shell, mut engine) = open().await;
    let actions = vec![LogonAction {
        id: 1,
        expect: "invite-jamais-vue".into(),
        regex: false,
        send: "echo NE-DOIT-PAS-PARTIR".into(),
        secret: false,
        timeout_secs: 2,
    }];
    let start = Instant::now();
    let mut run = LogonRun::new(actions, start);
    let stopped = drive(
        &mut shell,
        &mut engine,
        &mut run,
        Duration::from_secs(10),
        |_| false,
    )
    .await;
    let elapsed = start.elapsed();
    assert_eq!(
        stopped,
        Some(Event::TimedOut {
            index: 1,
            expect: "invite-jamais-vue".into(),
            secs: 2
        })
    );
    assert!(
        elapsed >= Duration::from_secs(2) && elapsed < Duration::from_secs(4),
        "{elapsed:?}"
    );
    // La commande n'est jamais partie : le shell n'a rien reçu.
    shell.write(b"echo FIN-$((2+3))\r").await.unwrap();
    let mut none = None;
    drive(
        &mut shell,
        &mut engine,
        &mut none,
        Duration::from_secs(10),
        |s| lines(s).iter().any(|l| l == "FIN-5"),
    )
    .await;
    assert!(
        !lines(&engine.snapshot())
            .iter()
            .any(|l| l.contains("NE-DOIT-PAS-PARTIR")),
    );
    let _ = session.disconnect().await;
}
