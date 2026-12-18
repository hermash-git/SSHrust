//! Étape 21, bout en bout SANS fenêtre, sur le serveur de test : quatre sessions en 2×2,
//! chacune à la taille de SON volet (calculée comme l'app : `Panes::session_area` puis
//! `session_grid`), vim correct dans chacune avant et après un déplacement des séparateurs,
//! puis une commande tapée une fois et partie dans les quatre (touches encodées pour chaque
//! terminal, comme `Tab::type_key`). Le routage dans l'app est testé dans `panes::tests`.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test panes_docker -- --ignored --nocapture`

use std::time::Duration;

use iced::keyboard::{Key, Modifiers, key::Named};
use iced::widget::pane_grid::Axis;
use sshrust_app::app::{WINDOW, page_area, session_grid};
use sshrust_app::panes::Panes;
use sshrust_app::settings::Settings;
use sshrust_app::theme::Theme;
use sshrust_core::{Auth, HostKeyPolicy, Session, Shell, ShellEvent, Target, Zeroizing};
use sshrust_terminal::{Engine, Screen, encode_key};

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

struct Term {
    _session: Session,
    shell: Shell,
    engine: Engine,
}

impl Term {
    async fn open((cols, rows): (usize, usize)) -> Self {
        let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
        let session = Session::connect(&target(), &auth).await.expect("connexion");
        let shell = session
            .open_shell(cols as u32, rows as u32)
            .await
            .expect("shell");
        let engine = Engine::new(cols, rows, Theme::dark().terminal_palette());
        let mut term = Self {
            _session: session,
            shell,
            engine,
        };
        term.wait("invite", |s| lines(s).iter().any(|l| l.contains('$')))
            .await;
        term
    }

    /// Lit la sortie jusqu'à ce que `done(écran)` soit vrai (échec après 20 s).
    async fn wait(&mut self, what: &str, done: impl Fn(&Screen) -> bool) {
        let result = tokio::time::timeout(Duration::from_secs(20), async {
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
                lines(&self.engine.snapshot()).join("\n")
            );
        }
    }

    async fn resize(&mut self, (cols, rows): (usize, usize)) {
        self.engine.resize(cols, rows);
        self.shell.resize(cols as u32, rows as u32).await.unwrap();
    }

    /// `stty size` dans le shell : « lignes colonnes ».
    async fn check_size(&mut self, (cols, rows): (usize, usize)) {
        self.shell.write(b"clear; stty size\r").await.unwrap();
        let expected = format!("{rows} {cols}");
        self.wait(&format!("stty size = {expected}"), |s| {
            lines(s).contains(&expected)
        })
        .await;
    }

    /// vim plein écran : une ligne de `~` par ligne libre (même mesure que `buttons_docker`).
    async fn check_vim(&mut self, rows: usize) {
        self.wait(&format!("vim sur {rows} lignes"), |s| {
            lines(s).iter().filter(|l| l.starts_with('~')).count() == rows - 2
        })
        .await;
    }
}

/// Grilles des sessions 1 à 4 dans leurs volets.
fn grids(panes: &Panes) -> Vec<(usize, usize)> {
    let theme = Theme::dark();
    let metrics =
        sshrust_app::fonts::terminal_metrics(f32::from(Settings::default().terminal_font_size));
    let area = page_area(WINDOW, &theme);
    (1..=4)
        .map(|tab| {
            let size = panes.session_area(area, tab).expect("session affichée");
            session_grid(size, &theme, &metrics, false)
        })
        .collect()
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn four_panes_resize_together_and_shared_typing_reaches_all() {
    // 2×2 : 1 | 2 en haut, 3 | 4 en bas.
    let mut panes = Panes::new(Some(1));
    assert!(panes.split(Axis::Vertical, Some(2)));
    panes.focus = panes.pane_of(1).unwrap();
    assert!(panes.split(Axis::Horizontal, Some(3)));
    panes.focus = panes.pane_of(2).unwrap();
    assert!(panes.split(Axis::Horizontal, Some(4)));
    let sizes = grids(&panes);
    println!("volets : {sizes:?}");

    let mut terms = Vec::new();
    for size in &sizes {
        terms.push(Term::open(*size).await);
    }
    for (term, size) in terms.iter_mut().zip(&sizes) {
        term.check_size(*size).await;
        term.shell.write(b"clear; vim -u NONE\r").await.unwrap();
        term.check_vim(size.1).await;
    }

    // Séparateurs déplacés : chaque session reçoit la taille de son nouveau volet.
    let splits: Vec<_> = panes.grid.layout().splits().copied().collect();
    for (split, ratio) in splits.into_iter().zip([0.3, 0.65, 0.4]) {
        panes.grid.resize(split, ratio);
    }
    let resized = grids(&panes);
    println!("après déplacement : {resized:?}");
    assert_ne!(sizes, resized);
    for (term, size) in terms.iter_mut().zip(&resized) {
        term.resize(*size).await;
        term.check_vim(size.1).await;
    }
    for (term, size) in terms.iter_mut().zip(&resized) {
        term.shell.write(b"\x1b:q!\r").await.unwrap();
        // vim jette la saisie anticipée en quittant : attendre l'invite.
        term.wait("retour au shell", |s| {
            let l = lines(s);
            !l.iter().any(|l| l.starts_with('~'))
                && l.iter()
                    .rev()
                    .find(|l| !l.is_empty())
                    .is_some_and(|l| l.ends_with('$'))
        })
        .await;
        term.check_size(*size).await;
    }

    // Saisie partagée : chaque touche encodée pour CHAQUE terminal, envoyée aux quatre.
    let typed = "echo VOLETS-$((20+1))";
    let keys: Vec<(Key, Option<String>)> = typed
        .chars()
        .map(|c| (Key::Character(c.to_string().into()), Some(c.to_string())))
        .chain([(Key::Named(Named::Enter), None)])
        .collect();
    for (key, text) in &keys {
        for term in &mut terms {
            let mode = term.engine.input_mode();
            let bytes =
                encode_key(key, Modifiers::empty(), text.as_deref(), mode).expect("touche encodée");
            term.shell.write(&bytes).await.unwrap();
        }
    }
    for (n, term) in terms.iter_mut().enumerate() {
        term.wait(
            &format!("commande partagée dans le volet {}", n + 1),
            |s| lines(s).iter().any(|l| l == "VOLETS-21"),
        )
        .await;
    }
}
