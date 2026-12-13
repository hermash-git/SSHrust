//! Tunnels (redirections de ports) sur une session SSH.
//!
//! - **Local** (`ssh -L`) : SSHRUST écoute sur `bind_address:bind_port` de CE poste ; chaque
//!   connexion reçue part dans un canal `direct-tcpip` vers `dest_host:dest_port`, vu depuis
//!   le serveur.
//! - **Distant** (`ssh -R`) : le SERVEUR écoute sur `bind_address:bind_port` ; chaque connexion
//!   qu'il reçoit arrive en canal `forwarded-tcpip`, que SSHRUST relie à `dest_host:dest_port`
//!   vu depuis ce poste.
//!
//! SÉCURITÉ : écoute sur la boucle locale par défaut ; une autre adresse expose le port au
//! réseau ([`TunnelSpec::is_exposed`], à signaler dans l'interface). Côté distant, seuls les
//! canaux qui correspondent à un tunnel DEMANDÉ par cette session sont acceptés.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use russh::client::{self, Msg};
use russh::{Channel, ChannelOpenFailure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};

use crate::{Error, Result};

/// Sens de la redirection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelKind {
    /// `ssh -L` : écoute sur ce poste.
    Local,
    /// `ssh -R` : écoute sur le serveur.
    Remote,
}

/// Réglage d'un tunnel (enregistrable : aucun secret).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TunnelSpec {
    /// Nom affiché (facultatif ; sinon le résumé).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub kind: TunnelKind,
    /// Adresse d'écoute (`127.0.0.1` par défaut).
    #[serde(default = "default_bind")]
    pub bind_address: String,
    pub bind_port: u16,
    pub dest_host: String,
    pub dest_port: u16,
}

fn default_bind() -> String {
    "127.0.0.1".to_owned()
}

impl TunnelSpec {
    /// Tunnel qui écoute sur `127.0.0.1`.
    pub fn new(kind: TunnelKind, bind_port: u16, dest_host: &str, dest_port: u16) -> Self {
        Self {
            name: String::new(),
            kind,
            bind_address: default_bind(),
            bind_port,
            dest_host: dest_host.to_owned(),
            dest_port,
        }
    }

    /// Vrai si l'écoute n'est PAS limitée à la boucle locale : d'autres machines du réseau
    /// peuvent alors utiliser le tunnel.
    pub fn is_exposed(&self) -> bool {
        let address = self.bind_address.trim();
        if address.eq_ignore_ascii_case("localhost") {
            return false;
        }
        address
            .parse::<IpAddr>()
            .map_or(true, |ip| !ip.is_loopback())
    }

    /// Vérifie le réglage avant tout réseau. L'adresse d'écoute doit être une IP (ou
    /// `localhost`) : un nom résolu par DNS pourrait viser une interface inattendue.
    pub fn validate(&self) -> Result<()> {
        let invalid = |m: &str| Err(Error::InvalidTunnel(m.to_owned()));
        let address = self.bind_address.trim();
        if !address.eq_ignore_ascii_case("localhost") && address.parse::<IpAddr>().is_err() {
            return invalid("l'adresse d'écoute doit être une adresse IP (ex. 127.0.0.1)");
        }
        // Port 0 = choisi par le système (local) ou par le serveur (distant).
        if self.name.chars().any(char::is_control) || self.name.chars().count() > 80 {
            return invalid("le nom est trop long ou contient des caractères de contrôle");
        }
        if self.dest_port == 0 {
            return invalid("le port de destination doit être compris entre 1 et 65535");
        }
        let host = self.dest_host.trim();
        if host.is_empty()
            || host.len() > 253
            || host.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return invalid("l'hôte de destination est vide ou contient des espaces");
        }
        Ok(())
    }

    /// Nom affiché : le nom donné, sinon le résumé.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() {
            self.summary()
        } else {
            self.name.trim().to_owned()
        }
    }

    /// Adresses du tunnel sans le sens : `127.0.0.1:8080 → db:5432`.
    pub fn route(&self) -> String {
        format!(
            "{}:{} → {}:{}",
            self.bind_address, self.bind_port, self.dest_host, self.dest_port
        )
    }

    /// Résumé lisible : `L 127.0.0.1:8080 → db:5432`.
    pub fn summary(&self) -> String {
        let letter = match self.kind {
            TunnelKind::Local => 'L',
            TunnelKind::Remote => 'R',
        };
        format!(
            "{letter} {}:{} → {}:{}",
            self.bind_address, self.bind_port, self.dest_host, self.dest_port
        )
    }
}

/// Compteurs d'un tunnel, mis à jour en direct (lecture sans verrou).
#[derive(Debug, Default)]
pub struct TunnelStats {
    /// Octets envoyés dans le tunnel (du côté qui écoute vers la destination).
    pub sent: AtomicU64,
    /// Octets reçus de la destination.
    pub received: AtomicU64,
    /// Connexions ouvertes en ce moment.
    pub active: AtomicU32,
    /// Connexions depuis le démarrage.
    pub total: AtomicU64,
    /// Dernière erreur d'une connexion (refus du serveur, destination injoignable…).
    last_error: Mutex<Option<String>>,
}

impl TunnelStats {
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|e| e.clone())
    }

    fn fail(&self, message: String) {
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = Some(message);
        }
    }
}

/// Tunnels distants demandés par une session : (adresse, port côté serveur) → file des
/// canaux reçus. Partagé avec le gestionnaire russh.
pub(crate) type RemoteForwards =
    Arc<Mutex<HashMap<(String, u32), mpsc::UnboundedSender<Channel<Msg>>>>>;

/// Canal `forwarded-tcpip` proposé par le serveur : accepté seulement s'il correspond à un
/// tunnel distant demandé (sinon refus « interdit »).
pub(crate) async fn on_forwarded_channel(
    forwards: &RemoteForwards,
    channel: Channel<Msg>,
    address: &str,
    port: u32,
    reply: client::ChannelOpenHandle,
) {
    let target = forwards
        .lock()
        .ok()
        .and_then(|map| map.get(&(address.to_owned(), port)).cloned());
    match target {
        Some(queue) => {
            reply.accept().await;
            let _ = queue.send(channel);
        }
        None => {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await
        }
    }
}

/// Tunnel en marche. S'arrête avec [`Tunnel::stop`] (ou quand il est abandonné).
pub struct Tunnel {
    spec: TunnelSpec,
    /// Adresse réellement écoutée (port choisi par le système ou le serveur si 0 demandé).
    bound: SocketAddr,
    stats: Arc<TunnelStats>,
    stop: watch::Sender<bool>,
    /// Tunnel distant : de quoi annuler l'écoute côté serveur.
    remote: Option<(Arc<client::Handle<crate::session::Client>>, RemoteForwards)>,
}

impl Tunnel {
    pub fn spec(&self) -> &TunnelSpec {
        &self.spec
    }

    /// Adresse écoutée (port effectif).
    pub fn bound(&self) -> SocketAddr {
        self.bound
    }

    pub fn stats(&self) -> Arc<TunnelStats> {
        self.stats.clone()
    }

    /// Arrête l'écoute et coupe les connexions en cours.
    pub async fn stop(mut self) {
        let _ = self.stop.send(true);
        if let Some((handle, forwards)) = self.remote.take() {
            let key = (self.spec.bind_address.clone(), u32::from(self.bound.port()));
            if let Ok(mut map) = forwards.lock() {
                map.remove(&key);
            }
            let _ = handle.cancel_tcpip_forward(key.0, key.1).await;
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        // Sans `stop()` : l'écoute côté serveur dure jusqu'à la fin de la session, mais plus
        // aucun canal n'est accepté.
        if let Some((_, forwards)) = &self.remote
            && let Ok(mut map) = forwards.lock()
        {
            map.remove(&(self.spec.bind_address.clone(), u32::from(self.bound.port())));
        }
    }
}

/// Pause après une erreur d'acceptation d'un tunnel local.
const ACCEPT_RETRY: std::time::Duration = std::time::Duration::from_millis(100);

/// Ouvre un tunnel local : écoute sur ce poste, chaque connexion part vers la destination.
pub(crate) async fn open_local(
    handle: Arc<client::Handle<crate::session::Client>>,
    spec: TunnelSpec,
) -> Result<Tunnel> {
    spec.validate()?;
    let addr = format!("{}:{}", spec.bind_address.trim(), spec.bind_port);
    let bind = (spec.bind_address.trim(), spec.bind_port);
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|source| Error::TunnelBind {
            addr: addr.clone(),
            source,
        })?;
    let bound = listener
        .local_addr()
        .map_err(|source| Error::TunnelBind { addr, source })?;
    let stats = Arc::new(TunnelStats::default());
    let (stop, stopped) = watch::channel(false);
    let (task_stats, mut task_stop) = (stats.clone(), stopped.clone());
    let (host, port) = (spec.dest_host.trim().to_owned(), spec.dest_port);
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = task_stop.changed() => break,
                accepted = listener.accept() => accepted,
            };
            let Ok((tcp, peer)) = accepted else {
                // Erreur d'acceptation (trop de fichiers ouverts…) : sans pause, la boucle
                // réessaierait aussitôt et occuperait le processeur à 100 %.
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            };
            let (handle, stats, stop, host) = (
                handle.clone(),
                task_stats.clone(),
                stopped.clone(),
                host.clone(),
            );
            tokio::spawn(async move {
                let channel = handle
                    .channel_open_direct_tcpip(
                        host.clone(),
                        u32::from(port),
                        peer.ip().to_string(),
                        u32::from(peer.port()),
                    )
                    .await;
                match channel {
                    Ok(channel) => pipe(tcp, channel, &stats, stop).await,
                    Err(e) => stats.fail(refusal(&e, &host, port)),
                }
            });
        }
    });
    Ok(Tunnel {
        spec,
        bound,
        stats,
        stop,
        remote: None,
    })
}

/// Ouvre un tunnel distant : le serveur écoute, chaque connexion revient vers la destination
/// vue depuis ce poste.
pub(crate) async fn open_remote(
    handle: Arc<client::Handle<crate::session::Client>>,
    forwards: RemoteForwards,
    spec: TunnelSpec,
) -> Result<Tunnel> {
    spec.validate()?;
    let address = spec.bind_address.trim().to_owned();
    let port = handle
        .tcpip_forward(address.clone(), u32::from(spec.bind_port))
        .await
        .map_err(|e| match e {
            russh::Error::RequestDenied => Error::TunnelRefused {
                what: format!(
                    "d'écouter sur {address}:{} (redirections interdites ou port déjà pris)",
                    spec.bind_port
                ),
            },
            other => Error::Ssh(other),
        })?;
    // Port demandé explicitement : la réponse n'en contient pas et russh 0.66 renvoie 0.
    // Seul un port 0 demandé est remplacé par celui que le serveur a choisi.
    let port = match u16::try_from(port) {
        Ok(assigned) if spec.bind_port == 0 => assigned,
        _ => spec.bind_port,
    };
    let (queue, mut channels) = mpsc::unbounded_channel();
    if let Ok(mut map) = forwards.lock() {
        map.insert((address.clone(), u32::from(port)), queue);
    }
    let ip = address.parse().unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let stats = Arc::new(TunnelStats::default());
    let (stop, stopped) = watch::channel(false);
    let (task_stats, mut task_stop) = (stats.clone(), stopped.clone());
    let (host, dest_port) = (spec.dest_host.trim().to_owned(), spec.dest_port);
    tokio::spawn(async move {
        loop {
            let channel = tokio::select! {
                _ = task_stop.changed() => break,
                channel = channels.recv() => match channel {
                    Some(channel) => channel,
                    None => break,
                },
            };
            let (stats, stop, host) = (task_stats.clone(), stopped.clone(), host.clone());
            tokio::spawn(async move {
                match TcpStream::connect((host.as_str(), dest_port)).await {
                    Ok(tcp) => pipe(tcp, channel, &stats, stop).await,
                    Err(e) => {
                        let _ = channel.close().await;
                        stats.fail(format!("{host}:{dest_port} injoignable ({e})"));
                    }
                }
            });
        }
    });
    Ok(Tunnel {
        spec,
        bound: SocketAddr::new(ip, port),
        stats,
        stop,
        remote: Some((handle, forwards)),
    })
}

/// Message lisible pour un canal `direct-tcpip` refusé.
fn refusal(error: &russh::Error, host: &str, port: u16) -> String {
    match error {
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited) => {
            "le serveur interdit les redirections (AllowTcpForwarding)".to_owned()
        }
        russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => {
            format!("le serveur n'a pas pu joindre {host}:{port}")
        }
        other => format!("{host}:{port} : {other}"),
    }
}

/// Relie une connexion TCP et un canal SSH jusqu'à la fin de l'un des deux (ou l'arrêt du
/// tunnel), en comptant les octets.
async fn pipe(
    tcp: TcpStream,
    channel: Channel<Msg>,
    stats: &TunnelStats,
    mut stop: watch::Receiver<bool>,
) {
    stats.active.fetch_add(1, Ordering::Relaxed);
    stats.total.fetch_add(1, Ordering::Relaxed);
    let mut tcp = Counted {
        inner: tcp,
        count: &stats.sent,
    };
    let mut remote = Counted {
        inner: channel.into_stream(),
        count: &stats.received,
    };
    if !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => {}
            _ = tokio::io::copy_bidirectional(&mut tcp, &mut remote) => {}
        }
    }
    stats.active.fetch_sub(1, Ordering::Relaxed);
}

/// Flux qui compte les octets LUS (le sens « depuis ce flux »).
struct Counted<'a, S> {
    inner: S,
    count: &'a AtomicU64,
}

impl<S: AsyncRead + Unpin> AsyncRead for Counted<'_, S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        let read = buf.filled().len() - before;
        self.count.fetch_add(read as u64, Ordering::Relaxed);
        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<'_, S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_the_safe_default() {
        let spec = TunnelSpec::new(TunnelKind::Local, 8080, "db", 5432);
        assert_eq!(spec.bind_address, "127.0.0.1");
        assert!(!spec.is_exposed());
        for (address, exposed) in [
            ("localhost", false),
            ("::1", false),
            ("127.0.0.2", false),
            ("0.0.0.0", true),
            ("::", true),
            ("192.168.1.10", true),
        ] {
            let spec = TunnelSpec {
                bind_address: address.into(),
                ..spec.clone()
            };
            assert_eq!(spec.is_exposed(), exposed, "{address}");
        }
    }

    #[test]
    fn invalid_specs_are_rejected_before_any_network() {
        let ok = TunnelSpec::new(TunnelKind::Remote, 0, "localhost", 3000);
        assert!(ok.validate().is_ok());
        let bad = |f: fn(&mut TunnelSpec)| {
            let mut spec = ok.clone();
            f(&mut spec);
            assert!(
                matches!(spec.validate(), Err(Error::InvalidTunnel(_))),
                "{spec:?}"
            );
        };
        bad(|s| s.bind_address = "mon-pc.example".into());
        bad(|s| s.bind_address = String::new());
        bad(|s| s.dest_port = 0);
        bad(|s| s.dest_host = " ".into());
        bad(|s| s.dest_host = "a b".into());
        assert_eq!(ok.summary(), "R 127.0.0.1:0 → localhost:3000");
    }

    #[test]
    fn spec_round_trips_through_toml_without_bind_address() {
        let text = "kind = \"local\"\nbind_port = 8080\ndest_host = \"db\"\ndest_port = 5432\n";
        let spec: TunnelSpec = toml::from_str(text).unwrap();
        assert_eq!(spec, TunnelSpec::new(TunnelKind::Local, 8080, "db", 5432));
    }
}
