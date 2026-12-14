//! Coupure réseau RÉELLE : `docker pause` gèle le serveur sans fermer le TCP (le cas le plus
//! difficile : rien n'indique la coupure, seul le keepalive peut la détecter).
//!
//! Fichier séparé : cargo exécute les binaires de test l'un après l'autre, donc geler le
//! conteneur ne perturbe pas les autres tests Docker.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test network_cut -- --ignored --nocapture`

use std::process::Command;
use std::time::{Duration, Instant};

use sshrust_core::{
    Auth, CloseReason, ConnectOptions, HostKeyPolicy, Session, ShellEvent, Target, Zeroizing,
};

const CONTAINER: &str = "sshrust-test";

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

fn docker(action: &str) {
    let status = Command::new("docker")
        .args([action, CONTAINER])
        .status()
        .expect("docker doit être installé");
    assert!(status.success(), "docker {action} a échoué");
}

/// Remet le conteneur en marche quoi qu'il arrive (même si le test échoue).
struct Paused;

impl Paused {
    fn new() -> Self {
        docker("pause");
        Self
    }
}

impl Drop for Paused {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["unpause", CONTAINER]).status();
    }
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker (le met en pause quelques secondes)"]
async fn keepalive_detects_a_frozen_server() {
    // Keepalive court pour le test : 1 s × 2 (le défaut de l'application est 15 s × 3).
    let options = ConnectOptions {
        keepalive_interval: Duration::from_secs(1),
        keepalive_max: 2,
    };
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect_with(&target(), &auth, options)
        .await
        .expect("connexion");
    let mut shell = session.open_shell(80, 24).await.expect("shell");
    shell.write(b"echo pret\n").await.unwrap();

    // Laisse arriver la bannière et l'écho, puis gèle le serveur.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(ShellEvent::Output(_)) = shell.next_event().await {}
    })
    .await;
    let paused = Paused::new();
    let start = Instant::now();

    let closed = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match shell.next_event().await {
                Some(ShellEvent::Output(_)) => {}
                Some(ShellEvent::Closed { reason, .. }) => return reason,
                None => panic!("Closed doit précéder None"),
            }
        }
    })
    .await
    .expect("la coupure doit être détectée en moins de 20 s");
    let elapsed = start.elapsed();
    drop(paused);

    println!(
        "coupure détectée en {:.1} s : {}",
        elapsed.as_secs_f64(),
        closed
    );
    match &closed {
        CloseReason::ConnectionLost(why) => {
            assert_eq!(*why, sshrust_core::LostReason::Keepalive, "{why}")
        }
        other => panic!("raison inattendue : {other:?}"),
    }
    assert!(closed.is_unexpected());
    // 1 s × 2 keepalives : détection entre ~2 et ~6 s.
    assert!(elapsed >= Duration::from_secs(1), "trop tôt : {elapsed:?}");
    assert!(
        elapsed <= Duration::from_secs(10),
        "trop tard : {elapsed:?}"
    );
}
