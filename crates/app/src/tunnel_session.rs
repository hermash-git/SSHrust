//! Tâche des tunnels d'un hôte : UNE connexion SSH propre aux tunnels de cet hôte (séparée
//! des onglets de terminal), qui démarre et arrête les tunnels sur ordre et remonte leurs
//! compteurs une fois par seconde.
//!
//! Abandonner l'abonnement arrête tout : la session et les tunnels sont libérés avec la
//! tâche (`Tunnel` s'arrête quand il est abandonné).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::{CloseReason, Tunnel, TunnelSpec};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::session::{self, Connection, SecretSlot};
use crate::t;

/// Identifiant d'un tunnel : son rang dans la liste de l'hôte.
pub type TunnelIndex = usize;

/// Ordres de l'interface vers la tâche.
#[derive(Debug)]
pub enum TunnelCommand {
    Start(TunnelIndex, TunnelSpec),
    Stop(TunnelIndex),
}

/// Compteurs d'un tunnel à un instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    pub sent: u64,
    pub received: u64,
    pub active: u32,
    pub total: u64,
}

/// Événements de la tâche vers l'interface (tous portent l'identifiant de l'hôte).
#[derive(Debug, Clone)]
pub enum TunnelEvent {
    Ready(UnboundedSender<TunnelCommand>),
    Started(TunnelIndex, SocketAddr),
    StartFailed(TunnelIndex, String),
    Stopped(TunnelIndex),
    /// Compteurs et dernière erreur de connexion de chaque tunnel en marche.
    Stats(Vec<(TunnelIndex, Counters, Option<String>)>),
    /// La connexion a échoué ou s'est perdue : tous les tunnels de l'hôte sont arrêtés.
    Failed {
        message: String,
        retryable: bool,
    },
}

pub fn subscription(
    host_id: u64,
    connection: Connection,
    secret: SecretSlot,
) -> Subscription<(u64, TunnelEvent)> {
    Subscription::run_with((host_id, connection, secret), stream)
}

fn stream(data: &(u64, Connection, SecretSlot)) -> impl Stream<Item = (u64, TunnelEvent)> + use<> {
    let (host_id, connection, secret) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(host_id, &connection, &secret, &mut output).await {
            let failed = TunnelEvent::Failed {
                message: crate::errors::core(&error),
                retryable: error.is_retryable(),
            };
            let _ = output.send((host_id, failed)).await;
        }
        std::future::pending::<()>().await;
    })
}

// Même raison que pour les autres tâches : une seule erreur par connexion.
#[allow(clippy::result_large_err)]
async fn run(
    host_id: u64,
    connection: &Connection,
    secret: &SecretSlot,
    output: &mut Sender<(u64, TunnelEvent)>,
) -> sshrust_core::Result<()> {
    let session = session::open(connection, secret).await?;
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((host_id, TunnelEvent::Ready(commands))).await;

    let mut running: HashMap<TunnelIndex, Tunnel> = HashMap::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // Sonde légère de la connexion : un canal de session ouvert puis refermé échoue vite si
    // la connexion est perdue (le keepalive la coupe en ~45 s).
    let mut probe = tokio::time::interval(Duration::from_secs(15));
    probe.tick().await;
    loop {
        tokio::select! {
            order = orders.recv() => match order {
                Some(TunnelCommand::Start(index, spec)) => {
                    let event = match session.open_tunnel(spec).await {
                        Ok(tunnel) => {
                            let bound = tunnel.bound();
                            running.insert(index, tunnel);
                            TunnelEvent::Started(index, bound)
                        }
                        Err(e) => TunnelEvent::StartFailed(index, crate::errors::core(&e)),
                    };
                    let _ = output.send((host_id, event)).await;
                }
                Some(TunnelCommand::Stop(index)) => {
                    if let Some(tunnel) = running.remove(&index) {
                        tunnel.stop().await;
                    }
                    let _ = output.send((host_id, TunnelEvent::Stopped(index))).await;
                }
                // L'interface a abandonné l'abonnement.
                None => break,
            },
            _ = tick.tick() => {
                if running.is_empty() {
                    continue;
                }
                let stats = running
                    .iter()
                    .map(|(index, tunnel)| {
                        let s = tunnel.stats();
                        let counters = Counters {
                            sent: s.sent.load(Ordering::Relaxed),
                            received: s.received.load(Ordering::Relaxed),
                            active: s.active.load(Ordering::Relaxed),
                            total: s.total.load(Ordering::Relaxed),
                        };
                        (*index, counters, s.last_error().map(|e| crate::errors::forward(&e)))
                    })
                    .collect();
                let _ = output.send((host_id, TunnelEvent::Stats(stats))).await;
            }
            _ = probe.tick() => {
                if session.is_closed() {
                    let message = match session.end_reason() {
                        Some(CloseReason::ConnectionLost(why)) => {
                            t!("tunnel-link-lost", reason = crate::errors::lost(&why))
                        }
                        Some(CloseReason::ServerDisconnected(why)) => {
                            t!("tunnel-link-server-closed", reason = why.to_string())
                        }
                        _ => t!("tunnel-link-closed"),
                    };
                    let failed = TunnelEvent::Failed { message, retryable: true };
                    let _ = output.send((host_id, failed)).await;
                    return Ok(());
                }
            }
        }
    }
    for (_, tunnel) in running.drain() {
        tunnel.stop().await;
    }
    let _ = session.disconnect().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::StreamExt;
    use sshrust_core::{HostAuth, HostKeyPolicy, Target, TunnelKind, Zeroizing};
    use tokio::io::AsyncReadExt;

    /// La tâche de l'application, sans fenêtre : démarrer un tunnel -L par ordre, y faire
    /// passer la bannière du sshd du conteneur, lire les compteurs, l'arrêter.
    #[tokio::test]
    #[ignore = "nécessite le conteneur Docker"]
    async fn task_starts_reports_and_stops_a_tunnel() {
        let fingerprint = std::env::var("SSHRUST_TEST_FP").expect("SSHRUST_TEST_FP");
        let connection = Connection {
            host_id: 1,
            target: Target {
                host: "127.0.0.1".into(),
                port: 2222,
                user: "test".into(),
                host_key: HostKeyPolicy::Fingerprint(fingerprint),
            },
            auth: HostAuth::Password,
            jumps: Vec::new(),
            log: None,
            protocol: sshrust_core::Protocol::Ssh,
            serial: None,
            exec: None,
            local: None,
        };
        let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
        let (sender, mut events) = iced::futures::channel::mpsc::channel(64);
        let task = tokio::spawn(async move {
            let mut sender = sender;
            run(1, &connection, &secret, &mut sender)
                .await
                .map_err(|e| crate::errors::core(&e))
        });
        let next =
            async |events: &mut iced::futures::channel::mpsc::Receiver<(u64, TunnelEvent)>| {
                tokio::time::timeout(Duration::from_secs(10), events.next())
                    .await
                    .expect("événement à temps")
                    .expect("flux ouvert")
                    .1
            };
        let TunnelEvent::Ready(commands) = next(&mut events).await else {
            panic!("Ready attendu");
        };
        let spec = TunnelSpec::new(TunnelKind::Local, 0, "127.0.0.1", 2222);
        commands.send(TunnelCommand::Start(0, spec)).unwrap();
        let TunnelEvent::Started(0, bound) = next(&mut events).await else {
            panic!("Started attendu");
        };
        let mut tcp = tokio::net::TcpStream::connect(bound).await.unwrap();
        let mut banner = [0u8; 32];
        let n = tcp.read(&mut banner).await.unwrap();
        assert!(banner[..n].starts_with(b"SSH-2.0-"));
        // Relevés : une connexion ouverte, des octets reçus.
        loop {
            if let TunnelEvent::Stats(stats) = next(&mut events).await {
                let (index, counters, error) = &stats[0];
                assert_eq!(*index, 0);
                // Un relevé peut précéder l'acceptation de la connexion.
                if counters.total == 0 {
                    continue;
                }
                assert_eq!(counters.total, 1);
                assert!(counters.received >= n as u64);
                assert_eq!(*error, None);
                break;
            }
        }
        commands.send(TunnelCommand::Stop(0)).unwrap();
        loop {
            if let TunnelEvent::Stopped(0) = next(&mut events).await {
                break;
            }
        }
        assert!(tokio::net::TcpStream::connect(bound).await.is_err());
        drop(commands);
        assert_eq!(task.await.unwrap(), Ok(()));
    }
}
