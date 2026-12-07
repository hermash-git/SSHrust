//! Tâche de session SSH portée par un abonnement iced (un par onglet).
//!
//! La tâche envoie d'abord `Ready(sender)` pour que l'interface puisse lui donner des ordres,
//! puis alterne entre ces ordres et les événements du shell.

use std::path::PathBuf;

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::{Auth, Session, ShellEvent, Target, Zeroizing};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Identifiant d'un onglet de session.
pub type TabId = u64;

/// Ce qui identifie une session (doit être `Hash`, sans aucun secret).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Connection {
    pub target: Target,
    pub key: Option<PathBuf>,
}

impl Connection {
    /// `utilisateur@hôte:port`
    pub fn label(&self) -> String {
        let t = &self.target;
        format!("{}@{}:{}", t.user, t.host, t.port)
    }
}

/// Ordres de l'interface vers la tâche de session.
#[derive(Debug)]
pub enum Command {
    Write(Vec<u8>),
    Resize(u32, u32),
    /// Ferme proprement la connexion (onglet fermé).
    Close,
}

/// Événements de la tâche de session vers l'interface.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    Ready(UnboundedSender<Command>),
    Output(Vec<u8>),
    Closed(Option<u32>),
    Failed(String),
}

/// Abonnement de la session de l'onglet `id`. Il vit tant que l'onglet existe : fermer
/// l'onglet retire l'abonnement, ce qui abandonne la tâche et la connexion.
pub fn subscription(id: TabId, connection: Connection) -> Subscription<(TabId, SessionEvent)> {
    Subscription::run_with((id, connection), stream)
}

fn stream(data: &(TabId, Connection)) -> impl Stream<Item = (TabId, SessionEvent)> + use<> {
    let (id, connection) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(id, &connection, &mut output).await {
            let _ = output
                .send((id, SessionEvent::Failed(error.to_string())))
                .await;
        }
        // Un abonnement ne doit pas se terminer seul.
        std::future::pending::<()>().await;
    })
}

/// Secrets TEMPORAIRES (jusqu'aux étapes 4 et 5) : variables d'environnement, sinon les
/// valeurs jetables du conteneur de test.
fn auth(connection: &Connection) -> Auth {
    let secret = |var: &str, default: &str| {
        Zeroizing::new(std::env::var(var).unwrap_or_else(|_| default.into()))
    };
    match &connection.key {
        None => Auth::Password(secret("SSHRUST_PASSWORD", "sshrust-test")),
        Some(path) => Auth::Key {
            path: path.clone(),
            passphrase: Some(secret("SSHRUST_PASSPHRASE", "sshrust-key-pass")),
        },
    }
}

async fn run(
    id: TabId,
    connection: &Connection,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> sshrust_core::Result<()> {
    let session = {
        let auth = auth(connection);
        Session::connect(&connection.target, &auth).await?
    };
    // Le PTY s'ouvre en 80×24 ; l'interface envoie la vraie taille dès `Ready`.
    let mut shell = session.open_shell(80, 24).await?;

    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((id, SessionEvent::Ready(commands))).await;

    loop {
        tokio::select! {
            event = shell.next_event() => match event {
                Some(ShellEvent::Output(bytes)) => {
                    let _ = output.send((id, SessionEvent::Output(bytes))).await;
                }
                Some(ShellEvent::Closed { exit_status }) => {
                    let _ = output.send((id, SessionEvent::Closed(exit_status))).await;
                    break;
                }
                None => break,
            },
            order = orders.recv() => match order {
                Some(Command::Write(bytes)) => shell.write(&bytes).await?,
                Some(Command::Resize(cols, rows)) => shell.resize(cols, rows).await?,
                Some(Command::Close) | None => break,
            },
        }
    }
    let _ = session.disconnect().await;
    Ok(())
}
