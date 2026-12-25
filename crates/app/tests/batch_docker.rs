//! Étape 26, bout en bout SANS fenêtre, sur le serveur de test :
//! - un flot donne beaucoup moins d'événements avec `Shell::next_batch` qu'avec
//!   `next_event` (un événement = un message vers l'interface dans l'app), avec les mêmes
//!   octets dans le même ordre ;
//! - un collage de 5 Mo passe par la VRAIE tâche de session (`session::stream`) en morceaux :
//!   il arrive entier, et un redimensionnement envoyé juste après lui est appliqué PENDANT
//!   le collage, pas après.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --release --test batch_docker -- --ignored --nocapture --test-threads 1`

use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use sshrust_app::session::{self, Command, Connection, SecretSlot, SessionEvent};
use sshrust_app::theme::Theme;
use sshrust_core::{
    Auth, HostAuth, HostKeyPolicy, OUTPUT_BATCH, Protocol, Session, ShellEvent, Target, Zeroizing,
};
use sshrust_terminal::Engine;

/// Nombres écrits par le flot (`seq`) : environ 10,9 Mo avec les sauts de ligne du PTY.
const COUNT: u32 = 1_500_000;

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

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Les nombres 1..=COUNT, chacun sur sa ligne et dans l'ordre, entre la commande et la fin.
fn check_sequence(output: &[u8]) {
    let text = String::from_utf8_lossy(output);
    let numbers: Vec<u32> = text
        .split("\r\n")
        // Le 1er nombre suit la fin du mode collage de bash (« ESC[?2004l \r »).
        .filter_map(|line| line.rsplit('\r').next()?.parse().ok())
        .collect();
    assert_eq!(numbers.len(), COUNT as usize, "nombres reçus");
    assert!(
        numbers.iter().zip(1..).all(|(n, expected)| *n == expected),
        "un nombre manque ou est déplacé"
    );
}

/// Flot `seq` lu avec ou sans regroupement : (événements de sortie, durée, octets reçus).
/// Chaque événement passe par le moteur du terminal, comme dans l'interface : pendant ce
/// temps la sortie s'accumule, ce que le regroupement remet d'un coup.
async fn flood(batch: bool) -> (usize, Duration, Vec<u8>) {
    let mut engine = Engine::new(120, 40, Theme::dark().terminal_palette());
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let mut shell = session.open_shell(120, 40).await.expect("shell");
    let mut output = Vec::new();
    let mut events = 0;
    let mut start = None;
    tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            let event = if batch {
                shell.next_batch(OUTPUT_BATCH).await
            } else {
                shell.next_event().await
            };
            match event {
                Some(ShellEvent::Output(bytes)) => {
                    engine.feed(&bytes);
                    let _ = engine.take_replies();
                    output.extend_from_slice(&bytes);
                    match start {
                        // Invite : le flot commence (la fin s'écrit « FLOT-2 », pas comme
                        // dans la commande).
                        None if output.ends_with(b"$ ") => {
                            shell
                                .write(format!("seq 1 {COUNT}; echo FLOT-$((1+1))\r").as_bytes())
                                .await
                                .unwrap();
                            output.clear();
                            start = Some(Instant::now());
                        }
                        None => {}
                        Some(_) => {
                            events += 1;
                            let from = output.len().saturating_sub(bytes.len() + 8);
                            if contains(&output[from..], b"FLOT-2") {
                                return;
                            }
                        }
                    }
                }
                other => panic!("shell fermé : {other:?}"),
            }
        }
    })
    .await
    .expect("délai dépassé pour la fin du flot");
    let elapsed = start.unwrap().elapsed();
    let _ = session.disconnect().await;
    (events, elapsed, output)
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_flood_gives_far_fewer_events_with_the_same_bytes() {
    let (before, time_before, bytes_before) = flood(false).await;
    let (after, time_after, bytes_after) = flood(true).await;
    println!(
        "flot de {:.1} Mo : {before} événements en {time_before:.2?} sans regroupement, \
         {after} en {time_after:.2?} avec",
        bytes_after.len() as f64 / 1e6
    );
    check_sequence(&bytes_before);
    check_sequence(&bytes_after);
    assert!(
        after * 4 <= before,
        "au moins quatre fois moins d'événements : {after} contre {before}"
    );
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_five_megabyte_paste_arrives_whole_and_does_not_hold_a_resize() {
    let connection = Connection {
        host_id: 1,
        target: target(),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: Protocol::Ssh,
        serial: None,
        exec: None,
        local: None,
    };
    let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
    let mut events = Box::pin(session::stream(&(4, connection, secret)));
    let commands = match events.next().await {
        Some((4, SessionEvent::Ready(commands, _))) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    commands.send(Command::Resize(120, 40)).unwrap();

    let mut output = Vec::new();
    let mut read_until = async |marker: &[u8], output: &mut Vec<u8>| {
        tokio::time::timeout(Duration::from_secs(120), async {
            while !contains(output, marker) {
                match events.next().await {
                    Some((4, SessionEvent::Output(bytes))) => output.extend_from_slice(&bytes),
                    other => panic!("événement inattendu : {other:?}"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "délai dépassé pour {:?} :\n{}",
                String::from_utf8_lossy(marker),
                String::from_utf8_lossy(output)
            )
        });
    };
    read_until(b"$ ", &mut output).await;

    // Le collage : la sortie de `seq`, que le serveur recompare avec la sienne. Le terminal
    // est en mode brut (aucun écho, aucune limite de ligne) et une boucle en arrière-plan
    // affiche la taille du terminal toutes les 50 ms pendant la lecture du collage.
    let paste: Vec<u8> = (1..=700_000u32)
        .map(|n| format!("{n}\n"))
        .collect::<String>()
        .into_bytes();
    let size = paste.len();
    let script = format!(
        "stty raw -echo; (while sleep 0.05; do stty size < /dev/tty; done) & \
         head -c {size} > /tmp/sshrust-paste; stty sane; kill %1; \
         seq 1 700000 | cmp - /tmp/sshrust-paste && echo COLLAGE-$((1+1)) || echo COLLAGE-RATE\r"
    );
    commands.send(Command::Write(script.into_bytes())).unwrap();
    // Première taille affichée = le terminal est déjà en mode brut : le collage peut partir.
    output.clear();
    read_until(b"40 120", &mut output).await;
    let start = Instant::now();
    commands.send(Command::Write(paste)).unwrap();
    commands.send(Command::Resize(130, 50)).unwrap();
    output.clear();
    read_until(b"COLLAGE-", &mut output).await;
    read_until(b"\n", &mut output).await;
    let elapsed = start.elapsed();
    let text = String::from_utf8_lossy(&output);
    println!("collage de {:.1} Mo en {elapsed:.2?}", size as f64 / 1e6);
    assert!(text.contains("COLLAGE-2"), "collage abîmé :\n{text}");
    let resized = text.find("50 130").expect("nouvelle taille jamais vue");
    let finished = text.find("COLLAGE-2").unwrap();
    assert!(
        resized < finished,
        "la nouvelle taille doit être vue PENDANT le collage :\n{text}"
    );
    let _ = commands.send(Command::Close);
}
