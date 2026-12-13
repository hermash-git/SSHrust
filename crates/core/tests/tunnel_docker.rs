//! Tunnels -L et -R de bout en bout contre le conteneur Docker (redirections autorisées par
//! `docker/cont-init/50-tunnels`).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test tunnel_docker -- --ignored`

use std::sync::atomic::Ordering;
use std::time::Duration;

use sshrust_core::{
    Auth, Error, HostKeyPolicy, Session, ShellEvent, Target, TunnelKind, TunnelSpec, Zeroizing,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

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

async fn connect() -> Session {
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    Session::connect(&target(), &auth).await.expect("connexion")
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn local_tunnel_carries_traffic_both_ways() {
    let session = connect().await;
    // Port local choisi par le système ; destination = le sshd du conteneur, vu de
    // l'intérieur (127.0.0.1:2222 côté serveur).
    let tunnel = session
        .open_tunnel(TunnelSpec::new(TunnelKind::Local, 0, "127.0.0.1", 2222))
        .await
        .expect("tunnel -L");
    assert!(tunnel.bound().ip().is_loopback());
    let mut tcp = TcpStream::connect(tunnel.bound())
        .await
        .expect("connexion locale");
    // Le sshd distant parle le premier : sa bannière a traversé le tunnel.
    let mut banner = [0u8; 64];
    let n = timeout(Duration::from_secs(5), tcp.read(&mut banner))
        .await
        .expect("bannière à temps")
        .expect("lecture");
    let banner = String::from_utf8_lossy(&banner[..n]);
    assert!(banner.starts_with("SSH-2.0-OpenSSH"), "{banner}");
    // Dans l'autre sens : notre bannière, puis une réponse (début d'échange de clés).
    tcp.write_all(b"SSH-2.0-sshrust-test\r\n").await.unwrap();
    let mut reply = [0u8; 16];
    let n = timeout(Duration::from_secs(5), tcp.read(&mut reply))
        .await
        .expect("réponse à temps")
        .expect("lecture");
    assert!(n > 0);

    let stats = tunnel.stats();
    assert_eq!(stats.total.load(Ordering::Relaxed), 1);
    assert_eq!(stats.active.load(Ordering::Relaxed), 1);
    assert_eq!(stats.sent.load(Ordering::Relaxed), 22);
    assert!(stats.received.load(Ordering::Relaxed) >= banner.len() as u64);
    assert_eq!(stats.last_error(), None);

    // Arrêt : la connexion est coupée et le port n'écoute plus.
    let bound = tunnel.bound();
    tunnel.stop().await;
    let mut rest = Vec::new();
    let _ = timeout(Duration::from_secs(5), tcp.read_to_end(&mut rest)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        TcpStream::connect(bound).await.is_err(),
        "le port écoute encore"
    );
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn remote_tunnel_brings_server_traffic_back() {
    // Service local : renvoie en majuscules ce qu'il reçoit.
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service_port = service.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = service.accept().await {
            tokio::spawn(async move {
                let mut data = Vec::new();
                let _ = tcp.read_to_end(&mut data).await;
                let _ = tcp.write_all(&data.to_ascii_uppercase()).await;
            });
        }
    });

    let session = connect().await;
    // Port côté serveur choisi par le serveur (0).
    let tunnel = session
        .open_tunnel(TunnelSpec::new(
            TunnelKind::Remote,
            0,
            "127.0.0.1",
            service_port,
        ))
        .await
        .expect("tunnel -R");
    let port = tunnel.bound().port();
    assert_ne!(port, 0, "port attribué par le serveur");

    // Sur le serveur : `nc` se connecte au port du tunnel et affiche la réponse.
    let mut shell = session.open_shell(120, 30).await.expect("shell");
    let command =
        format!("printf 'ping depuis le serveur' | nc -N 127.0.0.1 {port}; echo ' FIN'\r");
    shell.write(command.as_bytes()).await.unwrap();
    let mut output = String::new();
    let found = timeout(Duration::from_secs(10), async {
        while let Some(event) = shell.next_event().await {
            if let ShellEvent::Output(bytes) = event {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if output.contains("PING DEPUIS LE SERVEUR FIN") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true), "sortie du serveur :\n{output}");
    let stats = tunnel.stats();
    assert_eq!(stats.total.load(Ordering::Relaxed), 1);
    assert_eq!(stats.received.load(Ordering::Relaxed), 22);
    assert_eq!(stats.sent.load(Ordering::Relaxed), 22);
    tunnel.stop().await;
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn remote_tunnel_on_a_fixed_port_works_and_is_released() {
    // Port demandé explicitement : la réponse du serveur ne contient alors PAS de port.
    const PORT: u16 = 47123;
    let service = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let service_port = service.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = service.accept().await {
            tokio::spawn(async move {
                let mut data = Vec::new();
                let _ = tcp.read_to_end(&mut data).await;
                let _ = tcp.write_all(&data.to_ascii_uppercase()).await;
            });
        }
    });
    let spec = TunnelSpec::new(TunnelKind::Remote, PORT, "127.0.0.1", service_port);

    let session = connect().await;
    let tunnel = session.open_tunnel(spec.clone()).await.expect("tunnel -R");
    assert_eq!(tunnel.bound().port(), PORT, "port demandé");

    let mut shell = session.open_shell(120, 30).await.expect("shell");
    let command = format!("printf 'port fixe' | nc -N 127.0.0.1 {PORT}; echo ' FIN'\r");
    shell.write(command.as_bytes()).await.unwrap();
    let mut output = String::new();
    let found = timeout(Duration::from_secs(10), async {
        while let Some(event) = shell.next_event().await {
            if let ShellEvent::Output(bytes) = event {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if output.contains("PORT FIXE FIN") {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(found, Ok(true), "sortie du serveur :\n{output}");

    // L'arrêt libère le port côté serveur : le même tunnel se rouvre aussitôt.
    tunnel.stop().await;
    let again = session.open_tunnel(spec).await.expect("port libéré");
    again.stop().await;
}

#[tokio::test]
#[ignore = "nécessite le conteneur Docker"]
async fn busy_local_port_is_a_clear_error() {
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port();
    let session = connect().await;
    let result = session
        .open_tunnel(TunnelSpec::new(TunnelKind::Local, port, "127.0.0.1", 22))
        .await;
    match result {
        Err(Error::TunnelBind { addr, .. }) => assert_eq!(addr, format!("127.0.0.1:{port}")),
        Err(other) => panic!("erreur inattendue : {other}"),
        Ok(_) => panic!("le port était déjà pris"),
    }
}
