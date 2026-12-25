//! Shell interactif sur un canal SSH avec PTY.

use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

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

/// Taille maximale d'une sortie regroupée par [`Shell::next_batch`] (étape 26).
pub const OUTPUT_BATCH: usize = 64 * 1024;

/// Ajoute à `bytes` les sorties que `try_next` donne SANS attendre, jusqu'à `max` octets
/// (un paquet peut faire passer au-delà : il n'est jamais coupé). Renvoie l'événement
/// suivant s'il n'est pas une sortie, à rendre plus tard.
fn gather(
    bytes: &mut Vec<u8>,
    max: usize,
    mut try_next: impl FnMut() -> Option<ShellEvent>,
) -> Option<ShellEvent> {
    while bytes.len() < max {
        match try_next()? {
            ShellEvent::Output(more) => bytes.extend_from_slice(&more),
            other => return Some(other),
        }
    }
    None
}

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
    /// Événement lu par `next_batch` derrière une sortie, rendu à l'appel suivant.
    pending: Option<ShellEvent>,
}

impl Shell {
    pub(crate) fn new(channel: Channel<Msg>, end: EndSlot) -> Self {
        Self {
            channel,
            exit_status: None,
            closed: false,
            end,
            pending: None,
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

    /// Comme [`Self::next_event`], mais une sortie emporte aussi les sorties DÉJÀ arrivées,
    /// jusqu'à `max` octets : un flot donne beaucoup moins d'événements, et rien n'est
    /// attendu (aucune latence ajoutée). Annulable sans perte comme `next_event` : la seule
    /// attente est la première.
    pub async fn next_batch(&mut self, max: usize) -> Option<ShellEvent> {
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        let mut event = self.next_event().await;
        if let Some(ShellEvent::Output(bytes)) = &mut event {
            self.pending = gather(bytes, max, || {
                // Une seule tentative, sans réveil : `Pending` = rien d'arrivé.
                let mut cx = Context::from_waker(Waker::noop());
                match pin!(self.next_event()).poll(&mut cx) {
                    Poll::Ready(event) => event,
                    Poll::Pending => None,
                }
            });
        }
        event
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

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    fn out(bytes: &[u8]) -> ShellEvent {
        ShellEvent::Output(bytes.to_vec())
    }

    #[test]
    fn gather_merges_what_is_already_there_in_order() {
        let mut ready: VecDeque<ShellEvent> = [out(b"b"), out(b"cd")].into();
        let mut bytes = b"a".to_vec();
        assert_eq!(gather(&mut bytes, 1024, || ready.pop_front()), None);
        assert_eq!(bytes, b"abcd");
    }

    #[test]
    fn gather_stops_at_the_limit_without_cutting_a_packet() {
        let mut ready: VecDeque<ShellEvent> = [out(b"bcd"), out(b"e")].into();
        let mut bytes = b"a".to_vec();
        assert_eq!(gather(&mut bytes, 3, || ready.pop_front()), None);
        assert_eq!(bytes, b"abcd");
        assert_eq!(
            ready.len(),
            1,
            "le paquet suivant reste pour le prochain appel"
        );
    }

    #[test]
    fn gather_hands_back_the_end_of_the_session() {
        let closed = ShellEvent::Closed {
            exit_status: Some(0),
            reason: CloseReason::Exited,
        };
        let mut ready: VecDeque<ShellEvent> = [out(b"b"), closed.clone(), out(b"x")].into();
        let mut bytes = b"a".to_vec();
        assert_eq!(gather(&mut bytes, 1024, || ready.pop_front()), Some(closed));
        assert_eq!(bytes, b"ab");
    }
}
