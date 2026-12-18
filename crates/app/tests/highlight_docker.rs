//! Étape 18, bout en bout SANS fenêtre : vraie session SSH → moteur avec les préréglages de
//! surlignage → couleurs de l'écran. Sorties réelles (`ip a` du serveur) et simulées
//! (`show interfaces` Cisco envoyé par `cat`).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test highlight_docker -- --ignored --nocapture`

use std::time::Duration;

use sshrust_app::highlights::{Preset, engine_rules};
use sshrust_app::settings::Settings;
use sshrust_app::theme::Theme;
use sshrust_core::{
    Auth, HighlightColor, HostKeyPolicy, Session, Shell, ShellEvent, Target, Zeroizing,
};
use sshrust_terminal::{Engine, Palette, Rgb, Screen};

const COLS: usize = 110;
const ROWS: usize = 40;

const SHOW_INTERFACES: &str = include_str!("../../../docker/samples/show-interfaces.txt");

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

fn palette() -> Palette {
    Theme::dark().terminal_palette()
}

fn hl(color: HighlightColor) -> Rgb {
    palette().ansi[color.ansi_index()]
}

/// Lit la sortie jusqu'à ce que `done(écran)` soit vrai (échec après 10 s).
async fn wait_for(
    shell: &mut Shell,
    engine: &mut Engine,
    what: &str,
    done: impl Fn(&Screen) -> bool,
) {
    let result = tokio::time::timeout(Duration::from_secs(10), async {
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
    .await;
    if result.is_err() {
        let s = engine.snapshot();
        let text: Vec<String> = (0..s.rows).map(|r| s.row_text(r)).collect();
        panic!("délai dépassé pour « {what} »\n{}", text.join("\n"));
    }
}

/// Couleur du texte au début de chaque occurrence de `word` dans les lignes qui commencent
/// par `line_start` (pour ignorer l'écho de la commande).
fn colors(screen: &Screen, line_start: &str, word: &str) -> Vec<Rgb> {
    let mut out = Vec::new();
    for r in 0..screen.rows {
        let line = screen.row_text(r);
        if !line.trim_start().starts_with(line_start) {
            continue;
        }
        let mut from = 0;
        while let Some(i) = line[from..].find(word) {
            let col = line[..from + i].chars().count();
            out.push(screen.row(r)[col].fg);
            from += i + word.len();
        }
    }
    assert!(
        !out.is_empty(),
        "« {word} » introuvable (lignes « {line_start} »)"
    );
    out
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn presets_color_real_ip_a_and_show_interfaces() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let mut shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut engine = Engine::new(COLS, ROWS, palette());
    let settings = Settings {
        highlight_presets: Preset::ALL.to_vec(),
        ..Settings::default()
    };
    engine.set_highlights(&engine_rules(&[], &settings, &palette()));

    wait_for(&mut shell, &mut engine, "invite", |s| {
        (0..s.rows).any(|r| s.row_text(r).contains('$'))
    })
    .await;
    shell.write(b"clear; ip a; echo FIN-IP\r").await.unwrap();
    wait_for(&mut shell, &mut engine, "ip a", |s| {
        (0..s.rows).any(|r| s.row_text(r) == "FIN-IP")
    })
    .await;
    let s = engine.snapshot();
    let fg = palette().foreground;
    // Lignes « 1: lo: … » et « 2: eth0@… : … state UP ».
    assert_eq!(colors(&s, "2:", "eth0")[0], hl(HighlightColor::Blue));
    assert!(colors(&s, "2:", "UP").contains(&hl(HighlightColor::Green)));
    assert_eq!(
        colors(&s, "inet ", "127.0.0.1/8")[0],
        hl(HighlightColor::Magenta)
    );
    assert_eq!(
        colors(&s, "inet6", "::1/128")[0],
        hl(HighlightColor::Magenta)
    );
    assert_eq!(
        colors(&s, "link/loopback", "00:00:00:00:00:00")[0],
        hl(HighlightColor::Magenta)
    );
    assert_eq!(colors(&s, "valid_lft", "forever")[0], fg);

    // Sortie d'un équipement Cisco, envoyée telle quelle par le serveur.
    let command = format!(
        "clear; cat <<'FIN'\r{}FIN\r",
        SHOW_INTERFACES.replace('\n', "\r")
    );
    shell.write(command.as_bytes()).await.unwrap();
    wait_for(&mut shell, &mut engine, "show interfaces", |s| {
        (0..s.rows).any(|r| s.row_text(r).starts_with("Port-channel1 is up"))
    })
    .await;
    let s = engine.snapshot();
    assert_eq!(
        colors(&s, "GigabitEthernet0/1", "GigabitEthernet0/1")[0],
        hl(HighlightColor::Blue)
    );
    assert_eq!(colors(&s, "Gi0/2", "Gi0/2")[0], hl(HighlightColor::Blue));
    assert_eq!(
        colors(&s, "Gi0/2", "administratively")[0],
        hl(HighlightColor::Yellow)
    );
    assert_eq!(colors(&s, "Gi0/2", "(disabled)")[0], fg);
    assert_eq!(colors(&s, "Gi0/2", "disabled")[0], hl(HighlightColor::Red));
    assert_eq!(
        colors(&s, "0 input errors", "CRC")[0],
        hl(HighlightColor::Red)
    );
    assert_eq!(
        colors(&s, "Hardware", "aabb.cc00.0110")[0],
        hl(HighlightColor::Magenta)
    );
    assert_eq!(
        colors(&s, "Internet", "192.168.1.1/24")[0],
        hl(HighlightColor::Magenta)
    );
    assert_eq!(colors(&s, "Last input", "00:00:09")[0], fg);
    // Les octets ne sont pas modifiés : le texte affiché est celui de l'échantillon.
    assert!(
        (0..s.rows)
            .any(|r| s.row_text(r) == "Port-channel1 is up, line protocol is up (connected)")
    );
}
