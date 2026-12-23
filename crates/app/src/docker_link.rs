//! Connexion Docker d'un hôte (étape 28) : UNE connexion SSH propre aux plugins Docker de cet
//! hôte (séparée des onglets), ouverte par le parcours de connexion habituel (clé d'hôte,
//! secret, rebonds). Chaque requête ouvre un canal vers le socket Docker du serveur ; les flux
//! (journaux, statistiques) sont regroupés avant d'être envoyés au plugin.
//!
//! Abandonner l'abonnement arrête tout : la session et les requêtes en cours sont libérées
//! avec la tâche.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::Session;
use sshrust_core::docker::{DEFAULT_SOCKET, DockerError};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

use crate::session::{self, Connection, SecretSlot};

/// Lancement de plugin qui a fait la demande : (entrée, numéro de lancement).
pub type Owner = (usize, u64);

/// Corps de réponse le plus grand donné à un plugin (le message vers le plugin reste sous
/// ses 4 Mio même si tout le texte doit être échappé en JSON).
pub const MAX_REPLY: usize = 512 * 1024;
/// Un flux envoie au plus ce volume par envoi, au plus tous les [`STREAM_EVERY`].
pub const STREAM_CHUNK: usize = 64 * 1024;
pub const STREAM_EVERY: Duration = Duration::from_millis(250);
/// Requêtes simples en cours et flux ouverts au plus, par lancement de plugin.
pub const MAX_CALLS: usize = 16;
pub const MAX_STREAMS: usize = 4;

/// Socket Docker du serveur. `SSHRUST_DOCKER_SOCKET` le remplace (essais : faux démon).
pub fn socket() -> String {
    std::env::var("SSHRUST_DOCKER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SOCKET.to_owned())
}

/// Ordres de l'interface vers la tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerCommand {
    Call {
        owner: Owner,
        id: String,
        method: String,
        path: String,
        body: Option<String>,
    },
    Stream {
        owner: Owner,
        id: String,
        path: String,
    },
    Cancel {
        owner: Owner,
        id: String,
    },
}

impl DockerCommand {
    pub fn owner(&self) -> Owner {
        match self {
            Self::Call { owner, .. } | Self::Stream { owner, .. } | Self::Cancel { owner, .. } => {
                *owner
            }
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Call { id, .. } | Self::Stream { id, .. } | Self::Cancel { id, .. } => id,
        }
    }
}

/// Événements de la tâche vers l'interface (tous portent l'identifiant de l'hôte).
#[derive(Debug, Clone)]
pub enum DockerEvent {
    Ready(UnboundedSender<DockerCommand>),
    Reply {
        owner: Owner,
        id: String,
        status: u16,
        body: String,
    },
    Data {
        owner: Owner,
        id: String,
        data: String,
    },
    /// Fin d'une requête : `None` = fin normale d'un flux.
    End {
        owner: Owner,
        id: String,
        error: Option<String>,
    },
    /// La connexion a échoué ou s'est perdue (message traduit) : toutes les requêtes de
    /// l'hôte sont terminées.
    Failed(String),
}

pub fn subscription(
    host_id: u64,
    connection: Connection,
    secret: SecretSlot,
) -> Subscription<(u64, DockerEvent)> {
    Subscription::run_with((host_id, connection, secret, socket()), stream)
}

/// Tâche de la connexion (publique pour les essais : `socket` = chemin du socket Docker).
pub fn stream(
    data: &(u64, Connection, SecretSlot, String),
) -> impl Stream<Item = (u64, DockerEvent)> + use<> {
    let (host_id, connection, secret, socket) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(host_id, &connection, &secret, socket, &mut output).await {
            let failed = DockerEvent::Failed(crate::errors::core(&error));
            let _ = output.send((host_id, failed)).await;
        }
        std::future::pending::<()>().await;
    })
}

/// Le plugin reçoit les erreurs en anglais (protocole), comme les refus.
fn describe(error: &DockerError) -> String {
    error.to_string()
}

// Même raison que pour les autres tâches : une seule erreur par connexion.
#[allow(clippy::result_large_err)]
async fn run(
    host_id: u64,
    connection: &Connection,
    secret: &SecretSlot,
    socket: String,
    output: &mut Sender<(u64, DockerEvent)>,
) -> sshrust_core::Result<()> {
    let session = Arc::new(session::open(connection, secret).await?);
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((host_id, DockerEvent::Ready(commands))).await;
    // Résultats des tâches de requête, renvoyés à l'interface dans l'ordre d'arrivée.
    let (results, mut done) = unbounded_channel::<DockerEvent>();
    let mut running: HashMap<(Owner, String), (bool, JoinHandle<()>)> = HashMap::new();
    let mut probe = tokio::time::interval(Duration::from_secs(15));
    probe.tick().await;
    loop {
        tokio::select! {
            order = orders.recv() => {
                let Some(order) = order else { break };
                let key = (order.owner(), order.id().to_owned());
                match order {
                    DockerCommand::Cancel { owner, id } => {
                        if let Some((_, task)) = running.remove(&key) {
                            task.abort();
                            let end = DockerEvent::End { owner, id, error: None };
                            let _ = output.send((host_id, end)).await;
                        }
                    }
                    command => {
                        let stream = matches!(command, DockerCommand::Stream { .. });
                        let busy = running
                            .iter()
                            .filter(|((owner, _), (s, _))| *owner == key.0 && *s == stream)
                            .count();
                        let limit = if stream { MAX_STREAMS } else { MAX_CALLS };
                        let error = if running.contains_key(&key) {
                            Some("a Docker request with this id is already running".to_owned())
                        } else if busy >= limit {
                            Some(format!("too many Docker requests at once ({limit} at most)"))
                        } else {
                            None
                        };
                        if let Some(error) = error {
                            let end = DockerEvent::End { owner: key.0, id: key.1, error: Some(error) };
                            let _ = output.send((host_id, end)).await;
                            continue;
                        }
                        let task = tokio::spawn(execute(
                            session.clone(),
                            socket.clone(),
                            command,
                            results.clone(),
                        ));
                        running.insert(key, (stream, task));
                    }
                }
            }
            Some(event) = done.recv() => {
                if let DockerEvent::Reply { owner, id, .. } | DockerEvent::End { owner, id, .. } = &event {
                    // Annulé entre-temps : déjà terminé pour l'interface.
                    if running.remove(&(*owner, id.clone())).is_none() {
                        continue;
                    }
                }
                let _ = output.send((host_id, event)).await;
            }
            _ = probe.tick() => {
                if session.is_closed() {
                    for ((owner, id), (_, task)) in running.drain() {
                        task.abort();
                        let end = DockerEvent::End {
                            owner,
                            id,
                            error: Some("the SSH connection was lost".into()),
                        };
                        let _ = output.send((host_id, end)).await;
                    }
                    let failed = DockerEvent::Failed(crate::t!("docker-link-lost"));
                    let _ = output.send((host_id, failed)).await;
                    return Ok(());
                }
            }
        }
    }
    for (_, (_, task)) in running.drain() {
        task.abort();
    }
    if let Ok(session) = Arc::try_unwrap(session) {
        let _ = session.disconnect().await;
    }
    Ok(())
}

/// Exécute une requête (ou suit un flux) et envoie son résultat.
async fn execute(
    session: Arc<Session>,
    socket: String,
    command: DockerCommand,
    results: UnboundedSender<DockerEvent>,
) {
    match command {
        DockerCommand::Call {
            owner,
            id,
            method,
            path,
            body,
        } => {
            let reply = session
                .docker_request(
                    &socket,
                    &method,
                    &path,
                    body.as_deref().map(str::as_bytes),
                    MAX_REPLY,
                )
                .await;
            let event = match reply {
                Ok(reply) => DockerEvent::Reply {
                    owner,
                    id,
                    status: reply.status,
                    body: String::from_utf8_lossy(&reply.body).into_owned(),
                },
                Err(e) => DockerEvent::End {
                    owner,
                    id,
                    error: Some(describe(&e)),
                },
            };
            let _ = results.send(event);
        }
        DockerCommand::Stream { owner, id, path } => {
            let error = follow(&session, &socket, owner, &id, &path, &results)
                .await
                .err()
                .map(|e| describe(&e));
            let _ = results.send(DockerEvent::End { owner, id, error });
        }
        DockerCommand::Cancel { .. } => {}
    }
}

/// Suit un flux : les morceaux sont regroupés et envoyés au plus tous les [`STREAM_EVERY`],
/// [`STREAM_CHUNK`] au plus à chaque fois ; au-delà, le surplus est remplacé par une ligne qui
/// dit combien d'octets ont été sautés (le plugin ne peut pas être noyé).
async fn follow(
    session: &Session,
    socket: &str,
    owner: Owner,
    id: &str,
    path: &str,
    results: &UnboundedSender<DockerEvent>,
) -> Result<(), DockerError> {
    let mut stream = session.docker_stream(socket, path).await?;
    if !(200..300).contains(&stream.status) {
        // Message d'erreur du démon (JSON court) donné tel quel.
        let mut body = Vec::new();
        while let Some(piece) = stream.next().await? {
            body.extend_from_slice(&piece);
            if body.len() > 4096 {
                break;
            }
        }
        return Err(DockerError::Io(format!(
            "HTTP {}: {}",
            stream.status,
            String::from_utf8_lossy(&body).trim()
        )));
    }
    let mut buffer: Vec<u8> = Vec::new();
    let mut skipped = 0usize;
    let mut tick = tokio::time::interval(STREAM_EVERY);
    // `last` : fin du flux, tout part (même un caractère UTF-8 incomplet).
    let send = |buffer: &mut Vec<u8>, skipped: &mut usize, last: bool| {
        // Un caractère coupé entre deux morceaux attend la suite au lieu d'être abîmé.
        let keep = match std::str::from_utf8(buffer) {
            Err(e) if !last && e.error_len().is_none() => buffer.len() - e.valid_up_to(),
            _ => 0,
        };
        if buffer.len() == keep && *skipped == 0 {
            return;
        }
        let tail = buffer.split_off(buffer.len() - keep);
        let mut data = String::from_utf8_lossy(buffer).into_owned();
        if *skipped > 0 {
            data.push_str(&format!("\n[… {skipped} bytes skipped …]\n"));
            *skipped = 0;
        }
        *buffer = tail;
        let _ = results.send(DockerEvent::Data {
            owner,
            id: id.to_owned(),
            data,
        });
    };
    loop {
        // Le même `next()` est gardé d'un tic à l'autre : un morceau à moitié lu n'est
        // jamais abandonné par la minuterie.
        let next = stream.next();
        tokio::pin!(next);
        let piece = loop {
            tokio::select! {
                piece = &mut next => break piece?,
                _ = tick.tick() => send(&mut buffer, &mut skipped, false),
            }
        };
        match piece {
            Some(piece) => {
                let room = STREAM_CHUNK.saturating_sub(buffer.len());
                let take = room.min(piece.len());
                buffer.extend_from_slice(&piece[..take]);
                skipped += piece.len() - take;
            }
            None => {
                send(&mut buffer, &mut skipped, true);
                return Ok(());
            }
        }
    }
}
