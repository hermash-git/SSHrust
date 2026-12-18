//! Étape 25, bout en bout SANS fenêtre, sur le serveur de test : `sudo -k; sudo true` passe
//! avec un mot de passe enregistré, tapé à la demande comme le fait l'onglet
//! (`passwords::cursor_line` → `proposal` → geste → `encode`), sans jamais apparaître à
//! l'écran, dans le journal de session ni en clair dans `hosts.toml`.
//!
//! Le conteneur Pi n'a pas de vrai `sudo` : `docker/sudo/fake-sudo` (copié en
//! `~/sshtest/tools/bin/sudo`, dans le `PATH` des sessions de test) imite son invite sans
//! écho, ses 3 essais et `sudo -k`. L'image Docker de référence a un vrai sudo.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test passwords_docker -- --ignored --nocapture`

use std::time::Duration;

use sshrust_app::passwords::{cursor_line, encode, proposal};
use sshrust_app::session_log::{LogSpec, SessionLog};
use sshrust_app::theme::Theme;
use sshrust_core::{
    Auth, Host, HostAuth, HostKeyPolicy, HostStore, Session, SessionPassword, Shell, ShellEvent,
    Target, Zeroizing,
};
use sshrust_terminal::{Engine, Screen};

/// Mot de passe jetable du serveur de test (et du faux sudo).
const PASSWORD: &str = "sshrust-test";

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
    session: Session,
    shell: Shell,
    engine: Engine,
    log: Option<SessionLog>,
}

impl Term {
    /// Lit la sortie (copiée dans le journal) jusqu'à ce que `done(écran)` soit vrai.
    async fn wait(&mut self, what: &str, done: impl Fn(&Screen) -> bool) {
        let Self {
            shell, engine, log, ..
        } = self;
        let found = tokio::time::timeout(Duration::from_secs(60), async {
            while !done(&engine.snapshot()) {
                match shell.next_event().await {
                    Some(ShellEvent::Output(bytes)) => {
                        if let Some(log) = log.as_ref() {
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
                lines(&engine.snapshot()).join("\n")
            );
        }
    }

    /// Attend une invite de mot de passe sur la ligne du curseur ; renvoie le mot de passe
    /// proposé (rang dans `passwords`).
    async fn proposal(&mut self, passwords: &[SessionPassword]) -> usize {
        self.wait("invite de mot de passe", |s| {
            cursor_line(s).is_some_and(|l| proposal(&l, passwords).is_some())
        })
        .await;
        let line = cursor_line(&self.engine.snapshot()).unwrap();
        println!("invite repérée : {line:?}");
        proposal(&line, passwords).unwrap()
    }

    /// Le geste de l'utilisateur : les octets de `encode`, comme `Tab::send_password`.
    async fn type_password(&mut self, secret: &str) {
        let bytes = encode(secret, true);
        self.shell.write(&bytes).await.unwrap();
    }
}

fn starts(s: &Screen, text: &str) -> bool {
    lines(s).iter().any(|l| l.starts_with(text))
}

fn has(s: &Screen, text: &str) -> bool {
    lines(s).iter().any(|l| l.contains(text))
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn sudo_passes_with_a_saved_password_typed_on_demand() {
    let dir = std::env::temp_dir().join(format!("sshrust-passwords-docker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    // Le mot de passe « sudo » de l'hôte, enregistré : son nom et son invite seulement.
    let mut store = HostStore::load(dir.join("hosts.toml")).unwrap();
    let host_id = store.upsert(Host {
        passwords: vec![SessionPassword {
            id: 0,
            name: "sudo".into(),
            prompt: String::new(),
            enter: true,
        }],
        id: 0,
        name: "serveur de test".into(),
        address: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        auth: HostAuth::Password,
        group: None,
        tags: Vec::new(),
        fingerprint: None,
        last_connected: None,
        tunnels: Vec::new(),
        jump: None,
        import_jump: None,
        highlights: Vec::new(),
        buttons: Vec::new(),
        log: false,
        color: None,
        actions: Vec::new(),
        protocol: Default::default(),
        serial: None,
    });
    store.save().expect("hosts.toml");
    let passwords = store.get(host_id).unwrap().passwords.clone();
    assert_ne!(passwords[0].id, 0);
    // Dans l'app, le secret va dans le trousseau (chiffré, vérifié par les tests du coffre).
    let secret = Zeroizing::new(PASSWORD.to_owned());

    let spec = LogSpec {
        path: dir.join("session.log"),
        timestamps: false,
        max_bytes: 10 * 1024 * 1024,
        full_screen: "[plein écran]".into(),
        lost: "[perdus : {count}]".into(),
    };
    let auth = Auth::Password(Zeroizing::new(PASSWORD.into()));
    let session = Session::connect(&target(), &auth).await.expect("connexion");
    let shell = session.open_shell(100, 30).await.expect("shell");
    let mut term = Term {
        session,
        shell,
        engine: Engine::new(100, 30, Theme::dark().terminal_palette()),
        log: Some(SessionLog::start(&spec).expect("journal")),
    };
    term.wait("invite du shell", |s| {
        cursor_line(s).is_some_and(|l| l.ends_with('$'))
    })
    .await;
    term.shell
        .write(b"clear; command -v sudo; sudo -k; sudo true; echo code=$?\r")
        .await
        .unwrap();

    // 1er essai : mauvais mot de passe, puis la même invite est de nouveau repérée.
    assert_eq!(term.proposal(&passwords).await, 0);
    term.type_password("mauvais").await;
    term.wait("Sorry, try again.", |s| has(s, "Sorry, try again."))
        .await;
    assert_eq!(term.proposal(&passwords).await, 0);
    // 2e essai : le mot de passe enregistré.
    term.type_password(&secret).await;
    // Ligne de résultat (l'écho de la commande contient aussi « code= »).
    term.wait("code=", |s| starts(s, "code=")).await;
    let screen = term.engine.snapshot();
    println!("{}", lines(&screen).join("\n"));
    assert!(starts(&screen, "code=0"), "sudo accepté");
    assert!(!has(&screen, PASSWORD), "mot de passe jamais à l'écran");
    assert!(!has(&screen, "mauvais"), "aucune saisie affichée");

    // Retenu jusqu'à `sudo -k` : plus d'invite.
    term.shell
        .write(b"sudo true; echo again=$?\r")
        .await
        .unwrap();
    term.wait("again=", |s| starts(s, "again=")).await;
    assert!(starts(&term.engine.snapshot(), "again=0"));

    let log = term.log.take().unwrap();
    let _ = term.session.disconnect().await;
    tokio::task::spawn_blocking(move || log.close())
        .await
        .unwrap();
    let text = std::fs::read_to_string(&spec.path).unwrap();
    assert!(text.contains("code=0"), "{text}");
    assert!(!text.contains(PASSWORD), "mot de passe absent du journal");
    let hosts = std::fs::read_to_string(dir.join("hosts.toml")).unwrap();
    assert!(hosts.contains("name = \"sudo\""), "{hosts}");
    assert!(!hosts.contains(PASSWORD), "aucun secret dans hosts.toml");
    let _ = std::fs::remove_dir_all(&dir);
}
