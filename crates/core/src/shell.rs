//! Shell interactif sur un canal SSH avec PTY.

use std::sync::{Arc, Mutex};

use russh::client::Msg;
use russh::{Channel, ChannelMsg};

use crate::Result;

/// Pourquoi la session s'est terminée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseReason {
    /// Le serveur a fermé le canal normalement (commande `exit`, fin du shell).
    Exited,
    /// Connexion perdue (keepalives sans réponse, erreur réseau) : reconnexion envisageable.
    ConnectionLost(LostReason),
    /// Le serveur a mis fin à la connexion (message éventuel du serveur).
    ServerDisconnected(String),
}

/// Pourquoi une connexion a été perdue.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LostReason {
    /// Keepalives sans réponse : le serveur ne répond plus.
    #[error("the server stopped responding (keepalive)")]
    Keepalive,
    #[error("prolonged inactivity")]
    Inactivity,
    /// Erreur réseau (texte du système).
    #[error("network error ({0})")]
    Network(String),
    #[error("the connection was cut")]
    Cut,
    /// Port série interrompu : câble ou adaptateur débranché (texte du système).
    #[error("serial port interrupted ({0})")]
    Device(String),
    /// Le canal s'est fermé sans raison connue.
    #[error("connection interrupted")]
    Interrupted,
    /// Autre erreur (texte technique).
    #[error("{0}")]
    Other(String),
}

impl CloseReason {
    /// Vrai si la session s'est arrêtée sans que l'utilisateur l'ait demandé.
    pub fn is_unexpected(&self) -> bool {
        !matches!(self, Self::Exited)
    }
}

/// Texte anglais pour les traces et le CLI ; l'interface traduit chaque cas.
impl std::fmt::Display for CloseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exited => f.write_str("session ended"),
            Self::ConnectionLost(why) => write!(f, "connection lost: {why}"),
            Self::ServerDisconnected(why) if why.is_empty() => {
                f.write_str("connection closed by the server")
            }
            Self::ServerDisconnected(why) => write!(f, "connection closed by the server: {why}"),
        }
    }
}

/// Raison de fin renseignée par le gestionnaire russh (`Handler::disconnected`), qui est
/// appelé AVANT la libération des canaux : elle est connue quand le canal se termine.
pub(crate) type EndSlot = Arc<Mutex<Option<CloseReason>>>;

/// Événement produit par le shell distant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    /// Octets à afficher (sortie standard et erreur, fusionnées par le PTY).
    Output(Vec<u8>),
    /// Le canal est fermé. `exit_status` vaut `None` si le serveur ne l'a pas envoyé
    /// (connexion coupée, processus tué par un signal).
    Closed {
        exit_status: Option<u32>,
        reason: CloseReason,
    },
}

/// Shell interactif ouvert par [`crate::Session::open_shell`].
///
/// `next_event` ne prend que `&mut self` sur le canal de réception : il peut être utilisé
/// dans un `tokio::select!` (il est annulable sans perte), les écritures se faisant
/// dans la branche gagnante.
pub struct Shell {
    channel: Channel<Msg>,
    exit_status: Option<u32>,
    closed: bool,
    end: EndSlot,
}

impl Shell {
    pub(crate) fn new(channel: Channel<Msg>, end: EndSlot) -> Self {
        Self {
            channel,
            exit_status: None,
            closed: false,
            end,
        }
    }

    /// Envoie des octets (frappes clavier, texte collé) au shell.
    pub async fn write(&self, bytes: &[u8]) -> Result<()> {
        self.channel.data(bytes).await?;
        Ok(())
    }

    /// Signale au serveur la nouvelle taille du terminal.
    pub async fn resize(&self, cols: u32, rows: u32) -> Result<()> {
        self.channel.window_change(cols, rows, 0, 0).await?;
        Ok(())
    }

    /// Attend le prochain événement. Renvoie `None` après [`ShellEvent::Closed`].
    pub async fn next_event(&mut self) -> Option<ShellEvent> {
        if self.closed {
            return None;
        }
        loop {
            match self.channel.wait().await {
                Some(ChannelMsg::Data { data }) => return Some(ShellEvent::Output(data.to_vec())),
                Some(ChannelMsg::ExtendedData { data, .. }) => {
                    return Some(ShellEvent::Output(data.to_vec()));
                }
                Some(ChannelMsg::ExitStatus { exit_status }) => {
                    self.exit_status = Some(exit_status);
                }
                // Piège : le serveur envoie `Eof` AVANT `ExitStatus`. On ne termine que sur
                // `Close` (ou la fin du canal) pour ne pas perdre le code de sortie.
                Some(ChannelMsg::Close) => {
                    self.closed = true;
                    return Some(ShellEvent::Closed {
                        exit_status: self.exit_status,
                        reason: CloseReason::Exited,
                    });
                }
                // Canal terminé sans `Close` : la connexion elle-même s'est arrêtée.
                None => {
                    self.closed = true;
                    let reason = self
                        .end
                        .lock()
                        .ok()
                        .and_then(|slot| slot.clone())
                        .unwrap_or(CloseReason::ConnectionLost(LostReason::Interrupted));
                    return Some(ShellEvent::Closed {
                        exit_status: self.exit_status,
                        reason,
                    });
                }
                Some(_) => {}
            }
        }
    }
}
