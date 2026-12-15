//! Échange de clés post-quantique, sans Docker : un serveur russh local (127.0.0.1, port
//! libre) propose une liste choisie ; on vérifie ce que le client SSHRUST négocie.
//!
//! Le serveur de test OpenSSH 9.2 ne connaît pas ML-KEM (arrivé dans OpenSSH 9.9) : c'est
//! ici qu'est prouvé l'échange `mlkem768x25519-sha256` de bout en bout.
//!
//! `cargo test -p sshrust-core --test kex_pq`

use std::borrow::Cow;
use std::sync::Arc;

use russh::keys::PrivateKey;
use russh::keys::ssh_key::{Algorithm, HashAlg};
use russh::{Preferred, kex, server};
use sshrust_core::{Auth, HostKeyPolicy, Session, Target, Zeroizing};

/// Serveur qui accepte n'importe quel mot de passe (test local uniquement).
struct AcceptAll;

impl server::Handler for AcceptAll {
    type Error = russh::Error;

    async fn auth_password(
        &mut self,
        _user: &str,
        _password: &str,
    ) -> Result<server::Auth, Self::Error> {
        Ok(server::Auth::Accept)
    }
}

/// Échange de clés négocié avec un serveur qui ne propose que `server_kex`, et son statut
/// post-quantique.
async fn negotiate(server_kex: &'static [kex::Name]) -> (String, bool) {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).expect("clé d'hôte");
    let fingerprint = key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let config = Arc::new(server::Config {
        keys: vec![key],
        preferred: Preferred {
            kex: Cow::Borrowed(server_kex),
            ..Preferred::DEFAULT
        },
        ..Default::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port local");
    let port = listener.local_addr().expect("adresse").port();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.expect("connexion entrante");
        if let Ok(session) = server::run_stream(config, socket, AcceptAll).await {
            let _ = session.await;
        }
    });
    let target = Target {
        host: "127.0.0.1".into(),
        port,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(fingerprint),
    };
    let auth = Auth::Password(Zeroizing::new("local".into()));
    let session = Session::connect(&target, &auth).await.expect("connexion");
    let algorithms = session.algorithms().expect("algorithmes négociés");
    (algorithms.kex.clone(), algorithms.post_quantum())
}

/// Extensions qu'un serveur annonce avec ses échanges (strict kex : parade à Terrapin).
macro_rules! offer {
    ($($name:expr),+) => {
        &[
            $($name,)+
            kex::EXTENSION_SUPPORT_AS_SERVER,
            kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
        ]
    };
}

#[tokio::test]
async fn mlkem_hybrid_is_negotiated() {
    let (name, pq) = negotiate(offer!(kex::MLKEM768X25519_SHA256)).await;
    assert_eq!(name, "mlkem768x25519-sha256");
    assert!(pq);
}

#[tokio::test]
async fn sntrup_hybrid_is_negotiated() {
    let (name, pq) = negotiate(offer!(kex::SNTRUP761X25519_SHA512)).await;
    assert_eq!(name, "sntrup761x25519-sha512");
    assert!(pq);
}

#[tokio::test]
async fn our_order_wins_over_a_server_preferring_classical() {
    // Le client choisit : même si le serveur met curve25519 en tête, l'hybride l'emporte.
    let (name, pq) = negotiate(offer!(
        kex::CURVE25519,
        kex::SNTRUP761X25519_SHA512,
        kex::MLKEM768X25519_SHA256
    ))
    .await;
    assert_eq!(name, "mlkem768x25519-sha256");
    assert!(pq);
}

#[tokio::test]
async fn classical_server_still_connects_and_is_flagged() {
    // Un ancien serveur sans hybride reste joignable, mais la session est signalée.
    let (name, pq) = negotiate(offer!(kex::CURVE25519)).await;
    assert_eq!(name, "curve25519-sha256");
    assert!(!pq);
}
