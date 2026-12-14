//! Rebonds (`ProxyJump`) de bout en bout contre le conteneur Docker. Un seul serveur suffit :
//! le rebond se reconnecte à LUI-MÊME (`127.0.0.1:2222` vu du serveur), ce qui prouve le
//! transport par canal `direct-tcpip` et la vérification de la clé à chaque saut.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test jump_docker -- --ignored`

use std::time::Duration;

use sshrust_core::{
    Auth, ConnectOptions, Error, HostKeyPolicy, Session, ShellEvent, Target, Zeroizing,
};
use tokio::time::timeout;

fn fingerprint() -> String {
    std::env::var("SSHRUST_TEST_FP")
        .ok()
        .filter(|fp| !fp.is_empty())
        .expect("SSHRUST_TEST_FP absente ou vide (voir docker/README.md)")
}

fn target_with(port: u16, fingerprint: String) -> Target {
    Target {
        host: "127.0.0.1".into(),
        port,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(fingerprint),
    }
}

fn target() -> Target {
    target_with(2222, fingerprint())
}

fn password() -> Auth {
    Auth::Password(Zeroizing::new("sshrust-test".into()))
}

const WRONG_FP: &str = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

async fn jump() -> Session {
    Session::connect(&target(), &password())
        .await
        .expect("connexion au rebond")
}

/// Lance `command` dans un shell et renvoie la sortie jusqu'au marqueur `FIN`.
async fn run(session: &Session, command: &str) -> String {
    let mut shell = session.open_shell(120, 30).await.expect("shell");
    shell
        .write(format!("{command}; echo FIN-$((40+2))\r").as_bytes())
        .await
        .unwrap();
    let mut output = String::new();
    let done = timeout(Duration::from_secs(10), async {
        while let Some(event) = shell.next_event().await {
            if let ShellEvent::Output(bytes) = event {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if output.contains("FIN-42") {
                    return;
                }
            }
        }
    })
    .await;
    assert!(done.is_ok(), "sortie :\n{output}");
    output
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn session_and_sftp_go_through_a_jump() {
    let session = jump()
        .await
        .connect_through(&target(), &password(), ConnectOptions::default())
        .await
        .expect("connexion à travers le rebond");
    // La connexion finale vient du serveur lui-même (le rebond), pas de ce poste.
    let output = run(&session, "whoami; echo \"via=${SSH_CONNECTION%% *}\"").await;
    assert!(output.contains("test"), "{output}");
    assert!(output.contains("via=127.0.0.1"), "{output}");

    let sftp = session.open_sftp().await.expect("SFTP à travers le rebond");
    let home = sftp.home().await.expect("dossier personnel");
    sftp.list(&home).await.expect("liste");
    session.disconnect().await.unwrap();
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn two_jumps_can_be_chained() {
    let session = jump()
        .await
        .connect_through(&target(), &password(), ConnectOptions::default())
        .await
        .expect("premier rebond")
        .connect_through(&target(), &password(), ConnectOptions::default())
        .await
        .expect("second rebond");
    let output = run(&session, "whoami").await;
    assert!(output.contains("test"), "{output}");
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn changed_jump_key_blocks_before_anything_else() {
    let result = Session::connect(&target_with(2222, WRONG_FP.into()), &password()).await;
    match result {
        Err(Error::HostKeyMismatch { expected, actual }) => {
            assert_eq!(expected, WRONG_FP);
            assert_eq!(actual, fingerprint());
        }
        Err(other) => panic!("erreur inattendue : {other}"),
        Ok(_) => panic!("clé de rebond modifiée acceptée"),
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn changed_key_behind_the_jump_blocks() {
    let result = jump()
        .await
        .connect_through(
            &target_with(2222, WRONG_FP.into()),
            &password(),
            ConnectOptions::default(),
        )
        .await;
    match result {
        Err(Error::HostKeyMismatch { expected, .. }) => assert_eq!(expected, WRONG_FP),
        Err(other) => panic!("erreur inattendue : {other}"),
        Ok(_) => panic!("clé modifiée acceptée derrière le rebond"),
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn unreachable_server_behind_the_jump_is_a_clear_error() {
    // Port 1 fermé côté serveur.
    let result = jump()
        .await
        .connect_through(
            &target_with(1, fingerprint()),
            &password(),
            ConnectOptions::default(),
        )
        .await;
    match result {
        Err(Error::JumpRefused {
            jump,
            target,
            reason,
        }) => {
            assert_eq!(jump, "127.0.0.1:2222");
            assert_eq!(target, "127.0.0.1:1");
            assert_eq!(reason, sshrust_core::Refusal::Unreachable, "{reason}");
        }
        Err(other) => panic!("erreur inattendue : {other}"),
        Ok(_) => panic!("connexion inattendue"),
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn host_key_can_be_read_through_a_jump() {
    let jump = jump().await;
    let key = jump
        .probe_host_key("127.0.0.1", 2222)
        .await
        .expect("clé lue à travers le rebond");
    assert_eq!(
        key.fingerprint(Default::default()).to_string(),
        fingerprint()
    );
    // La sonde n'a rien accepté : le rebond reste utilisable.
    assert!(run(&jump, "echo ok").await.contains("ok"));
    jump.disconnect().await.unwrap();
}
