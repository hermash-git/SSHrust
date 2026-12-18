//! Étape 19, bout en bout SANS fenêtre, sur le serveur de test : les octets qu'envoie un
//! bouton (`encode_snippet`, comme `Tab::send_snippet`) s'exécutent dans une vraie session,
//! et vim suit la hauteur quand la barre est masquée puis réaffichée (la barre prend
//! 2 lignes en 900 px : 40 → 38, voir `grid_leaves_room_for_bars_and_padding`).
//! Le routage du clic vers la seule session affichée est testé dans `buttons::tests`.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test buttons_docker -- --ignored --nocapture`

use std::time::Duration;

use sshrust_app::theme::Theme;
use sshrust_core::{Auth, HostKeyPolicy, Session, Shell, ShellEvent, Target, Zeroizing};
use sshrust_terminal::{Engine, Screen, encode_snippet};

const COLS: usize = 100;
/// Hauteur avec la barre, puis sans.
const WITH_BAR: usize = 38;
const WITHOUT_BAR: usize = 40;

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

/// Lit la sortie jusqu'à ce que `done(écran)` soit vrai (échec après 10 s).
async fn wait_for(
    shell: &mut Shell,
    engine: &mut Engine,
    what: &str,
    done: impl Fn(&Screen) -> bool,
) {
    if !try_wait(shell, engine, what, Duration::from_secs(10), done).await {
        panic!(
            "délai dépassé pour « {what} »\n{}",
            lines(&engine.snapshot()).join("\n")
        );
    }
}

/// Comme [`wait_for`], mais renvoie faux après `delay` au lieu d'échouer.
async fn try_wait(
    shell: &mut Shell,
    engine: &mut Engine,
    what: &str,
    delay: Duration,
    done: impl Fn(&Screen) -> bool,
) -> bool {
    tokio::time::timeout(delay, async {
        while !done(&engine.snapshot()) {
            match shell.next_event().await {
                Some(ShellEvent::Output(bytes)) => {
                    engine.feed(&bytes);
                    let replies = engine.take_replies();
                    if !replies.is_empty() {
                        shell.write(&replies).await.unwrap();
                    }
                }
                other => panic!("shell fermé pendant « {what} » : {other:?}"),
            }
        }
    })
    .await
    .is_ok()
}

/// Masquer ou réafficher la barre : nouvelle taille au moteur et au serveur (`Tab::resize`).
async fn resize(shell: &mut Shell, engine: &mut Engine, rows: usize) {
    engine.resize(COLS, rows);
    shell.resize(COLS as u32, rows as u32).await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_button_runs_in_a_real_session_and_vim_follows_the_bar() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let mut shell = session
        .open_shell(COLS as u32, WITH_BAR as u32)
        .await
        .expect("shell");
    let mut engine = Engine::new(COLS, WITH_BAR, Theme::dark().terminal_palette());
    wait_for(&mut shell, &mut engine, "invite", |s| {
        lines(s).iter().any(|l| l.contains('$'))
    })
    .await;

    // Bouton « exécuter » : la commande part avec Entrée.
    shell
        .write(&encode_snippet("echo BOUTON-$((6*7))", true))
        .await
        .unwrap();
    wait_for(&mut shell, &mut engine, "bouton exécuté", |s| {
        lines(s).iter().any(|l| l == "BOUTON-42")
    })
    .await;
    // Snippet de plusieurs lignes : chaque ligne s'exécute.
    shell
        .write(&encode_snippet("cd /tmp\npwd", true))
        .await
        .unwrap();
    wait_for(&mut shell, &mut engine, "plusieurs lignes", |s| {
        lines(s).iter().any(|l| l == "/tmp")
    })
    .await;
    // Bouton sans « exécuter » : la commande attend Entrée dans le shell.
    shell
        .write(&encode_snippet("echo ATTENTE-$((1+1))", false))
        .await
        .unwrap();
    wait_for(&mut shell, &mut engine, "commande en attente", |s| {
        lines(s)
            .iter()
            .any(|l| l.ends_with("echo ATTENTE-$((1+1))"))
    })
    .await;
    assert!(!lines(&engine.snapshot()).iter().any(|l| l == "ATTENTE-2"));
    shell.write(b"\r").await.unwrap();
    wait_for(&mut shell, &mut engine, "Entrée tapée", |s| {
        lines(s).iter().any(|l| l == "ATTENTE-2")
    })
    .await;

    // vim avec la barre, puis barre masquée et réaffichée : vim suit la hauteur.
    shell.write(b"clear; vim -u NONE\r").await.unwrap();
    wait_for(&mut shell, &mut engine, "vim", |s| {
        lines(s).iter().filter(|l| l.starts_with('~')).count() == WITH_BAR - 2
    })
    .await;
    for rows in [WITHOUT_BAR, WITH_BAR] {
        resize(&mut shell, &mut engine, rows).await;
        let expected = format!("LIGNES={rows}");
        // vim redessine après le SIGWINCH : un `:echo` tapé avant ce redessin peut être
        // effacé par lui, d'où quelques essais.
        let mut shown = false;
        for _ in 0..5 {
            shell.write(b":echo 'LIGNES=' . &lines\r").await.unwrap();
            shown = try_wait(
                &mut shell,
                &mut engine,
                &expected,
                Duration::from_secs(2),
                |s| {
                    s.row_text(rows - 1).starts_with(&expected)
                        && lines(s).iter().filter(|l| l.starts_with('~')).count() == rows - 2
                },
            )
            .await;
            if shown {
                break;
            }
        }
        assert!(
            shown,
            "vim n'a pas suivi {rows} lignes\n{}",
            lines(&engine.snapshot()).join("\n")
        );
    }
    shell.write(b":q!\r").await.unwrap();
    let _ = session.disconnect().await;
}
