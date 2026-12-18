//! Étape 20, bout en bout SANS fenêtre, sur le serveur de test : une vraie session écrit
//! son journal comme le fait la tâche de session (`session.rs` : copie de chaque paquet
//! reçu vers `SessionLog::write`). Le journal est lisible, sans aucune séquence ANSI, en
//! 0600, et un flot de 20 Mo n'est pas ralenti par l'écriture (débit mesuré avec et sans).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test log_docker -- --ignored --nocapture`

use std::time::{Duration, Instant};

use sshrust_app::session_log::{LogSpec, SessionLog};
use sshrust_app::theme::Theme;
use sshrust_core::{Auth, HostKeyPolicy, Session, Shell, ShellEvent, Target, Zeroizing};
use sshrust_terminal::Engine;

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

fn spec(name: &str) -> LogSpec {
    let dir = std::env::temp_dir().join(format!("sshrust-log-docker-{}", std::process::id()));
    LogSpec {
        path: dir.join(name),
        timestamps: true,
        max_bytes: 500 * 1024 * 1024,
        full_screen: "[plein écran]".into(),
        lost: "[perdus : {count}]".into(),
    }
}

/// Une session de test : shell et moteur (qui répond aux questions du serveur, comme l'app).
struct Term {
    session: Session,
    shell: Shell,
    engine: Engine,
}

impl Term {
    async fn open() -> Self {
        let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
        let session = Session::connect(&target(), &auth).await.expect("connexion");
        let shell = session.open_shell(120, 40).await.expect("shell");
        let engine = Engine::new(120, 40, Theme::dark().terminal_palette());
        Self {
            session,
            shell,
            engine,
        }
    }

    /// Lit la sortie (copiée dans le journal s'il y en a un) jusqu'à ce que `done(écran)`
    /// soit vrai.
    async fn wait(
        &mut self,
        log: Option<&SessionLog>,
        what: &str,
        done: impl Fn(&[String]) -> bool,
    ) {
        let Self { shell, engine, .. } = self;
        let lines = |engine: &Engine| {
            let s = engine.snapshot();
            (0..s.rows).map(|r| s.row_text(r)).collect::<Vec<_>>()
        };
        let found = tokio::time::timeout(Duration::from_secs(120), async {
            while !done(&lines(engine)) {
                match shell.next_event().await {
                    Some(ShellEvent::Output(bytes)) => {
                        if let Some(log) = log {
                            log.write(&bytes);
                        }
                        engine.feed(&bytes);
                        let replies = engine.take_replies();
                        if !replies.is_empty() {
                            shell.write(&replies).await.unwrap();
                        }
                    }
                    other => panic!("shell fermé : {other:?}"),
                }
            }
        })
        .await;
        if found.is_err() {
            panic!(
                "délai dépassé pour « {what} »\n{}",
                lines(engine).join("\n")
            );
        }
    }

    async fn prompt(&mut self, log: Option<&SessionLog>) {
        self.wait(log, "invite", |l| l.iter().any(|l| l.ends_with('$')))
            .await;
    }
}

fn has(lines: &[String], text: &str) -> bool {
    lines.iter().any(|l| l == text)
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_real_session_is_logged_as_plain_private_text() {
    let spec = spec("session.log");
    let _ = std::fs::remove_file(&spec.path);
    let mut term = Term::open().await;
    let log = SessionLog::start(&spec).expect("journal");
    term.prompt(Some(&log)).await;
    // Couleurs (ls, printf), écran plein (vim), puis une commande après.
    term.shell
        .write(b"clear; ls --color=always -d / /tmp; printf '\\033[1;31mROUGE\\033[0m\\n'\r")
        .await
        .unwrap();
    term.wait(Some(&log), "ROUGE", |l| has(l, "ROUGE")).await;
    term.shell.write(b"vim -u NONE\r").await.unwrap();
    term.wait(Some(&log), "vim", |l| {
        l.iter().filter(|l| l.starts_with('~')).count() > 10
    })
    .await;
    term.shell.write(b":q!\r").await.unwrap();
    // vim jette ce qui est tapé pendant sa fermeture : attendre l'invite du shell.
    term.wait(Some(&log), "retour au shell", |l| {
        !l.iter().any(|l| l.starts_with('~'))
            && l.iter()
                .rev()
                .find(|l| !l.is_empty())
                .is_some_and(|l| l.ends_with('$'))
    })
    .await;
    term.shell.write(b"echo FIN-$((40+2))\r").await.unwrap();
    term.wait(Some(&log), "FIN-42", |l| has(l, "FIN-42")).await;
    let _ = term.session.disconnect().await;
    tokio::task::spawn_blocking(move || log.close())
        .await
        .unwrap();

    let bytes = std::fs::read(&spec.path).unwrap();
    let text = String::from_utf8(bytes.clone()).expect("UTF-8");
    println!("--- journal ---\n{text}---");
    assert!(!bytes.contains(&0x1b), "aucun octet ESC");
    // « [2026-12-15 14:03:22] … » sur chaque ligne.
    let bodies: Vec<String> = text
        .lines()
        .map(|l| {
            assert!(l.len() >= 22 && l.starts_with('['), "horodatage : {l:?}");
            l[22..].to_owned()
        })
        .collect();
    assert!(has(&bodies, "ROUGE"), "{bodies:?}");
    assert!(has(&bodies, "/  /tmp"), "{bodies:?}");
    assert!(has(&bodies, "[plein écran]"), "{bodies:?}");
    assert!(has(&bodies, "FIN-42"), "{bodies:?}");
    assert!(
        !bodies.iter().any(|l| l.starts_with('~')),
        "rien de vim : {bodies:?}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&spec.path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

/// 20 Mo de texte (200 000 lignes de 100 caractères) affichés par le serveur.
const FLOOD: &[u8] =
    b"clear; head -c 20000000 /dev/zero | tr '\\0' x | fold -w 100; echo FLOOD-$((1+1))\r";

/// Durée de réception du flot, avec ou sans journal. Sans moteur pendant le flot (il est
/// sur le fil d'interface dans l'app) : seul le coût du journal pour la tâche de session
/// est mesuré.
async fn flood(log: Option<&SessionLog>) -> Duration {
    let mut term = Term::open().await;
    term.prompt(log).await;
    term.shell.write(FLOOD).await.unwrap();
    let start = Instant::now();
    // La dernière ligne de `fold` n'a pas de saut de ligne : « xxx…FLOOD-2 ».
    let marker = b"xFLOOD-2";
    let mut tail: Vec<u8> = Vec::new();
    tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            match term.shell.next_event().await {
                Some(ShellEvent::Output(bytes)) => {
                    if let Some(log) = log {
                        log.write(&bytes);
                    }
                    tail.extend_from_slice(&bytes);
                    if tail.windows(marker.len()).any(|w| w == marker) {
                        return;
                    }
                    tail.drain(..tail.len().saturating_sub(marker.len()));
                }
                other => panic!("shell fermé : {other:?}"),
            }
        }
    })
    .await
    .expect("délai dépassé pour la fin du flot");
    let elapsed = start.elapsed();
    let _ = term.session.disconnect().await;
    elapsed
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_twenty_megabyte_flood_is_not_slowed_down_by_the_log() {
    let without = flood(None).await;
    let spec = spec("flood.log");
    let _ = std::fs::remove_file(&spec.path);
    let log = SessionLog::start(&spec).expect("journal");
    let with = flood(Some(&log)).await;
    let closing = Instant::now();
    tokio::task::spawn_blocking(move || log.close())
        .await
        .unwrap();
    let close_time = closing.elapsed();
    let size = std::fs::metadata(&spec.path).unwrap().len();
    println!(
        "flot de 20 Mo : sans journal {without:.2?}, avec journal {with:.2?} ; \
         fin d'écriture {close_time:.2?} ; journal {:.1} Mo",
        size as f64 / 1e6
    );
    // Le journal ne freine pas la réception (marge pour le bruit du Pi).
    assert!(
        with.as_secs_f64() < without.as_secs_f64() * 1.5 + 0.5,
        "{with:?} contre {without:?}"
    );
    let text = std::fs::read_to_string(&spec.path).unwrap();
    let full = text
        .lines()
        .filter(|l| l.contains(&"x".repeat(100)))
        .count();
    let lost = text.lines().any(|l| l.contains("[perdus : "));
    println!("lignes complètes : {full} / 200000 ; perte signalée : {lost}");
    assert!(full == 200_000 || lost, "ni tout, ni perte signalée");
}
