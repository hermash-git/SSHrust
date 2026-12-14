//! Tâche SFTP d'un onglet : connexion propre à l'onglet, listes de dossiers et transferts.
//!
//! Les transferts tournent DANS la tâche (jamais dans le fil de l'interface) et en parallèle
//! des listes de dossiers ; la progression est remontée au plus ~10 fois par seconde.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::sftp::{existing_local, plan_upload};
use sshrust_core::{BatchProgress, BatchSummary, CancelFlag, Entry};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::session::{self, Connection, SecretSlot, TabId};

/// Sens d'un transfert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
}

/// Ordres de l'interface vers la tâche SFTP.
#[derive(Debug)]
pub enum SftpCommand {
    List(String),
    /// Transfère les éléments `names` (fichiers ou dossiers) entre les deux dossiers.
    Transfer {
        direction: Direction,
        local_dir: PathBuf,
        remote_dir: String,
        names: Vec<String>,
        /// Remplacer ce qui existe déjà à la destination (après confirmation).
        overwrite: bool,
        cancel: CancelFlag,
    },
    Close,
}

/// Événements de la tâche SFTP vers l'interface.
#[derive(Debug, Clone)]
pub enum SftpEvent {
    Ready {
        commands: UnboundedSender<SftpCommand>,
        home: String,
    },
    Listing {
        path: String,
        result: Result<Vec<Entry>, String>,
    },
    Progress(BatchProgress),
    /// Des éléments existent déjà à la destination (`conflicts`) : demander confirmation.
    NeedsOverwrite {
        direction: Direction,
        local_dir: PathBuf,
        remote_dir: String,
        names: Vec<String>,
        conflicts: Vec<String>,
    },
    TransferDone(Result<BatchSummary, String>),
    Failed {
        message: String,
        retryable: bool,
    },
    Closed,
}

pub fn subscription(
    id: TabId,
    connection: Connection,
    secret: SecretSlot,
) -> Subscription<(TabId, SftpEvent)> {
    Subscription::run_with((id, connection, secret), stream)
}

fn stream(
    data: &(TabId, Connection, SecretSlot),
) -> impl Stream<Item = (TabId, SftpEvent)> + use<> {
    let (id, connection, secret) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(id, &connection, &secret, &mut output).await {
            let failed = SftpEvent::Failed {
                message: crate::errors::core(&error),
                retryable: error.is_retryable(),
            };
            let _ = output.send((id, failed)).await;
        }
        std::future::pending::<()>().await;
    })
}

type TransferFuture<'a> =
    Pin<Box<dyn Future<Output = sshrust_core::Result<BatchSummary>> + Send + 'a>>;

// `sshrust_core::Error` dépasse 128 octets sous Windows (types réseau plus gros) : une seule
// erreur par session, en fin de connexion, donc aucun coût mesurable à ne pas l'encapsuler.
#[allow(clippy::result_large_err)]
async fn run(
    id: TabId,
    connection: &Connection,
    secret: &SecretSlot,
    output: &mut Sender<(TabId, SftpEvent)>,
) -> sshrust_core::Result<()> {
    let session = session::open(connection, secret).await?;
    let sftp = session.open_sftp().await?;
    let home = sftp.home().await?;

    let (commands, mut orders) = unbounded_channel();
    let _ = output
        .send((
            id,
            SftpEvent::Ready {
                commands,
                home: home.clone(),
            },
        ))
        .await;
    let listing = sftp.list(&home).await.map_err(|e| crate::errors::core(&e));
    let _ = output
        .send((
            id,
            SftpEvent::Listing {
                path: home,
                result: listing,
            },
        ))
        .await;

    // Progression écrite par le transfert, relue par une horloge (~10 fois par seconde).
    let progress = Arc::new(Mutex::new(None::<BatchProgress>));
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut transfer: Option<TransferFuture<'_>> = None;

    loop {
        tokio::select! {
            order = orders.recv() => match order {
                Some(SftpCommand::List(path)) => {
                    let result = match sftp.canonicalize(&path).await {
                        Ok(path) => sftp.list(&path).await.map(|e| (path, e)),
                        Err(e) => Err(e),
                    };
                    let event = match result {
                        Ok((path, entries)) => SftpEvent::Listing { path, result: Ok(entries) },
                        Err(e) => SftpEvent::Listing { path, result: Err(crate::errors::core(&e)) },
                    };
                    let _ = output.send((id, event)).await;
                }
                Some(SftpCommand::Transfer {
                    direction,
                    local_dir,
                    remote_dir,
                    names,
                    overwrite,
                    cancel,
                }) => {
                    if transfer.is_some() {
                        continue;
                    }
                    if !overwrite {
                        let conflicts = match direction {
                            Direction::Upload => {
                                sftp.existing(&remote_dir, &names).await.unwrap_or_default()
                            }
                            Direction::Download => existing_local(&local_dir, &names),
                        };
                        if !conflicts.is_empty() {
                            let event = SftpEvent::NeedsOverwrite {
                                direction,
                                local_dir,
                                remote_dir,
                                names,
                                conflicts,
                            };
                            let _ = output.send((id, event)).await;
                            continue;
                        }
                    }
                    let sink = progress.clone();
                    let sftp = &sftp;
                    transfer = Some(Box::pin(async move {
                        let mut report = move |p: BatchProgress| {
                            if let Ok(mut slot) = sink.lock() {
                                *slot = Some(p);
                            }
                        };
                        match direction {
                            Direction::Upload => {
                                // Parcours du disque local hors des fils de l'exécuteur.
                                let (dir, list, remote) = (local_dir, names, remote_dir);
                                let plan = tokio::task::spawn_blocking(move || {
                                    plan_upload(&dir, &list, &remote)
                                })
                                .await
                                .map_err(|e| {
                                    sshrust_core::Error::sftp(sshrust_core::SftpProblem::Other(
                                        e.to_string(),
                                    ))
                                })??;
                                sftp.upload_plan(&plan, &mut report, &cancel).await
                            }
                            Direction::Download => {
                                let plan =
                                    sftp.plan_download(&remote_dir, &names, &local_dir).await?;
                                sftp.download_plan(&plan, &mut report, &cancel).await
                            }
                        }
                    }));
                }
                Some(SftpCommand::Close) | None => {
                    drop(transfer.take());
                    let _ = session.disconnect().await;
                    let _ = output.send((id, SftpEvent::Closed)).await;
                    return Ok(());
                }
            },
            result = async { transfer.as_mut().expect("garde").await }, if transfer.is_some() => {
                transfer = None;
                if let Some(p) = progress.lock().ok().and_then(|mut s| s.take()) {
                    let _ = output.send((id, SftpEvent::Progress(p))).await;
                }
                let done = result.map_err(|e| crate::errors::core(&e));
                let _ = output.send((id, SftpEvent::TransferDone(done))).await;
            }
            _ = tick.tick(), if transfer.is_some() => {
                if let Some(p) = progress.lock().ok().and_then(|mut s| s.take()) {
                    let _ = output.send((id, SftpEvent::Progress(p))).await;
                }
            }
        }
    }
}
