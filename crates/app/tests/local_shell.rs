//! Étape 30, bout en bout SANS fenêtre : la VRAIE tâche de session de l'app
//! (`session::stream`, comme un onglet) lance un shell local dans un pseudo-terminal, suit la
//! taille, garde `TERM`, le dossier de départ et le code de sortie, écrit le journal sans
//! séquence ANSI, et fermer l'onglet arrête le shell.
//!
//! Tourne aussi en CI (pas de serveur) : `cargo test -p sshrust-app --test local_shell`
#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use sshrust_app::session::{self, Command, Connection, SecretSlot, SessionEvent};
use sshrust_app::session_log::LogSpec;
use sshrust_core::CloseReason;
use sshrust_core::local_shell::LocalSpec;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("sshrust-local-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Lignes reçues, sans l’invite `$ ` que le shell a pu écrire avant (saisie tapée
/// d’avance).
fn lines(received: &str) -> impl Iterator<Item = &str> {
    received
        .lines()
        .map(|l| l.trim_start_matches("$ ").trim_start_matches("# "))
}

/// Lit la sortie jusqu'à voir `marker` (une ligne qui COMMENCE par lui : l'écho de la
/// commande le contient aussi).
async fn wait_for<S>(events: &mut S, received: &mut String, marker: &str)
where
    S: iced::futures::Stream<Item = (u64, SessionEvent)> + Unpin,
{
    let start = Instant::now();
    while !lines(received).any(|l| l.starts_with(marker)) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{marker:?} jamais vu : {received:?}"
        );
        match tokio::time::timeout(Duration::from_secs(10), events.next()).await {
            Ok(Some((_, SessionEvent::Output(bytes)))) => {
                received.push_str(&String::from_utf8_lossy(&bytes));
            }
            other => panic!("sortie attendue : {other:?} après {received:?}"),
        }
    }
}

#[tokio::test]
async fn a_local_shell_follows_the_size_keeps_term_and_reports_its_exit_code() {
    let dir = temp_dir("run");
    let log_path = dir.join("local.log");
    let spec = LocalSpec {
        program: Some("/bin/sh".into()),
        args: Vec::new(),
        cwd: Some(dir.clone()),
    };
    let mut connection = Connection::local(spec);
    connection.log = Some(Box::new(LogSpec {
        path: log_path.clone(),
        timestamps: false,
        max_bytes: 50 * 1024 * 1024,
        full_screen: "[plein écran]".into(),
        lost: "[perdus : {count}]".into(),
    }));
    let mut events = Box::pin(session::stream(&(7, connection, SecretSlot::default())));
    let commands = match events.next().await {
        Some((7, SessionEvent::Ready(commands, None))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    match events.next().await {
        Some((7, SessionEvent::Log(Ok(path)))) => assert_eq!(path, log_path),
        other => panic!("journal attendu : {other:?}"),
    }

    commands.send(Command::Resize(100, 30)).unwrap();
    let mut received = String::new();
    commands
        .send(Command::Write(
            b"echo \"S=$(stty size)\"; echo \"T=$TERM\"; echo \"D=$(pwd)\"\r".to_vec(),
        ))
        .unwrap();
    wait_for(&mut events, &mut received, "D=").await;
    assert!(
        lines(&received).any(|l| l.starts_with("S=30 100")),
        "{received:?}"
    );
    assert!(
        lines(&received).any(|l| l.starts_with("T=xterm-256color")),
        "{received:?}"
    );
    let pwd = std::fs::canonicalize(&dir).unwrap();
    assert!(
        lines(&received).any(|l| l.trim_end() == format!("D={}", pwd.display())),
        "{received:?}"
    );

    // Nouvelle taille vue par le shell.
    commands.send(Command::Resize(120, 40)).unwrap();
    commands
        .send(Command::Write(b"echo \"R=$(stty size)\"\r".to_vec()))
        .unwrap();
    wait_for(&mut events, &mut received, "R=").await;
    assert!(
        lines(&received).any(|l| l.starts_with("R=40 120")),
        "{received:?}"
    );

    // Couleurs dans la sortie, retirées du journal.
    commands
        .send(Command::Write(
            b"printf '\\033[32mvert\\033[0m\\n'; exit 3\r".to_vec(),
        ))
        .unwrap();
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(10), "{received:?}");
        match tokio::time::timeout(Duration::from_secs(10), events.next()).await {
            Ok(Some((_, SessionEvent::Output(bytes)))) => {
                received.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(Some((_, SessionEvent::Closed(status, CloseReason::Exited)))) => {
                assert_eq!(status, Some(3), "code de sortie du shell");
                break;
            }
            other => panic!("fin attendue : {other:?}"),
        }
    }
    assert!(received.contains("\x1b[32mvert"), "{received:?}");
    let log = std::fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("vert") && !log.contains('\x1b'), "{log:?}");
    assert!(log.contains("S=30 100"), "{log:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn closing_the_tab_stops_the_shell() {
    let dir = temp_dir("close");
    let spec = LocalSpec {
        program: Some("/bin/sh".into()),
        args: Vec::new(),
        cwd: Some(dir.clone()),
    };
    let mut events = Box::pin(session::stream(&(
        8,
        Connection::local(spec),
        SecretSlot::default(),
    )));
    let commands = match events.next().await {
        Some((8, SessionEvent::Ready(commands, None))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    let mut received = String::new();
    commands
        .send(Command::Write(b"echo \"P=$$\"\r".to_vec()))
        .unwrap();
    wait_for(&mut events, &mut received, "P=").await;
    let pid: u32 = lines(&received)
        .find_map(|l| l.strip_prefix("P="))
        .and_then(|p| p.trim().parse().ok())
        .expect("numéro du shell");
    assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());

    commands.send(Command::Close).unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(10), events.next()).await {
            Ok(Some((_, SessionEvent::Output(_)))) => {}
            Ok(Some((_, SessionEvent::Closed(None, CloseReason::Exited)))) => break,
            other => panic!("accusé de fermeture attendu : {other:?}"),
        }
    }
    // Le shell reçoit SIGHUP à la fermeture du pseudo-terminal (dans un autre fil).
    let start = Instant::now();
    while std::path::Path::new(&format!("/proc/{pid}")).exists() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "le shell {pid} tourne encore"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = std::fs::remove_dir_all(&dir);
}
