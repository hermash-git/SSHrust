//! Tâche de session SSH portée par un abonnement iced (un par onglet).
//!
//! La tâche envoie d'abord `Ready(sender)` pour que l'interface puisse lui donner des ordres,
//! puis alterne entre ces ordres et les événements du shell.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::{
    Auth, CloseReason, ConnectOptions, HostAuth, Session, ShellEvent, Target, Zeroizing,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Identifiant d'un onglet de session.
pub type TabId = u64;

/// Ce qui identifie une session (doit être `Hash`, sans aucun secret).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Connection {
    /// Hôte enregistré d'origine.
    pub host_id: u64,
    pub target: Target,
    /// Méthode d'authentification (sans secret).
    pub auth: HostAuth,
}

/// Emplacement à usage unique pour le secret d'une session (mot de passe ou passphrase).
///
/// La tâche de session le VIDE en le lisant : le secret n'existe ensuite plus que le temps
/// de l'authentification. L'identité de l'emplacement (pointeur) sert de clé d'abonnement :
/// aucun secret n'entre jamais dans le hachage.
#[derive(Clone, Default)]
pub struct SecretSlot(Arc<Mutex<Option<Zeroizing<String>>>>);

impl SecretSlot {
    pub fn new(secret: Option<Zeroizing<String>>) -> Self {
        Self(Arc::new(Mutex::new(secret)))
    }

    fn take(&self) -> Option<Zeroizing<String>> {
        self.0.lock().ok().and_then(|mut slot| slot.take())
    }
}

impl Hash for SecretSlot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl PartialEq for SecretSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SecretSlot {}

impl fmt::Debug for SecretSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretSlot(***)")
    }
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
    /// Session ouverte : canal d'ordres et algorithmes négociés (barre d'état).
    Ready(UnboundedSender<Command>, Option<sshrust_core::Algorithms>),
    Output(Vec<u8>),
    /// Fin de session : code de sortie éventuel et raison (fin normale ou coupure).
    Closed(Option<u32>, CloseReason),
    /// Échec ; `retryable` : problème passager (réseau), reconnexion automatique possible.
    Failed {
        message: String,
        retryable: bool,
    },
}

/// Abonnement de la session de l'onglet `id`. Il vit tant que l'onglet existe : fermer
/// l'onglet retire l'abonnement, ce qui abandonne la tâche et la connexion.
pub fn subscription(
    id: TabId,
    connection: Connection,
    secret: SecretSlot,
) -> Subscription<(TabId, SessionEvent)> {
    Subscription::run_with((id, connection, secret), stream)
}

fn stream(
    data: &(TabId, Connection, SecretSlot),
) -> impl Stream<Item = (TabId, SessionEvent)> + use<> {
    let (id, connection, secret) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(id, &connection, &secret, &mut output).await {
            let failed = SessionEvent::Failed {
                message: error.to_string(),
                retryable: error.is_retryable(),
            };
            let _ = output.send((id, failed)).await;
        }
        // Un abonnement ne doit pas se terminer seul.
        std::future::pending::<()>().await;
    })
}

/// Réglages de connexion ; `SSHRUST_KEEPALIVE_SECS` raccourcit l'intervalle de keepalive
/// pour les essais (détection d'une coupure en ~3 × l'intervalle).
pub(crate) fn connect_options() -> ConnectOptions {
    let mut options = ConnectOptions::default();
    if let Some(secs) = std::env::var("SSHRUST_KEEPALIVE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        options.keepalive_interval = std::time::Duration::from_secs(secs.max(1));
    }
    options
}

/// Authentification à partir du secret saisi (pris dans l'emplacement, qui se vide).
pub(crate) fn auth(connection: &Connection, secret: &SecretSlot) -> Auth {
    let secret = secret.take();
    match &connection.auth {
        HostAuth::Password => Auth::Password(secret.unwrap_or_default()),
        HostAuth::Key { path } => Auth::Key {
            path: path.clone(),
            passphrase: secret,
        },
        // Aucun secret : l'agent (variable SSH_AUTH_SOCK) signe à notre place.
        HostAuth::Agent => Auth::Agent { socket: None },
    }
}

// `sshrust_core::Error` dépasse 128 octets sous Windows (types réseau plus gros) : une seule
// erreur par session, en fin de connexion, donc aucun coût mesurable à ne pas l'encapsuler.
#[allow(clippy::result_large_err)]
async fn run(
    id: TabId,
    connection: &Connection,
    secret: &SecretSlot,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> sshrust_core::Result<()> {
    let session = {
        let auth = auth(connection, secret);
        Session::connect_with(&connection.target, &auth, connect_options()).await?
    };
    // Le PTY s'ouvre en 80×24 ; l'interface envoie la vraie taille dès `Ready`.
    let mut shell = session.open_shell(80, 24).await?;

    let (commands, mut orders) = unbounded_channel();
    let algorithms = session.algorithms();
    let _ = output
        .send((id, SessionEvent::Ready(commands, algorithms)))
        .await;

    loop {
        tokio::select! {
            event = shell.next_event() => match event {
                Some(ShellEvent::Output(bytes)) => {
                    let _ = output.send((id, SessionEvent::Output(bytes))).await;
                }
                Some(ShellEvent::Closed { exit_status, reason }) => {
                    let _ = output
                        .send((id, SessionEvent::Closed(exit_status, reason)))
                        .await;
                    break;
                }
                None => break,
            },
            order = orders.recv() => match order {
                Some(Command::Write(bytes)) => shell.write(&bytes).await?,
                Some(Command::Resize(cols, rows)) => shell.resize(cols, rows).await?,
                Some(Command::Close) | None => {
                    // Fermeture demandée : déconnexion SSH propre, PUIS accusé de réception
                    // (l'application garde l'abonnement vivant jusque-là).
                    let _ = session.disconnect().await;
                    let _ = output
                        .send((id, SessionEvent::Closed(None, CloseReason::Exited)))
                        .await;
                    return Ok(());
                }
            },
        }
    }
    let _ = session.disconnect().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_slot_is_emptied_when_read() {
        let slot = SecretSlot::new(Some(Zeroizing::new("hunter2".into())));
        let clone = slot.clone();
        assert_eq!(slot.take().as_deref().map(String::as_str), Some("hunter2"));
        assert!(
            clone.take().is_none(),
            "les clones partagent le même emplacement"
        );
    }

    #[test]
    fn secret_slot_identity_and_debug() {
        let a = SecretSlot::new(Some(Zeroizing::new("hunter2".into())));
        let b = SecretSlot::new(Some(Zeroizing::new("hunter2".into())));
        assert_eq!(a, a.clone());
        assert_ne!(a, b, "deux sessions = deux emplacements distincts");
        assert!(!format!("{a:?}").contains("hunter2"));
    }
}
