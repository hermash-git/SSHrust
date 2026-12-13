//! Bout en bout SANS fenêtre : vraie session SSH → moteur → touches via `encode_key`.
//! Prouve la chaîne complète (taille du PTY, TERM, écran alternatif, mode curseur applicatif,
//! réponses du terminal).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-terminal --test vim_docker -- --ignored --nocapture`

use std::time::Duration;

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Modifiers};
use sshrust_core::{Auth, HostKeyPolicy, Session, Shell, ShellEvent, Target, Zeroizing};
use sshrust_terminal::{
    Engine, MouseAction, MouseButton, MouseTracking, Palette, Rgb, Screen, encode_key,
    encode_mouse, encode_paste,
};

const COLS: usize = 90;
const ROWS: usize = 26;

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
    Palette {
        foreground: Rgb::new(232, 236, 244),
        background: Rgb::new(7, 10, 16),
        cursor: Rgb::new(45, 212, 191),
        selection: Rgb::new(18, 51, 47),
        search_match: Rgb::new(58, 47, 18),
        search_focus: Rgb::new(251, 191, 36),
        search_focus_text: Rgb::new(7, 10, 16),
        ansi: [Rgb::new(128, 128, 128); 16],
    }
}

struct Term {
    shell: Shell,
    engine: Engine,
}

impl Term {
    /// Lit la sortie jusqu'à ce que `done(écran)` soit vrai (échec après 10 s).
    async fn wait_for(&mut self, what: &str, done: impl Fn(&Screen) -> bool) {
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            while !done(&self.engine.snapshot()) {
                match self.shell.next_event().await {
                    Some(ShellEvent::Output(bytes)) => {
                        self.engine.feed(&bytes);
                        let replies = self.engine.take_replies();
                        if !replies.is_empty() {
                            self.shell.write(&replies).await.unwrap();
                        }
                    }
                    other => panic!("shell fermé pendant « {what} » : {other:?}"),
                }
            }
        })
        .await;
        if result.is_err() {
            panic!(
                "délai dépassé pour « {what} »\n{}",
                dump(&self.engine.snapshot())
            );
        }
    }

    async fn key(&mut self, key: Key, text: Option<&str>) {
        let bytes = encode_key(&key, Modifiers::empty(), text, self.engine.input_mode())
            .expect("la touche doit produire des octets");
        self.shell.write(&bytes).await.unwrap();
    }

    async fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            match c {
                '\r' => self.key(Key::Named(Named::Enter), None).await,
                ' ' => self.key(Key::Named(Named::Space), Some(" ")).await,
                _ => self.key(Key::Character(s.as_str().into()), Some(&s)).await,
            }
        }
    }
}

fn dump(screen: &Screen) -> String {
    (0..screen.rows)
        .map(|r| format!("|{}", screen.row_text(r)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn contains(screen: &Screen, needle: &str) -> bool {
    (0..screen.rows).any(|r| screen.row_text(r).contains(needle))
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn vim_round_trip_through_engine() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut t = Term {
        shell,
        engine: Engine::new(COLS, ROWS, palette()),
    };

    t.wait_for("prompt", |s| contains(s, "$")).await;
    t.type_text("rm -f /tmp/sshrust.txt; stty size; echo T=$TERM\r")
        .await;
    t.wait_for("stty", |s| contains(s, "T=xterm-256color"))
        .await;
    assert!(contains(&t.engine.snapshot(), &format!("{ROWS} {COLS}")));

    // vim : écran alternatif + mode curseur applicatif.
    t.type_text("vim /tmp/sshrust.txt\r").await;
    t.wait_for("vim", |s| s.row_text(1).starts_with('~')).await;
    assert!(t.engine.input_mode().app_cursor, "vim doit activer DECCKM");

    t.type_text("iBonjour SSHRUST").await;
    t.key(Key::Named(Named::Escape), None).await;
    t.wait_for("texte saisi", |s| s.row_text(0) == "Bonjour SSHRUST")
        .await;

    // Flèche gauche (encodée ESC O D) puis `x` : supprime le « R » avant le « T » final.
    t.key(Key::Named(Named::ArrowLeft), None).await;
    t.type_text("x").await;
    t.wait_for("flèche + x", |s| s.row_text(0) == "Bonjour SSHRUT")
        .await;

    t.type_text(":wq\r").await;
    t.wait_for("retour au shell", |s| !s.row_text(1).starts_with('~'))
        .await;
    t.type_text("cat /tmp/sshrust.txt\r").await;
    t.wait_for("cat", |s| {
        (0..s.rows).any(|r| s.row_text(r) == "Bonjour SSHRUT")
    })
    .await;
    assert!(
        !t.engine.input_mode().app_cursor,
        "DECCKM désactivé en quittant vim"
    );

    println!("{}", dump(&t.engine.snapshot()));

    t.type_text("exit\r").await;
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match t.shell.next_event().await {
                Some(ShellEvent::Output(bytes)) => t.engine.feed(&bytes),
                Some(ShellEvent::Closed { exit_status, .. }) => return exit_status,
                None => return None,
            }
        }
    })
    .await
    .expect("fermeture");
    assert_eq!(closed, Some(0));
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn bracketed_paste_round_trip() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut t = Term {
        shell,
        engine: Engine::new(COLS, ROWS, palette()),
    };
    t.wait_for("prompt", |s| contains(s, "$")).await;
    assert!(
        t.engine.input_mode().bracketed_paste,
        "le shell (readline) doit activer le collage encadré"
    );

    // Collage multiligne avec une fausse fin de collage injectée : rien ne doit s'exécuter
    // avant la touche Entrée.
    let pasted = encode_paste("echo \"A$((40+2))\x1b[201~\necho PIEGE\"", true);
    t.shell.write(&pasted).await.unwrap();
    t.wait_for("texte collé affiché", |s| contains(s, "echo PIEGE"))
        .await;
    assert!(
        !contains(&t.engine.snapshot(), "A42"),
        "exécuté avant Entrée !"
    );

    t.key(Key::Named(Named::Enter), None).await;
    t.wait_for("exécution", |s| {
        (0..s.rows).any(|r| s.row_text(r) == "A42[201~")
    })
    .await;
    println!("{}", dump(&t.engine.snapshot()));
    session.disconnect().await.unwrap();
}

/// Le curseur est sur une invite du shell (ligne terminée par `$`) : on peut taper.
fn at_prompt(screen: &Screen) -> bool {
    screen
        .cursor
        .is_some_and(|c| screen.row_text(c.row).trim_end().ends_with('$'))
}

impl Term {
    /// Clic gauche (appui + relâchement) sur la cellule (`row`, `col`), encodé comme le fait
    /// l'application à partir du protocole demandé par le programme distant.
    async fn click(&mut self, row: usize, col: usize) {
        let protocol = self.engine.input_mode().mouse;
        for action in [
            MouseAction::Press(MouseButton::Left),
            MouseAction::Release(MouseButton::Left),
        ] {
            let bytes = encode_mouse(action, col, row, Modifiers::empty(), protocol)
                .expect("la souris doit être demandée par le programme");
            self.shell.write(&bytes).await.unwrap();
        }
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn mouse_reaches_vim_tmux_and_htop() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut t = Term {
        shell,
        engine: Engine::new(COLS, ROWS, palette()),
    };
    t.wait_for("prompt", |s| contains(s, "$")).await;

    // vim avec la souris : un clic sur la 4e ligne, 3e colonne, puis `x` doit y supprimer
    // le caractère — preuve que le rapport souris est compris par vim.
    t.type_text("printf 'aaaa\\nbbbb\\ncccc\\ndXdd\\n' > /tmp/souris.txt\r")
        .await;
    t.type_text("vim -N -u NONE -c 'set mouse=a ttymouse=sgr' /tmp/souris.txt\r")
        .await;
    t.wait_for("vim", |s| s.row_text(3) == "dXdd").await;
    t.wait_for("souris demandée par vim", |s| s.mouse_tracking)
        .await;
    assert_ne!(t.engine.input_mode().mouse.tracking, MouseTracking::Off);
    t.click(3, 1).await;
    t.type_text("x").await;
    t.wait_for("clic + x dans vim", |s| s.row_text(3) == "ddd")
        .await;
    t.type_text(":q!\r").await;
    t.wait_for("retour au shell", |s| !s.mouse_tracking && at_prompt(s))
        .await;

    // tmux et htop activent eux aussi le suivi de la souris.
    t.type_text("printf 'set -g mouse on\\n' > /tmp/tmux-souris.conf\r")
        .await;
    t.type_text("tmux -f /tmp/tmux-souris.conf new -s souris\r")
        .await;
    t.wait_for("souris demandée par tmux", |s| s.mouse_tracking)
        .await;
    t.type_text("tmux kill-server\r").await;
    t.wait_for("tmux fermé", |s| !s.mouse_tracking && at_prompt(s))
        .await;

    t.type_text("htop\r").await;
    t.wait_for("souris demandée par htop", |s| s.mouse_tracking)
        .await;
    t.type_text("q").await;
    t.wait_for("htop fermé", |s| !s.mouse_tracking).await;
    println!("{}", dump(&t.engine.snapshot()));
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn search_finds_server_output_in_ten_thousand_lines() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut t = Term {
        shell,
        engine: Engine::new(COLS, ROWS, palette()),
    };
    t.wait_for("prompt", |s| contains(s, "$")).await;
    // 10 000 lignes, dont une seule contient le mot cherché (la commande tapée ne le
    // contient pas : il est construit par le shell).
    t.type_text("seq 1 10000 | sed 's/^4321$/aig''uille/'\r")
        .await;
    t.wait_for("fin de seq", |s| contains(s, "10000") && at_prompt(s))
        .await;
    assert!(t.engine.snapshot().history_size >= 9_000);
    let status = t.engine.search("aiguille");
    assert_eq!((status.current, status.total), (Some(1), 1), "{status:?}");
    let screen = t.engine.snapshot();
    assert!(screen.display_offset > 0, "la vue doit remonter");
    assert!(contains(&screen, "aiguille"), "{}", dump(&screen));
    assert!(contains(&screen, "4320"), "{}", dump(&screen));
    // Un nombre présent plusieurs fois : 777, 1777, 2777… 7770…7779, 9777…
    let status = t.engine.search("777");
    assert!(status.total > 10, "{status:?}");
    let first = status.current;
    assert_ne!(t.engine.search_step(true).current, first);
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn links_sent_by_the_server_are_found() {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session
        .open_shell(COLS as u32, ROWS as u32)
        .await
        .expect("shell");
    let mut t = Term {
        shell,
        engine: Engine::new(COLS, ROWS, palette()),
    };
    t.wait_for("prompt", |s| contains(s, "$")).await;
    t.type_text("clear\r").await;
    t.wait_for("écran vide", |s| {
        at_prompt(s) && s.cursor.is_some_and(|c| c.row == 0)
    })
    .await;
    // Lien OSC 8 (texte « documentation »), adresse en clair, puis lien file:// refusé.
    t.type_text(
        "printf '\\033]8;;https://example.org/osc8\\033\\\\documentation\\033]8;;\\033\\\\\\n\
         voir https://example.org/clair.\\n\
         \\033]8;;file:///etc/passwd\\033\\\\local\\033]8;;\\033\\\\\\n'\r",
    )
    .await;
    t.wait_for("liens affichés", |s| contains(s, "local") && at_prompt(s))
        .await;
    let screen = t.engine.snapshot();
    let row_of = |needle: &str| {
        (0..screen.rows)
            .find(|&r| screen.row_text(r).starts_with(needle))
            .unwrap_or_else(|| panic!("{needle} absent :\n{}", dump(&screen)))
    };
    let (osc, plain, local) = (row_of("documentation"), row_of("voir "), row_of("local"));
    assert_eq!(
        t.engine.hover_link(osc, 3),
        Some("https://example.org/osc8")
    );
    assert_eq!(
        t.engine.hover_link(plain, 10),
        Some("https://example.org/clair")
    );
    assert_eq!(t.engine.hover_link(local, 2), None);
}
