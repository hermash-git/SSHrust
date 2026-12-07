//! Shell interactif sur un canal SSH avec PTY.

use russh::client::Msg;
use russh::{Channel, ChannelMsg};

use crate::Result;

/// Événement produit par le shell distant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEvent {
    /// Octets à afficher (sortie standard et erreur, fusionnées par le PTY).
    Output(Vec<u8>),
    /// Le canal est fermé. `exit_status` vaut `None` si le serveur ne l'a pas envoyé
    /// (connexion coupée, processus tué par un signal).
    Closed { exit_status: Option<u32> },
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
}

impl Shell {
    pub(crate) fn new(channel: Channel<Msg>) -> Self {
        Self {
            channel,
            exit_status: None,
            closed: false,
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
                Some(ChannelMsg::Close) | None => {
                    self.closed = true;
                    return Some(ShellEvent::Closed {
                        exit_status: self.exit_status,
                    });
                }
                Some(_) => {}
            }
        }
    }
}
