//! Tâche de session SSH portée par un abonnement iced (un par onglet).
//!
//! La tâche envoie d'abord `Ready(sender)` pour que l'interface puisse lui donner des ordres,
//! puis alterne entre ces ordres et les événements du shell.

use std::collections::VecDeque;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::{
    Auth, CloseReason, ConnectOptions, HostAuth, LostReason, Protocol, Session, ShellEvent, Target,
    Zeroizing, local_shell::LocalSpec, serial::SerialSettings,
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
    /// Rebonds à traverser, du premier (joint en direct) au dernier ; vide = direct.
    pub jumps: Vec<Hop>,
    /// Journal de session (terminal seulement), choisi à l'ouverture de l'onglet : une
    /// reconnexion continue le même fichier.
    pub log: Option<Box<crate::session_log::LogSpec>>,
    /// Transport : SSH, Telnet (non chiffré, sans rebond ni authentification SSH) ou port
    /// série (`target.host` = nom du port).
    pub protocol: Protocol,
    /// Réglages de la ligne (port série seulement).
    pub serial: Option<SerialSettings>,
    /// Commande lancée dans le PTY à la place du shell de connexion (SSH seulement) :
    /// onglet « Shell dans le conteneur » du plugin Docker. Une reconnexion la relance.
    pub exec: Option<String>,
    /// Terminal local (étape 30) : shell de CETTE machine dans un pseudo-terminal, sans
    /// réseau ni secret (`host_id` = 0, `target` vide).
    pub local: Option<Box<LocalSpec>>,
}

/// Un rebond (`ProxyJump`) : sa clé est vérifiée et il s'authentifie comme un hôte direct.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Hop {
    pub host_id: u64,
    /// Nom de l'hôte enregistré (messages d'erreur).
    pub name: String,
    pub target: Target,
    pub auth: HostAuth,
}

/// Emplacement à usage unique pour le secret d'une session (mot de passe ou passphrase).
///
/// La tâche de session le VIDE en le lisant : le secret n'existe ensuite plus que le temps
/// de l'authentification. L'identité de l'emplacement (pointeur) sert de clé d'abonnement :
/// aucun secret n'entre jamais dans le hachage.
#[derive(Clone, Default)]
pub struct SecretSlot(Arc<Mutex<Secrets>>);

/// Secret de la cible et, dans l'ordre, celui de chaque rebond.
#[derive(Default)]
struct Secrets {
    target: Option<Zeroizing<String>>,
    jumps: Vec<Option<Zeroizing<String>>>,
}

impl SecretSlot {
    pub fn new(secret: Option<Zeroizing<String>>) -> Self {
        Self::with_jumps(secret, Vec::new())
    }

    /// Secret de la cible et secrets des rebonds (même ordre que `Connection::jumps`).
    pub fn with_jumps(
        secret: Option<Zeroizing<String>>,
        jumps: Vec<Option<Zeroizing<String>>>,
    ) -> Self {
        Self(Arc::new(Mutex::new(Secrets {
            target: secret,
            jumps,
        })))
    }

    /// Vide l'emplacement : (secret de la cible, secrets des rebonds).
    pub(crate) fn take_all(&self) -> (Option<Zeroizing<String>>, Vec<Option<Zeroizing<String>>>) {
        self.0
            .lock()
            .map(|mut slot| (slot.target.take(), std::mem::take(&mut slot.jumps)))
            .unwrap_or_default()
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
        if let Some(spec) = &self.local {
            return format!("{} · {}", crate::t!("local-label"), spec.shell_name());
        }
        let t = &self.target;
        match self.protocol {
            Protocol::Ssh => format!("{}@{}:{}", t.user, t.host, t.port),
            // Telnet : l'identifiant se tape dans le terminal.
            Protocol::Telnet => format!("telnet://{}:{}", t.host, t.port),
            Protocol::Serial => t.host.clone(),
        }
    }

    pub fn is_telnet(&self) -> bool {
        self.protocol == Protocol::Telnet
    }

    /// Session SSH (pas Telnet, série ni terminal local) : SFTP, tunnels, rebonds,
    /// reconnexion automatique.
    pub fn is_ssh(&self) -> bool {
        self.protocol == Protocol::Ssh && self.local.is_none()
    }

    /// Terminal local (étape 30).
    pub fn is_local(&self) -> bool {
        self.local.is_some()
    }

    /// Onglet de terminal local : shell de cette machine.
    pub fn local(spec: LocalSpec) -> Self {
        Self {
            host_id: 0,
            target: Target {
                host: String::new(),
                port: 0,
                user: String::new(),
                host_key: sshrust_core::HostKeyPolicy::Fingerprint(String::new()),
            },
            auth: HostAuth::Password,
            jumps: Vec::new(),
            log: None,
            protocol: Protocol::Ssh,
            serial: None,
            exec: None,
            local: Some(Box::new(spec)),
        }
    }

    /// Réglages de la ligne d'une session série (9600 8N1 par défaut).
    pub fn serial_settings(&self) -> SerialSettings {
        self.serial.unwrap_or_default()
    }
}

/// Ordres de l'interface vers la tâche de session.
#[derive(Debug)]
pub enum Command {
    Write(Vec<u8>),
    /// Comme `Write`, pour un secret (mot de passe à la demande, secret d'action) : le
    /// tampon est effacé une fois envoyé.
    WriteSecret(Zeroizing<Vec<u8>>),
    Resize(u32, u32),
    /// Ferme proprement la connexion (onglet fermé).
    Close,
}

/// Taille d'un morceau d'envoi (étape 26).
pub const WRITE_CHUNK: usize = 64 * 1024;

/// Découpe un envoi en morceaux d'au plus `chunk` octets (+1), jamais entre `\r` et `\n` :
/// Telnet code un `\r` seul autrement que `\r\n`.
pub fn split_write(bytes: Vec<u8>, chunk: usize) -> Vec<Vec<u8>> {
    if bytes.len() <= chunk {
        return vec![bytes];
    }
    let mut parts = Vec::with_capacity(bytes.len() / chunk + 1);
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + chunk).min(bytes.len());
        if end < bytes.len() && bytes[end - 1] == b'\r' && bytes[end] == b'\n' {
            end += 1;
        }
        parts.push(bytes[start..end].to_vec());
        start = end;
    }
    parts
}

/// Envois en attente, dans l'ordre (étape 26) : un gros collage part par morceaux, entre
/// lesquels la session lit la sortie et traite redimensionnement et fermeture. Les frappes
/// suivantes passent derrière le collage, jamais au milieu.
#[derive(Default)]
struct Outbox(VecDeque<Command>);

impl Outbox {
    fn push(&mut self, command: Command) {
        match command {
            Command::Write(bytes) => self.0.extend(
                split_write(bytes, WRITE_CHUNK)
                    .into_iter()
                    .map(Command::Write),
            ),
            other => self.0.push_back(other),
        }
    }

    fn pop(&mut self) -> Option<Command> {
        self.0.pop_front()
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Événements de la tâche de session vers l'interface.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Session ouverte : canal d'ordres et algorithmes négociés (barre d'état).
    Ready(UnboundedSender<Command>, Option<sshrust_core::Algorithms>),
    Output(Vec<u8>),
    /// Journal ouvert (chemin du fichier) ou impossible à ouvrir (la session continue).
    Log(Result<std::path::PathBuf, String>),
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

/// Flux d’événements d’une session (aussi utilisé tel quel par les tests de bout en bout).
pub fn stream(
    data: &(TabId, Connection, SecretSlot),
) -> impl Stream<Item = (TabId, SessionEvent)> + use<> {
    let (id, connection, secret) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(id, &connection, &secret, &mut output).await {
            let failed = SessionEvent::Failed {
                message: crate::errors::core(&error),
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

/// Authentification à partir du secret saisi.
fn auth(method: &HostAuth, secret: Option<Zeroizing<String>>) -> Auth {
    match method {
        // `Inherit` : jamais dans un hôte résolu ; mot de passe par défaut.
        HostAuth::Password | HostAuth::Inherit => Auth::Password(secret.unwrap_or_default()),
        HostAuth::Key { path } => Auth::Key {
            path: path.clone(),
            passphrase: secret,
        },
        // Aucun secret : l'agent (variable SSH_AUTH_SOCK) signe à notre place.
        HostAuth::Agent => Auth::Agent { socket: None },
    }
}

/// Ouvre la session SSH de `connection` : en direct, ou de rebond en rebond (clé vérifiée et
/// authentification à CHAQUE saut). Les secrets sont pris dans l'emplacement, qui se vide.
#[allow(clippy::result_large_err)]
pub(crate) async fn open(
    connection: &Connection,
    secret: &SecretSlot,
) -> sshrust_core::Result<Session> {
    let (secret, mut jump_secrets) = secret.take_all();
    jump_secrets.resize_with(connection.jumps.len(), || None);
    let options = connect_options();
    let mut route: Option<Session> = None;
    for (hop, secret) in connection.jumps.iter().zip(jump_secrets) {
        let auth = auth(&hop.auth, secret);
        let session = match route.take() {
            None => Session::connect_with(&hop.target, &auth, options).await,
            Some(via) => via.connect_through(&hop.target, &auth, options).await,
        };
        route = Some(session.map_err(|e| sshrust_core::Error::Jump {
            jump: hop.name.clone(),
            source: Box::new(e),
        })?);
    }
    let auth = auth(&connection.auth, secret);
    match route {
        None => Session::connect_with(&connection.target, &auth, options).await,
        Some(via) => {
            via.connect_through(&connection.target, &auth, options)
                .await
        }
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
    if let Some(spec) = &connection.local {
        return run_local(id, connection, spec, output).await;
    }
    match connection.protocol {
        Protocol::Telnet => return run_telnet(id, connection, output).await,
        Protocol::Serial => return run_serial(id, connection, output).await,
        Protocol::Ssh => {}
    }
    let session = open(connection, secret).await?;
    // Le PTY s'ouvre en 80×24 ; l'interface envoie la vraie taille dès `Ready`.
    let mut shell = match &connection.exec {
        Some(command) => session.open_exec(80, 24, command).await?,
        None => session.open_shell(80, 24).await?,
    };

    let (commands, mut orders) = unbounded_channel();
    let algorithms = session.algorithms();
    let _ = output
        .send((id, SessionEvent::Ready(commands, algorithms)))
        .await;
    let log = start_log(id, connection, output).await;

    let mut outbox = Outbox::default();
    loop {
        tokio::select! {
            // Un morceau d'envoi par tour : la sortie et les ordres passent entre deux.
            _ = std::future::ready(()), if !outbox.is_empty() => match outbox.pop() {
                Some(Command::Write(bytes)) => shell.write(&bytes).await?,
                Some(Command::WriteSecret(bytes)) => shell.write(&bytes).await?,
                _ => {}
            },
            // Étape 26 : une sortie emporte ce qui est déjà arrivé (moins de messages vers
            // l'interface pendant un flot, sans attente ajoutée).
            event = shell.next_batch(sshrust_core::OUTPUT_BATCH) => match event {
                Some(ShellEvent::Output(bytes)) => {
                    if let Some(log) = &log {
                        log.write(&bytes);
                    }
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
                Some(write @ (Command::Write(_) | Command::WriteSecret(_))) => outbox.push(write),
                Some(Command::Resize(cols, rows)) => shell.resize(cols, rows).await?,
                Some(Command::Close) | None => {
                    // Fermeture demandée : déconnexion SSH propre, PUIS accusé de réception
                    // (l'application garde l'abonnement vivant jusque-là).
                    let _ = session.disconnect().await;
                    close_log(log).await;
                    let _ = output
                        .send((id, SessionEvent::Closed(None, CloseReason::Exited)))
                        .await;
                    return Ok(());
                }
            },
        }
    }
    close_log(log).await;
    let _ = session.disconnect().await;
    Ok(())
}

/// Ouvre le journal de session demandé et l'annonce à l'interface (chemin, ou erreur : la
/// session continue sans journal).
async fn start_log(
    id: TabId,
    connection: &Connection,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> Option<crate::session_log::SessionLog> {
    let spec = connection.log.as_ref()?;
    match crate::session_log::SessionLog::start(spec) {
        Ok(log) => {
            let _ = output
                .send((id, SessionEvent::Log(Ok(spec.path.clone()))))
                .await;
            Some(log)
        }
        Err(error) => {
            let why = format!("{} : {error}", spec.path.display());
            let _ = output.send((id, SessionEvent::Log(Err(why)))).await;
            None
        }
    }
}

/// Session Telnet (étape 24) : connexion TCP en clair, négociation minimale du cœur
/// (`sshrust_core::telnet`), mêmes événements qu'une session SSH (sans algorithmes).
#[allow(clippy::result_large_err)]
async fn run_telnet(
    id: TabId,
    connection: &Connection,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> sshrust_core::Result<()> {
    use sshrust_core::telnet::{self, Telnet};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let target = &connection.target;
    let stream = telnet::connect(&target.host, target.port).await?;
    let (mut reader, mut writer) = stream.into_split();
    // Taille provisoire : l'interface envoie la vraie dès `Ready` (comme le PTY SSH).
    let mut codec = Telnet::new(80, 24);
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((id, SessionEvent::Ready(commands, None))).await;
    let log = start_log(id, connection, output).await;

    let lost = |e: std::io::Error| CloseReason::ConnectionLost(LostReason::Network(e.to_string()));
    // Une lecture prend tout ce qui attend dans le tampon du système (regroupement, étape 26).
    let mut buffer = vec![0u8; sshrust_core::OUTPUT_BATCH];
    let mut outbox = Outbox::default();
    let reason = loop {
        tokio::select! {
            _ = std::future::ready(()), if !outbox.is_empty() => {
                let bytes = Zeroizing::new(match outbox.pop() {
                    Some(Command::Write(bytes)) => codec.send(&bytes),
                    Some(Command::WriteSecret(bytes)) => codec.send(&bytes),
                    _ => Vec::new(),
                });
                if !bytes.is_empty() && let Err(e) = writer.write_all(&bytes).await {
                    break lost(e);
                }
            }
            read = reader.read(&mut buffer) => match read {
                // Fin normale : le serveur ferme après `exit` (ou un échec de connexion).
                Ok(0) => break CloseReason::Exited,
                Ok(n) => {
                    let received = codec.receive(&buffer[..n]);
                    if !received.replies.is_empty()
                        && let Err(e) = writer.write_all(&received.replies).await
                    {
                        break lost(e);
                    }
                    if !received.data.is_empty() {
                        if let Some(log) = &log {
                            log.write(&received.data);
                        }
                        let _ = output.send((id, SessionEvent::Output(received.data))).await;
                    }
                }
                Err(e) => break lost(e),
            },
            order = orders.recv() => {
                let bytes = Zeroizing::new(match order {
                    Some(write @ (Command::Write(_) | Command::WriteSecret(_))) => {
                        outbox.push(write);
                        Vec::new()
                    }
                    Some(Command::Resize(cols, rows)) => codec.resize(
                        u16::try_from(cols).unwrap_or(u16::MAX),
                        u16::try_from(rows).unwrap_or(u16::MAX),
                    ),
                    Some(Command::Close) | None => {
                        let _ = writer.shutdown().await;
                        close_log(log).await;
                        let _ = output
                            .send((id, SessionEvent::Closed(None, CloseReason::Exited)))
                            .await;
                        return Ok(());
                    }
                });
                if !bytes.is_empty() && let Err(e) = writer.write_all(&bytes).await {
                    break lost(e);
                }
            }
        }
    };
    close_log(log).await;
    let _ = output.send((id, SessionEvent::Closed(None, reason))).await;
    Ok(())
}

/// Session sur un port série (étape 24b) : liaison ouverte hors de la boucle asynchrone,
/// mêmes événements qu'une session SSH (pas de taille de fenêtre : `Resize` est ignoré).
#[allow(clippy::result_large_err)]
async fn run_serial(
    id: TabId,
    connection: &Connection,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> sshrust_core::Result<()> {
    use sshrust_core::serial::{SerialEvent, SerialLink};

    let port = connection.target.host.clone();
    let settings = connection.serial_settings();
    let mut link = tokio::task::spawn_blocking(move || SerialLink::open(&port, &settings))
        .await
        .map_err(|e| sshrust_core::Error::Serial {
            port: connection.target.host.clone(),
            source: std::io::Error::other(e.to_string()).into(),
        })??;
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((id, SessionEvent::Ready(commands, None))).await;
    let log = start_log(id, connection, output).await;

    let reason = loop {
        tokio::select! {
            event = link.next() => match event {
                Some(SerialEvent::Data(mut bytes)) => {
                    // Regroupement (étape 26) : ce qui est déjà arrivé part avec.
                    let mut lost = None;
                    while bytes.len() < sshrust_core::OUTPUT_BATCH {
                        match link.try_next() {
                            Some(SerialEvent::Data(more)) => bytes.extend_from_slice(&more),
                            Some(SerialEvent::Lost(why)) => {
                                lost = Some(why);
                                break;
                            }
                            None => break,
                        }
                    }
                    if let Some(log) = &log {
                        log.write(&bytes);
                    }
                    let _ = output.send((id, SessionEvent::Output(bytes))).await;
                    if let Some(why) = lost {
                        break CloseReason::ConnectionLost(LostReason::Device(why));
                    }
                }
                // Câble débranché, adaptateur retiré…
                Some(SerialEvent::Lost(why)) => {
                    break CloseReason::ConnectionLost(LostReason::Device(why));
                }
                None => break CloseReason::ConnectionLost(LostReason::Cut),
            },
            order = orders.recv() => match order {
                Some(Command::Write(bytes)) => link.write(&bytes),
                Some(Command::WriteSecret(bytes)) => link.write(&bytes),
                Some(Command::Resize(..)) => {}
                Some(Command::Close) | None => {
                    // Port rendu AVANT d'annoncer la fin : « Reconnecter » peut le rouvrir.
                    let _ = tokio::task::spawn_blocking(move || link.close()).await;
                    close_log(log).await;
                    let _ = output
                        .send((id, SessionEvent::Closed(None, CloseReason::Exited)))
                        .await;
                    return Ok(());
                }
            },
        }
    };
    let _ = tokio::task::spawn_blocking(move || link.close()).await;
    close_log(log).await;
    let _ = output.send((id, SessionEvent::Closed(None, reason))).await;
    Ok(())
}

/// Terminal local (étape 30) : shell de cette machine dans un pseudo-terminal ; mêmes
/// événements qu'une session SSH, sans algorithmes. Fermer l'onglet arrête le shell.
#[allow(clippy::result_large_err)]
async fn run_local(
    id: TabId,
    connection: &Connection,
    spec: &LocalSpec,
    output: &mut Sender<(TabId, SessionEvent)>,
) -> sshrust_core::Result<()> {
    use sshrust_core::local_shell::{LocalEvent, LocalShell};

    // Taille provisoire : l'interface envoie la vraie dès `Ready`.
    let mut shell =
        LocalShell::spawn(spec, 80, 24).map_err(|source| sshrust_core::Error::Local {
            program: spec.shell_name(),
            source,
        })?;
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((id, SessionEvent::Ready(commands, None))).await;
    let log = start_log(id, connection, output).await;

    let mut outbox = Outbox::default();
    let code = loop {
        tokio::select! {
            _ = std::future::ready(()), if !outbox.is_empty() => {
                // Écriture impossible : le shell est parti, sa fin arrive par `next`.
                let _ = match outbox.pop() {
                    Some(Command::Write(bytes)) => shell.write(&bytes).await,
                    Some(Command::WriteSecret(bytes)) => shell.write(&bytes).await,
                    _ => Ok(()),
                };
            }
            event = shell.next() => match event {
                Some(LocalEvent::Output(bytes)) => {
                    if let Some(log) = &log {
                        log.write(&bytes);
                    }
                    let _ = output.send((id, SessionEvent::Output(bytes))).await;
                }
                Some(LocalEvent::Exited(code)) => break code,
                None => break None,
            },
            order = orders.recv() => match order {
                Some(write @ (Command::Write(_) | Command::WriteSecret(_))) => outbox.push(write),
                Some(Command::Resize(cols, rows)) => shell.resize(
                    u16::try_from(cols).unwrap_or(u16::MAX),
                    u16::try_from(rows).unwrap_or(u16::MAX),
                ),
                Some(Command::Close) | None => {
                    shell.close();
                    close_log(log).await;
                    let _ = output
                        .send((id, SessionEvent::Closed(None, CloseReason::Exited)))
                        .await;
                    return Ok(());
                }
            },
        }
    };
    shell.close();
    close_log(log).await;
    // Code négatif (Windows) : gardé tel quel en bits.
    let status = code.map(|c| c as u32);
    let _ = output
        .send((id, SessionEvent::Closed(status, CloseReason::Exited)))
        .await;
    Ok(())
}

/// Termine le journal (ligne en cours écrite, fichier sur le disque) hors de la tâche
/// asynchrone.
async fn close_log(log: Option<crate::session_log::SessionLog>) {
    if let Some(log) = log {
        let _ = tokio::task::spawn_blocking(move || log.close()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_write_is_split_in_order_but_never_between_cr_and_lf() {
        assert_eq!(split_write(b"abc".to_vec(), 4), vec![b"abc".to_vec()]);
        assert_eq!(
            split_write(b"abcdefghij".to_vec(), 4),
            vec![b"abcd".to_vec(), b"efgh".to_vec(), b"ij".to_vec()]
        );
        // Coupure prévue entre « \r » et « \n » : le « \n » reste avec son « \r ».
        assert_eq!(
            split_write(b"abc\r\ndef".to_vec(), 4),
            vec![b"abc\r\n".to_vec(), b"def".to_vec()]
        );
        let big: Vec<u8> = (0..5_000_000u32).map(|i| (i % 251) as u8).collect();
        let parts = split_write(big.clone(), WRITE_CHUNK);
        assert!(parts.iter().all(|p| p.len() <= WRITE_CHUNK + 1));
        assert_eq!(parts.concat(), big);
    }

    #[test]
    fn typing_waits_behind_a_paste_in_order() {
        let mut outbox = Outbox::default();
        outbox.push(Command::Write(vec![b'x'; WRITE_CHUNK * 3]));
        outbox.push(Command::Write(b"tape".to_vec()));
        let mut sent = Vec::new();
        while let Some(command) = outbox.pop() {
            let Command::Write(bytes) = command else {
                panic!("seuls les envois passent par la file");
            };
            sent.push(bytes);
        }
        assert_eq!(sent.len(), 4, "3 morceaux de collage, puis la frappe");
        assert_eq!(sent[3], b"tape");
    }

    #[test]
    fn secret_slot_is_emptied_when_read() {
        let slot = SecretSlot::new(Some(Zeroizing::new("hunter2".into())));
        let clone = slot.clone();
        let (secret, _) = slot.take_all();
        assert_eq!(secret.as_deref().map(String::as_str), Some("hunter2"));
        assert!(
            clone.take_all().0.is_none(),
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

    fn docker_target(fingerprint: &str) -> Target {
        Target {
            host: "127.0.0.1".into(),
            port: 2222,
            user: "test".into(),
            host_key: sshrust_core::HostKeyPolicy::Fingerprint(fingerprint.into()),
        }
    }

    /// Connexion de l'application à travers un rebond (le serveur se rejoint lui-même) ;
    /// une clé de rebond fausse bloque et nomme le rebond.
    #[tokio::test]
    #[ignore = "nécessite le conteneur Docker"]
    async fn open_goes_through_jumps_and_names_a_blocked_one() {
        let fp = std::env::var("SSHRUST_TEST_FP").expect("SSHRUST_TEST_FP");
        let connection = |jump_fp: &str| Connection {
            host_id: 2,
            target: docker_target(&fp),
            auth: HostAuth::Password,
            jumps: vec![Hop {
                host_id: 1,
                name: "bastion".into(),
                target: docker_target(jump_fp),
                auth: HostAuth::Password,
            }],
            log: None,
            protocol: sshrust_core::Protocol::Ssh,
            serial: None,
            exec: None,
            local: None,
        };
        let secrets = || {
            SecretSlot::with_jumps(
                Some(Zeroizing::new("sshrust-test".into())),
                vec![Some(Zeroizing::new("sshrust-test".into()))],
            )
        };
        let session = open(&connection(&fp), &secrets())
            .await
            .expect("par le rebond");
        let sftp = session.open_sftp().await.expect("SFTP par le rebond");
        assert!(!sftp.home().await.unwrap().is_empty());
        session.disconnect().await.unwrap();

        let wrong = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let error = open(&connection(wrong), &secrets()).await.err().unwrap();
        assert!(
            matches!(&error, sshrust_core::Error::Jump { jump, .. } if jump == "bastion"),
            "{error}"
        );
        assert!(!error.is_retryable());
    }
}
