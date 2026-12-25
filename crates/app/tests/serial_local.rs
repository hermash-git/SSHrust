//! Étape 24b, bout en bout SANS fenêtre ni matériel : la VRAIE tâche de session de l'app
//! (`session::stream`, comme un onglet) ouvre un port série virtuel (paire de
//! pseudo-terminaux, côté « équipement » tenu par le test), échange dans les deux sens, écrit
//! le journal sans séquence ANSI, se ferme proprement, et signale la perte du câble.
//!
//! Tourne aussi en CI (pas de serveur nécessaire) : `cargo test -p sshrust-app --test serial_local`
//!
//! Linux seulement : sous macOS, `serialport` règle le débit par l'ioctl `IOSSIOSPEED`, qui
//! échoue sur un pseudo-terminal (`ENOTTY`) ; un vrai adaptateur n'est pas concerné.
#![cfg(target_os = "linux")]

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use serialport::{SerialPort, TTYPort};
use sshrust_app::session::{self, Command, Connection, SecretSlot, SessionEvent};
use sshrust_app::session_log::LogSpec;
use sshrust_core::serial::{FlowControl, Parity, SerialSettings};
use sshrust_core::{CloseReason, HostAuth, HostKeyPolicy, LostReason, Protocol, Target};

/// Côté « équipement » de la paire, et le nom du port que l'app ouvre.
fn device() -> (TTYPort, String) {
    let (mut master, slave) = TTYPort::pair().expect("paire de pseudo-terminaux");
    let path = slave.name().expect("nom du port");
    // `serialport` ouvre en exclusif : rendre ce côté avant que l'app l'ouvre.
    drop(slave);
    master.set_timeout(Duration::from_secs(5)).unwrap();
    (master, path)
}

fn connection(port: &str, log: Option<Box<LogSpec>>) -> Connection {
    Connection {
        host_id: 1,
        target: Target {
            host: port.into(),
            port: 0,
            user: String::new(),
            host_key: HostKeyPolicy::Fingerprint(String::new()),
        },
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log,
        protocol: Protocol::Serial,
        serial: Some(SerialSettings {
            baud: 115_200,
            data_bits: 8,
            parity: Parity::Even,
            stop_bits: 1,
            flow: FlowControl::None,
        }),
        exec: None,
        local: None,
    }
}

/// Lit côté équipement jusqu'à `end`.
fn read_until(master: &mut TTYPort, end: &[u8]) -> Vec<u8> {
    let mut got = Vec::new();
    let mut buffer = [0u8; 256];
    while !got.ends_with(end) {
        let n = master.read(&mut buffer).expect("lecture côté équipement");
        got.extend_from_slice(&buffer[..n]);
    }
    got
}

#[tokio::test]
async fn a_serial_session_exchanges_both_ways_logs_and_closes() {
    let dir = std::env::temp_dir().join(format!("sshrust-serial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let log_path = dir.join("serie.log");
    let (mut master, port) = device();
    let log = Some(Box::new(LogSpec {
        path: log_path.clone(),
        timestamps: false,
        max_bytes: 50 * 1024 * 1024,
        full_screen: "[plein écran]".into(),
        lost: "[perdus : {count}]".into(),
    }));
    let mut events = Box::pin(session::stream(&(
        3,
        connection(&port, log),
        SecretSlot::default(),
    )));

    // Comme Telnet : `Ready` sans algorithmes SSH, puis le journal.
    let commands = match events.next().await {
        Some((3, SessionEvent::Ready(commands, None))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    match events.next().await {
        Some((3, SessionEvent::Log(Ok(path)))) => assert_eq!(path, log_path),
        other => panic!("journal attendu : {other:?}"),
    }

    // App → équipement ; un redimensionnement n'envoie rien (pas de taille sur une ligne série).
    commands.send(Command::Resize(120, 40)).unwrap();
    commands
        .send(Command::Write(b"show version\r".to_vec()))
        .unwrap();
    // Le flux de session ne tourne que s'il est interrogé : lire côté équipement dans un autre
    // fil pendant ce temps.
    let reader = tokio::task::spawn_blocking(move || {
        let got = read_until(&mut master, b"\r");
        (master, got)
    });
    tokio::pin!(reader);
    let (mut master, got) = tokio::select! {
        done = &mut reader => done.expect("fil de lecture"),
        event = events.next() => panic!("événement inattendu : {event:?}"),
    };
    assert_eq!(got, b"show version\r");

    // Équipement → app, avec des couleurs.
    master
        .write_all(b"\x1b[32mSwitch\x1b[0m uptime is 3 days\r\nSwitch>")
        .unwrap();
    let mut received = Vec::new();
    let start = Instant::now();
    while !received.ends_with(b"Switch>") {
        assert!(start.elapsed() < Duration::from_secs(5), "{received:?}");
        match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
            Ok(Some((3, SessionEvent::Output(bytes)))) => received.extend(bytes),
            other => panic!("sortie attendue : {other:?}"),
        }
    }
    assert_eq!(
        received,
        b"\x1b[32mSwitch\x1b[0m uptime is 3 days\r\nSwitch>"
    );

    // Fermeture de l'onglet : fin normale, port rendu, journal complet sur le disque.
    commands.send(Command::Close).unwrap();
    match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
        Ok(Some((3, SessionEvent::Closed(None, CloseReason::Exited)))) => {}
        other => panic!("fin normale attendue : {other:?}"),
    }
    let text = std::fs::read_to_string(&log_path).expect("journal");
    assert!(!text.contains('\x1b'), "journal sans ESC : {text:?}");
    assert!(text.contains("Switch uptime is 3 days\n"), "{text:?}");
    // Le port est libéré : il se rouvre (ouverture exclusive).
    let link = sshrust_core::serial::SerialLink::open(&port, &SerialSettings::default())
        .expect("port rendu à la fermeture");
    drop(link);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_missing_port_fails_and_a_lost_cable_is_reported() {
    // Port absent : erreur claire, pas d'onglet « prêt ».
    let mut events = Box::pin(session::stream(&(
        4,
        connection("/dev/sshrust-port-absent", None),
        SecretSlot::default(),
    )));
    match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
        Ok(Some((4, SessionEvent::Failed { message, retryable }))) => {
            assert!(message.contains("sshrust-port-absent"), "{message}");
            assert!(!retryable, "pas de reconnexion automatique en série");
        }
        other => panic!("échec attendu : {other:?}"),
    }

    // Câble débranché : l'équipement disparaît (fin de la paire) → connexion perdue.
    let (master, port) = device();
    let mut events = Box::pin(session::stream(&(
        5,
        connection(&port, None),
        SecretSlot::default(),
    )));
    let _commands = match events.next().await {
        Some((5, SessionEvent::Ready(commands, None))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    drop(master);
    loop {
        match tokio::time::timeout(Duration::from_secs(5), events.next()).await {
            Ok(Some((5, SessionEvent::Log(_)))) => {}
            Ok(Some((5, SessionEvent::Closed(None, CloseReason::ConnectionLost(reason))))) => {
                assert!(
                    matches!(reason, LostReason::Device(_) | LostReason::Cut),
                    "{reason:?}"
                );
                break;
            }
            other => panic!("perte attendue : {other:?}"),
        }
    }
}
