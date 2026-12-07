//! Tests de bout en bout contre le serveur Docker local (`docker/compose.yml`).
//!
//! Ignorés par défaut. Lancement :
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test docker -- --ignored`

use std::path::PathBuf;
use std::time::Duration;

use sshrust_core::{
    Auth, Error, Session, ShellEvent, Target, Zeroizing, key_needs_passphrase, probe_fingerprint,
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
        host_fingerprint: fingerprint(),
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
                Some(ShellEvent::Closed { exit_status }) => return exit_status,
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
    let real = std::mem::replace(&mut target.host_fingerprint, "SHA256:bad".into());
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
