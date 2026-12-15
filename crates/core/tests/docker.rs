//! Tests de bout en bout contre le serveur Docker local (`docker/compose.yml`).
//!
//! Ignorés par défaut. Lancement :
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test docker -- --ignored`

use std::path::PathBuf;
use std::time::Duration;

use sshrust_core::{
    Auth, CloseReason, Error, HostKeyPolicy, KnownHosts, Session, ShellEvent, Target, Zeroizing,
    key_needs_passphrase, probe_fingerprint, probe_host_key,
};

const PASSWORD: &str = "sshrust-test";
const KEY_PASSPHRASE: &str = "sshrust-key-pass";

fn fingerprint() -> String {
    std::env::var("SSHRUST_TEST_FP")
        .ok()
        .filter(|fp| !fp.is_empty())
        .expect("SSHRUST_TEST_FP absente ou vide : y mettre l'empreinte du conteneur (voir docker/README.md)")
}

fn target() -> Target {
    Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(fingerprint()),
    }
}

fn password(value: &str) -> Auth {
    Auth::Password(Zeroizing::new(value.into()))
}

fn key(passphrase: Option<&str>) -> Auth {
    Auth::Key {
        path: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docker/test_key"),
        passphrase: passphrase.map(|p| Zeroizing::new(p.into())),
    }
}

/// Exécute `script` dans un shell `cols`×`rows` (après un éventuel redimensionnement)
/// et renvoie la sortie complète et le code de sortie.
async fn run_shell(
    auth: &Auth,
    size: (u32, u32),
    resize: Option<(u32, u32)>,
    script: &str,
) -> (String, Option<u32>) {
    let session = Session::connect(&target(), auth).await.expect("connexion");
    // Algorithmes négociés remontés par `kex_done` (barre d'état de l'application).
    let algorithms = session.algorithms().expect("algorithmes négociés");
    assert_eq!(algorithms.host_key, "ssh-ed25519");
    assert!(!algorithms.cipher.is_empty());
    // Serveur de test : un échange hybride post-quantique est toujours négocié
    // (sntrup761x25519 avec OpenSSH 9.2, mlkem768x25519 avec OpenSSH 10).
    assert!(
        algorithms.post_quantum(),
        "échange de clés : {}",
        algorithms.kex
    );
    let mut shell = session.open_shell(size.0, size.1).await.expect("shell");
    if let Some((cols, rows)) = resize {
        shell.resize(cols, rows).await.expect("resize");
    }
    shell.write(script.as_bytes()).await.expect("write");

    let mut output = Vec::new();
    let exit = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            match shell.next_event().await {
                Some(ShellEvent::Output(bytes)) => output.extend_from_slice(&bytes),
                Some(ShellEvent::Closed {
                    exit_status,
                    reason,
                }) => {
                    assert_eq!(reason, CloseReason::Exited, "fin normale attendue");
                    return exit_status;
                }
                None => unreachable!("Closed est toujours émis avant None"),
            }
        }
    })
    .await
    .expect("le shell doit se fermer");
    assert_eq!(shell.next_event().await, None);
    session.disconnect().await.expect("disconnect");
    (String::from_utf8_lossy(&output).into_owned(), exit)
}

/// Le serveur de test propose un hybride post-quantique (sntrup761x25519 avec OpenSSH 9.2
/// de Debian, mlkem768x25519 avec l'image 10.3) : il doit être négocié.
#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn key_exchange_is_post_quantum() {
    let session = Session::connect(&target(), &password(PASSWORD))
        .await
        .expect("connexion");
    let algorithms = session.algorithms().expect("algorithmes négociés");
    eprintln!("échange de clés négocié : {}", algorithms.kex);
    assert!(
        matches!(
            algorithms.kex.as_str(),
            "mlkem768x25519-sha256" | "sntrup761x25519-sha512"
        ),
        "{}",
        algorithms.kex
    );
    assert!(algorithms.post_quantum());
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn password_shell_has_pty_and_exit_status() {
    let (out, exit) = run_shell(
        &password(PASSWORD),
        (80, 24),
        None,
        "stty size; echo \"term=$TERM\"; exit 3\n",
    )
    .await;
    assert!(out.contains("24 80"), "sortie : {out}");
    assert!(out.contains("term=xterm-256color"), "sortie : {out}");
    assert_eq!(exit, Some(3));
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn resize_is_seen_by_remote() {
    let (out, exit) = run_shell(
        &password(PASSWORD),
        (80, 24),
        Some((132, 43)),
        "stty size; exit\n",
    )
    .await;
    assert!(out.contains("43 132"), "sortie : {out}");
    assert_eq!(exit, Some(0));
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn key_with_passphrase_opens_shell() {
    let (out, exit) = run_shell(
        &key(Some(KEY_PASSPHRASE)),
        (80, 24),
        None,
        "whoami; exit 0\n",
    )
    .await;
    assert!(out.contains("test"), "sortie : {out}");
    assert_eq!(exit, Some(0));
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn wrong_password_is_rejected() {
    let err = Session::connect(&target(), &password("wrong"))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::AuthRejected { .. }), "{err}");
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn wrong_fingerprint_blocks_and_reports_real_one() {
    let mut target = target();
    let real = fingerprint();
    target.host_key = HostKeyPolicy::Fingerprint("SHA256:bad".into());
    let err = Session::connect(&target, &password(PASSWORD))
        .await
        .err()
        .unwrap();
    match err {
        Error::HostKeyMismatch { expected, actual } => {
            assert_eq!(expected, "SHA256:bad");
            assert_eq!(actual, real);
        }
        other => panic!("erreur inattendue : {other}"),
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn bad_or_missing_passphrase_fails_before_connecting() {
    // Port 1 : aucune connexion possible. Si l'erreur est liée à la clé, c'est qu'elle a
    // bien été chargée avant toute tentative réseau.
    let mut target = target();
    target.port = 1;
    let err = Session::connect(&target, &key(Some("wrong")))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::WrongPassphrase { .. }), "{err}");
    let err = Session::connect(&target, &key(None)).await.err().unwrap();
    assert!(matches!(err, Error::KeyNeedsPassphrase { .. }), "{err}");
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn unreachable_port_gives_connect_error() {
    let mut target = target();
    target.port = 1;
    let err = Session::connect(&target, &password(PASSWORD))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, Error::Connect { .. }), "{err}");
    assert!(err.to_string().contains("127.0.0.1:1"), "{err}");
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn probe_reads_fingerprint_without_authenticating() {
    assert_eq!(
        probe_fingerprint("127.0.0.1", 2222).await.unwrap(),
        fingerprint()
    );
    let err = probe_fingerprint("127.0.0.1", 1).await.unwrap_err();
    assert!(matches!(err, Error::Connect { .. }), "{err}");
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn detects_encrypted_test_key() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docker/test_key");
    assert!(key_needs_passphrase(&path).unwrap());
    assert!(key_needs_passphrase(&path.with_file_name("absente")).is_err());
}

/// Dossier temporaire unique pour les fichiers known_hosts de test.
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sshrust-kh-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn known_hosts_flow_unknown_then_known() {
    let dir = temp_dir("flow");
    let own = dir.join("known_hosts");
    let _ = std::fs::remove_file(&own);
    let known = KnownHosts::new(&own, vec![dir.join("absent")]);
    let mut target = target();
    target.host_key = HostKeyPolicy::KnownHosts(known.clone());

    // 1. Inconnue : erreur explicite avec l'empreinte complète, aucune authentification.
    let err = Session::connect(&target, &password(PASSWORD))
        .await
        .err()
        .unwrap();
    match &err {
        Error::UnknownHostKey {
            fingerprint: fp,
            key_type,
            other_types,
            ..
        } => {
            assert_eq!(*fp, fingerprint());
            assert_eq!(key_type, "ssh-ed25519");
            assert!(!other_types);
        }
        other => panic!("erreur inattendue : {other}"),
    }

    // 2. L'utilisateur accepte : la clé lue par la sonde est apprise, puis la connexion passe.
    let key = probe_host_key("127.0.0.1", 2222).await.unwrap();
    known.learn("127.0.0.1", 2222, &key).unwrap();
    let session = Session::connect(&target, &password(PASSWORD))
        .await
        .expect("connue");
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn known_hosts_changed_key_blocks() {
    let dir = temp_dir("changed");
    let openssh = dir.join("openssh_known_hosts");
    // Une autre clé Ed25519 enregistrée pour le même hôte et port.
    std::fs::write(
        &openssh,
        "[127.0.0.1]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ\n",
    )
    .unwrap();
    let mut target = target();
    target.host_key = HostKeyPolicy::KnownHosts(KnownHosts::new(
        dir.join("own_absent"),
        vec![openssh.clone()],
    ));
    let err = Session::connect(&target, &password(PASSWORD))
        .await
        .err()
        .unwrap();
    match err {
        Error::HostKeyChanged {
            file,
            fingerprint: fp,
            ..
        } => {
            assert_eq!(file, openssh);
            assert_eq!(fp, fingerprint());
        }
        other => panic!("erreur inattendue : {other}"),
    }
}

/// Agent SSH réel (`ssh-agent -D`) sur une socket temporaire, arrêté à la fin du test.
#[cfg(unix)]
struct TestAgent {
    child: std::process::Child,
    socket: PathBuf,
}

#[cfg(unix)]
impl TestAgent {
    fn start(dir: &std::path::Path) -> Self {
        let socket = dir.join("agent.sock");
        let _ = std::fs::remove_file(&socket);
        let child = std::process::Command::new("ssh-agent")
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("ssh-agent doit être installé");
        for _ in 0..100 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(socket.exists(), "la socket de l'agent n'est pas apparue");
        Self { child, socket }
    }

    /// `ssh-add` de la clé de test ; la passphrase passe par un script d'askpass jetable.
    fn add_test_key(&self, dir: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        let askpass = dir.join("askpass.sh");
        std::fs::write(&askpass, format!("#!/bin/sh\necho '{KEY_PASSPHRASE}'\n")).unwrap();
        std::fs::set_permissions(&askpass, std::fs::Permissions::from_mode(0o700)).unwrap();
        let key = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docker/test_key");
        let status = std::process::Command::new("ssh-add")
            .arg(&key)
            .env("SSH_AUTH_SOCK", &self.socket)
            .env("SSH_ASKPASS", &askpass)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "ssh-add a échoué");
    }
}

#[cfg(unix)]
impl Drop for TestAgent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "nécessite le conteneur Docker et ssh-agent"]
async fn agent_authentication_with_real_ssh_agent() {
    let dir = temp_dir("agent");
    let agent = TestAgent::start(&dir);
    let auth = Auth::Agent {
        socket: Some(agent.socket.clone()),
    };

    // Agent vide : erreur claire, sans connexion au serveur.
    let err = Session::connect(&target(), &auth).await.err().unwrap();
    assert!(
        matches!(&err, Error::Agent(sshrust_core::AgentProblem::Empty)),
        "{err}"
    );

    // Clé chargée dans l'agent : la session s'ouvre sans passphrase côté SSHRUST.
    agent.add_test_key(&dir);
    let (out, exit) = run_shell(&auth, (80, 24), None, "whoami; exit 4\n").await;
    assert!(out.contains("test"), "sortie : {out}");
    assert_eq!(exit, Some(4));

    // Socket inexistante : erreur claire.
    let missing = Auth::Agent {
        socket: Some(dir.join("absent.sock")),
    };
    let err = Session::connect(&target(), &missing).await.err().unwrap();
    assert!(matches!(err, Error::Agent(_)), "{err}");
}
