//! Connexion SSH : transport, vérification de l'empreinte d'hôte, authentification.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::keys::{PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{client, kex};
use zeroize::Zeroizing;

use crate::error::{AgentProblem, AuthMethod, ChannelRequest, Refusal};
use crate::known_hosts::{self, HostKeyStatus, KnownHosts};
use crate::shell::{CloseReason, EndSlot, LostReason, Shell};
use crate::{Error, Result};

/// Intervalle entre deux keepalives SSH (sans trafic reçu du serveur).
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
/// Nombre de keepalives sans réponse avant de considérer la connexion perdue : une coupure
/// est détectée en ~45 s (compromis entre réactivité et micro-coupures Wi-Fi).
pub const KEEPALIVE_MAX: usize = 3;

/// Réglages de connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectOptions {
    pub keepalive_interval: Duration,
    pub keepalive_max: usize,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            keepalive_interval: KEEPALIVE_INTERVAL,
            keepalive_max: KEEPALIVE_MAX,
        }
    }
}
/// Délai maximal d'établissement d'une connexion (TCP + échange de clés).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Comment juger la clé présentée par le serveur. Jamais d'acceptation silencieuse.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostKeyPolicy {
    /// Empreinte attendue exacte (`SHA256:…`, format de `ssh-keygen -lf`) : tests, CLI.
    Fingerprint(String),
    /// Fichiers `known_hosts` : inconnue ou modifiée = erreur explicite.
    KnownHosts(KnownHosts),
}

/// Serveur à joindre.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub host_key: HostKeyPolicy,
}

/// Méthode d'authentification. Les secrets s'effacent de la mémoire à la destruction.
pub enum Auth {
    Password(Zeroizing<String>),
    Key {
        path: PathBuf,
        passphrase: Option<Zeroizing<String>>,
    },
    /// Agent SSH : les clés privées restent dans l'agent, qui signe à notre place.
    /// `socket` : chemin de l'agent ; `None` = variable `SSH_AUTH_SOCK` (Unix uniquement).
    Agent {
        socket: Option<PathBuf>,
    },
}

// Debug écrit à la main : ne jamais afficher un secret, même en débogage.
impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Password(***)"),
            Self::Key { path, passphrase } => f
                .debug_struct("Key")
                .field("path", path)
                .field("passphrase", &passphrase.as_ref().map(|_| "***"))
                .finish(),
            Self::Agent { socket } => f.debug_struct("Agent").field("socket", socket).finish(),
        }
    }
}

/// Session SSH authentifiée.
pub struct Session {
    /// Partagé avec les tâches des tunnels.
    pub(crate) handle: Arc<client::Handle<Client>>,
    slots: Slots,
    /// `hôte:port` du serveur (messages d'erreur des rebonds).
    address: String,
    /// Rebond qui porte cette connexion (`ProxyJump`) : gardé en vie avec elle.
    via: Option<Box<Session>>,
}

/// Chemin vers un serveur : TCP direct, ou canal `direct-tcpip` ouvert par un rebond.
#[derive(Clone, Copy)]
enum Route<'a> {
    Direct,
    Via(&'a Session),
}

/// Algorithmes négociés lors de l'échange de clés (affichage seulement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Algorithms {
    /// Échange de clés (`mlkem768x25519-sha256`, `curve25519-sha256`…).
    pub kex: String,
    /// Type de la clé d'hôte (`ssh-ed25519`, `rsa-sha2-512`…).
    pub host_key: String,
    /// Chiffrement client → serveur (`chacha20-poly1305@openssh.com`…).
    pub cipher: String,
}

/// État partagé entre le gestionnaire russh et la session.
#[derive(Clone, Default)]
struct Slots {
    /// Raison de fin de la connexion, lue par le shell quand son canal se termine.
    end: EndSlot,
    algorithms: Arc<Mutex<Option<Algorithms>>>,
    /// Tunnels distants demandés (seuls leurs canaux sont acceptés).
    forwards: crate::tunnel::RemoteForwards,
}

impl Session {
    fn new(handle: client::Handle<Client>, slots: Slots, target: &Target) -> Self {
        Self {
            handle: Arc::new(handle),
            slots,
            address: format!("{}:{}", target.host, target.port),
            via: None,
        }
    }

    /// Ouvre un tunnel (`-L` ou `-R`) sur cette connexion. Il vit tant que la valeur
    /// renvoyée n'est pas arrêtée ou abandonnée, et au plus aussi longtemps que la session.
    pub async fn open_tunnel(&self, spec: crate::TunnelSpec) -> Result<crate::Tunnel> {
        match spec.kind {
            crate::TunnelKind::Local => crate::tunnel::open_local(self.handle.clone(), spec).await,
            crate::TunnelKind::Remote => {
                crate::tunnel::open_remote(self.handle.clone(), self.slots.forwards.clone(), spec)
                    .await
            }
        }
    }

    /// Se connecte, vérifie l'empreinte d'hôte puis s'authentifie.
    ///
    /// La clé privée éventuelle est chargée AVANT toute connexion : une mauvaise passphrase
    /// échoue immédiatement, sans trafic réseau.
    pub async fn connect(target: &Target, auth: &Auth) -> Result<Self> {
        Self::connect_with(target, auth, ConnectOptions::default()).await
    }

    /// Comme [`Session::connect`], avec des réglages explicites (keepalive).
    pub async fn connect_with(
        target: &Target,
        auth: &Auth,
        options: ConnectOptions,
    ) -> Result<Self> {
        Self::open(target, auth, options, Route::Direct).await
    }

    /// Se connecte à `target` À TRAVERS cette session, qui sert de rebond (`ProxyJump`) :
    /// un canal `direct-tcpip` vers `target` porte la nouvelle connexion.
    ///
    /// La clé d'hôte de `target` est vérifiée exactement comme en direct (sa propre
    /// politique : confirmation ou blocage) et `auth` lui est propre. La session renvoyée
    /// garde ce rebond en vie ; plusieurs rebonds = appels enchaînés.
    pub async fn connect_through(
        self,
        target: &Target,
        auth: &Auth,
        options: ConnectOptions,
    ) -> Result<Self> {
        let mut session = Self::open(target, auth, options, Route::Via(&self)).await?;
        session.via = Some(Box::new(self));
        Ok(session)
    }

    /// Lit la clé d'hôte de `host:port` À TRAVERS cette session (rebond), sans l'accepter ni
    /// s'authentifier : la confirmation de chaque saut se fait comme en direct
    /// ([`probe_host_key`]).
    pub async fn probe_host_key(&self, host: &str, port: u16) -> Result<PublicKey> {
        let seen = Arc::new(Mutex::new(None));
        let check = Check::Probe(seen.clone());
        let result = transport_via(self, host, port, check, ConnectOptions::default()).await;
        let key = seen.lock().ok().and_then(|mut k| k.take());
        match (result, key) {
            (_, Some(key)) => Ok(key),
            (Err(error), None) => Err(error),
            (Ok(_), None) => unreachable!("une sonde refuse toujours la clé"),
        }
    }

    async fn open(
        target: &Target,
        auth: &Auth,
        options: ConnectOptions,
        route: Route<'_>,
    ) -> Result<Self> {
        match auth {
            Auth::Password(password) => {
                let (mut handle, slots) = open_transport(target, options, route).await?;
                // Limite connue : russh recopie le mot de passe dans un `String` interne
                // qui n'est pas effacé. `Zeroizing` ne protège que notre propre copie.
                let result = handle
                    .authenticate_password(target.user.as_str(), password.as_str())
                    .await?;
                ensure_success(result.success(), target, AuthMethod::Password)?;
                Ok(Self::new(handle, slots, target))
            }
            Auth::Key { path, passphrase } => {
                let key = load_key(path, passphrase.as_ref().map(|p| p.as_str()))?;
                let (mut handle, slots) = open_transport(target, options, route).await?;
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), None);
                let result = handle
                    .authenticate_publickey(target.user.as_str(), key)
                    .await?;
                ensure_success(result.success(), target, AuthMethod::PublicKey)?;
                Ok(Self::new(handle, slots, target))
            }
            Auth::Agent { socket } => {
                authenticate_with_agent(target, socket.as_deref(), options, route).await
            }
        }
    }

    /// Algorithmes négociés (le dernier échange de clés l'emporte).
    pub fn algorithms(&self) -> Option<Algorithms> {
        self.slots.algorithms.lock().ok().and_then(|a| a.clone())
    }

    /// Ouvre un shell interactif avec un PTY `xterm-256color` de `cols` × `rows`.
    ///
    /// Le PTY et le shell sont demandés avec réponse : un refus du serveur donne une erreur
    /// claire au lieu d'un terminal muet.
    pub async fn open_shell(&self, cols: u32, rows: u32) -> Result<Shell> {
        let mut channel = self.handle.channel_open_session().await?;
        channel
            .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        expect_success(&mut channel, ChannelRequest::Pty).await?;
        channel.request_shell(true).await?;
        expect_success(&mut channel, ChannelRequest::Shell).await?;
        Ok(Shell::new(channel, self.slots.end.clone()))
    }

    /// Comme [`Session::open_shell`], mais lance `command` dans le PTY au lieu du shell de
    /// connexion (onglet « Shell dans le conteneur »).
    pub async fn open_exec(&self, cols: u32, rows: u32, command: &str) -> Result<Shell> {
        let mut channel = self.handle.channel_open_session().await?;
        channel
            .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        expect_success(&mut channel, ChannelRequest::Pty).await?;
        channel.exec(true, command).await?;
        expect_success(&mut channel, ChannelRequest::Shell).await?;
        Ok(Shell::new(channel, self.slots.end.clone()))
    }

    /// Ouvre une session SFTP sur un nouveau canal de cette connexion.
    pub async fn open_sftp(&self) -> Result<crate::Sftp> {
        let mut channel = self.handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        expect_success(&mut channel, ChannelRequest::Sftp).await?;
        crate::Sftp::new(channel.into_stream()).await
    }

    /// Vrai si la connexion est terminée (coupure, keepalive sans réponse, déconnexion du
    /// serveur) ; [`Session::end_reason`] dit pourquoi.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Raison de la fin de connexion, si elle est connue.
    pub fn end_reason(&self) -> Option<CloseReason> {
        self.slots.end.lock().ok().and_then(|end| end.clone())
    }

    /// Ferme proprement la connexion, puis ses rebonds éventuels (du plus proche au plus
    /// lointain).
    pub async fn disconnect(&self) -> Result<()> {
        self.handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await?;
        let mut jump = self.via.as_deref();
        while let Some(session) = jump {
            let _ = session
                .handle
                .disconnect(russh::Disconnect::ByApplication, "", "en")
                .await;
            jump = session.via.as_deref();
        }
        Ok(())
    }
}

/// Agent SSH du système sous un type commun : socket Unix, tube nommé Windows ou Pageant.
type Agent = russh::keys::agent::client::AgentClient<
    Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin>,
>;

/// Tube nommé du service « OpenSSH Authentication Agent » de Windows.
#[cfg(windows)]
const OPENSSH_AGENT_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

/// Agent Unix : `socket` explicite, sinon `SSH_AUTH_SOCK`.
#[cfg(unix)]
async fn connect_agent(socket: Option<&Path>) -> Result<Agent> {
    use russh::keys::agent::client::AgentClient;

    match socket {
        Some(path) => AgentClient::connect_uds(path).await,
        None => AgentClient::connect_env().await,
    }
    .map(AgentClient::dynamic)
    .map_err(|e| match e {
        russh::keys::Error::EnvVar(_) => Error::Agent(AgentProblem::NoEnvVar),
        russh::keys::Error::BadAuthSock => Error::Agent(AgentProblem::SocketNotFound),
        other => Error::Agent(AgentProblem::Other(other.to_string())),
    })
}

/// Agent Windows : tube nommé explicite (`socket` ou `SSH_AUTH_SOCK`), sinon le service
/// « OpenSSH Authentication Agent », sinon Pageant (PuTTY).
#[cfg(windows)]
async fn connect_agent(socket: Option<&Path>) -> Result<Agent> {
    use russh::keys::agent::client::AgentClient;

    let explicit = socket
        .map(|p| p.as_os_str().to_owned())
        .or_else(|| std::env::var_os("SSH_AUTH_SOCK"));
    if let Some(pipe) = explicit {
        return AgentClient::connect_named_pipe(&pipe)
            .await
            .map(AgentClient::dynamic)
            .map_err(|e| {
                Error::Agent(AgentProblem::Unreachable {
                    pipe: pipe.to_string_lossy().into_owned(),
                    detail: e.to_string(),
                })
            });
    }
    if let Ok(agent) = AgentClient::connect_named_pipe(OPENSSH_AGENT_PIPE).await {
        return Ok(agent.dynamic());
    }
    AgentClient::connect_pageant()
        .await
        .map(AgentClient::dynamic)
        .map_err(|_| Error::Agent(AgentProblem::NotRunning))
}

#[cfg(not(any(unix, windows)))]
async fn connect_agent(_socket: Option<&Path>) -> Result<Agent> {
    Err(Error::Agent(AgentProblem::Unsupported))
}

/// Authentification par agent : chaque clé de l'agent est proposée jusqu'à acceptation.
async fn authenticate_with_agent(
    target: &Target,
    socket: Option<&Path>,
    options: ConnectOptions,
    route: Route<'_>,
) -> Result<Session> {
    let agent_error = |e: russh::keys::Error| Error::Agent(AgentProblem::Other(e.to_string()));
    let mut agent = connect_agent(socket).await?;
    let identities = agent.request_identities().await.map_err(agent_error)?;
    if identities.is_empty() {
        return Err(Error::Agent(AgentProblem::Empty));
    }

    // L'agent est joint AVANT le serveur : un agent absent échoue sans trafic réseau.
    let (mut handle, slots) = open_transport(target, options, route).await?;
    for identity in identities {
        let key = identity.public_key().into_owned();
        let hash_alg = if key.algorithm().is_rsa() {
            handle
                .best_supported_rsa_hash()
                .await
                .ok()
                .flatten()
                .flatten()
        } else {
            None
        };
        let result = handle
            .authenticate_publickey_with(target.user.as_str(), key, hash_alg, &mut agent)
            .await
            .map_err(|e| Error::Agent(AgentProblem::Other(e.to_string())))?;
        if result.success() {
            return Ok(Session::new(handle, slots, target));
        }
    }
    Err(Error::AuthRejected {
        user: target.user.clone(),
        method: AuthMethod::Agent,
    })
}

/// Échanges de clés proposés, du préféré au moins préféré : d'abord les hybrides
/// post-quantiques (contre « enregistrer maintenant, déchiffrer plus tard » : une session
/// enregistrée aujourd'hui ne pourra pas être déchiffrée par un futur ordinateur quantique),
/// puis les classiques. Le client choisit : le premier de cette liste que le serveur connaît
/// l'emporte. Écrit ici plutôt que repris de russh pour qu'un changement de version ne
/// modifie pas l'ordre sans qu'on le voie (test `post_quantum_kex_comes_first`).
pub const KEX_ORDER: &[kex::Name] = &[
    kex::MLKEM768X25519_SHA256,
    kex::SNTRUP761X25519_SHA512,
    kex::SNTRUP761X25519_SHA512_OPENSSH,
    kex::MLKEM768NISTP256_SHA256,
    kex::MLKEM1024NISTP384_SHA384,
    kex::CURVE25519,
    kex::CURVE25519_PRE_RFC_8731,
    kex::DH_GEX_SHA256,
    kex::DH_G18_SHA512,
    kex::DH_G17_SHA512,
    kex::DH_G16_SHA512,
    kex::DH_G15_SHA512,
    kex::DH_G14_SHA256,
    // Extensions (pas des échanges) : ext-info et « strict kex » (parade à Terrapin).
    kex::EXTENSION_SUPPORT_AS_CLIENT,
    kex::EXTENSION_SUPPORT_AS_SERVER,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT,
    kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER,
];

/// Échanges de clés hybrides post-quantiques (ML-KEM ou sntrup761 combiné à une courbe).
const POST_QUANTUM_KEX: [&str; 5] = [
    "mlkem768x25519-sha256",
    "sntrup761x25519-sha512",
    "sntrup761x25519-sha512@openssh.com",
    "mlkem768nistp256-sha256",
    "mlkem1024nistp384-sha384",
];

/// L'échange de clés `name` protège-t-il contre un futur ordinateur quantique ?
pub fn is_post_quantum_kex(name: &str) -> bool {
    POST_QUANTUM_KEX.contains(&name)
}

impl Algorithms {
    /// Échange de clés post-quantique (hybride) négocié.
    pub fn post_quantum(&self) -> bool {
        is_post_quantum_kex(&self.kex)
    }
}

fn config(options: ConnectOptions) -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(options.keepalive_interval),
        keepalive_max: options.keepalive_max,
        preferred: russh::Preferred {
            kex: std::borrow::Cow::Borrowed(KEX_ORDER),
            ..russh::Preferred::DEFAULT
        },
        ..Default::default()
    })
}

/// Attend la réponse à une requête de canal envoyée avec `want_reply`.
async fn expect_success(
    channel: &mut russh::Channel<client::Msg>,
    what: ChannelRequest,
) -> Result<()> {
    loop {
        match channel.wait().await {
            Some(russh::ChannelMsg::Success) => return Ok(()),
            Some(russh::ChannelMsg::Failure) => return Err(Error::ChannelRefused(what)),
            Some(russh::ChannelMsg::Close) | None => return Err(Error::ChannelRefused(what)),
            Some(_) => {}
        }
    }
}

/// Transport + échange de clés + vérification de la clé d'hôte, commun à toutes les méthodes.
async fn open_transport(
    target: &Target,
    options: ConnectOptions,
    route: Route<'_>,
) -> Result<(client::Handle<Client>, Slots)> {
    let check = Check::Policy(target.host_key.clone());
    match route {
        Route::Direct => transport(&target.host, target.port, check, options).await,
        Route::Via(jump) => transport_via(jump, &target.host, target.port, check, options).await,
    }
}

/// Comme [`transport`], mais le flux est un canal `direct-tcpip` ouvert par le rebond : le
/// rebond ne voit que du trafic chiffré de bout en bout avec le serveur suivant.
async fn transport_via(
    jump: &Session,
    host: &str,
    port: u16,
    check: Check,
    options: ConnectOptions,
) -> Result<(client::Handle<Client>, Slots)> {
    let addr = format!("{host}:{port}");
    let slots = Slots::default();
    let client = Client {
        host: host.to_owned(),
        port,
        check,
        slots: slots.clone(),
    };
    let connect = async {
        let channel = jump
            .handle
            .channel_open_direct_tcpip(host, u32::from(port), "127.0.0.1", 0)
            .await
            .map_err(|e| Error::JumpRefused {
                jump: jump.address.clone(),
                target: addr.clone(),
                reason: Refusal::from_russh(&e),
            })?;
        client::connect_stream(config(options), channel.into_stream(), client).await
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => Err(Error::Timeout { addr }),
        Ok(result) => result.map(|handle| (handle, slots)),
    }
}

async fn transport(
    host: &str,
    port: u16,
    check: Check,
    options: ConnectOptions,
) -> Result<(client::Handle<Client>, Slots)> {
    let addr = format!("{host}:{port}");
    let slots = Slots::default();
    let client = Client {
        host: host.to_owned(),
        port,
        check,
        slots: slots.clone(),
    };
    let connect = client::connect(config(options), (host, port), client);
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => Err(Error::Timeout { addr }),
        Ok(Err(Error::Ssh(russh::Error::IO(source)))) => Err(Error::Connect { addr, source }),
        Ok(result) => result.map(|handle| (handle, slots)),
    }
}

/// Lit la clé d'hôte SANS l'accepter ni s'authentifier : le gestionnaire mémorise la clé puis
/// la REFUSE, ce qui interrompt l'échange de clés.
pub async fn probe_host_key(host: &str, port: u16) -> Result<PublicKey> {
    let seen = Arc::new(Mutex::new(None));
    let check = Check::Probe(seen.clone());
    let result = transport(host, port, check, ConnectOptions::default()).await;
    let key = seen.lock().ok().and_then(|mut k| k.take());
    match (result, key) {
        (_, Some(key)) => Ok(key),
        (Err(error), None) => Err(error),
        (Ok(_), None) => unreachable!("une sonde refuse toujours la clé"),
    }
}

/// Empreinte SHA256 de la clé d'hôte (voir [`probe_host_key`]).
pub async fn probe_fingerprint(host: &str, port: u16) -> Result<String> {
    Ok(known_hosts::fingerprint(&probe_host_key(host, port).await?))
}

/// Indique si la clé privée est protégée par une passphrase (sans rien demander).
pub fn key_needs_passphrase(path: &Path) -> Result<bool> {
    match load_key(path, None) {
        Ok(_) => Ok(false),
        Err(Error::KeyNeedsPassphrase { .. }) => Ok(true),
        Err(other) => Err(other),
    }
}

fn load_key(path: &Path, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey> {
    // Limite connue : russh lit le fichier de clé dans un `String` interne non effacé.
    use russh::keys::{Error as KeyError, ssh_key};
    russh::keys::load_secret_key(path, passphrase).map_err(|source| match source {
        KeyError::KeyIsEncrypted => Error::KeyNeedsPassphrase {
            path: path.to_owned(),
        },
        // Le déchiffrement OpenSSH échoue sur son contrôle interne (`checkint`) : mauvaise passphrase.
        KeyError::SshKey(ssh_key::Error::Crypto) if passphrase.is_some() => {
            Error::WrongPassphrase {
                path: path.to_owned(),
            }
        }
        source => Error::KeyLoad {
            path: path.to_owned(),
            source,
        },
    })
}

fn ensure_success(success: bool, target: &Target, method: AuthMethod) -> Result<()> {
    if success {
        Ok(())
    } else {
        Err(Error::AuthRejected {
            user: target.user.clone(),
            method,
        })
    }
}

/// Compare l'empreinte reçue à l'empreinte attendue. Jamais d'acceptation silencieuse.
pub(crate) fn verify_fingerprint(expected: &str, actual: &str) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::HostKeyMismatch {
            expected: expected.to_owned(),
            actual: actual.to_owned(),
        })
    }
}

/// Ce que le gestionnaire fait de la clé présentée.
enum Check {
    Policy(HostKeyPolicy),
    /// Mémorise la clé et la refuse (lecture sans connexion).
    Probe(Arc<Mutex<Option<PublicKey>>>),
}

/// Gestionnaire russh : vérifie la clé d'hôte, note la fin de connexion et trie les canaux
/// de tunnels distants.
pub(crate) struct Client {
    host: String,
    port: u16,
    check: Check,
    slots: Slots,
}

/// Raison d'une connexion qui s'arrête sur erreur.
fn lost_reason(error: &Error) -> LostReason {
    match error {
        Error::Ssh(russh::Error::KeepaliveTimeout) => LostReason::Keepalive,
        Error::Ssh(russh::Error::InactivityTimeout) => LostReason::Inactivity,
        Error::Ssh(russh::Error::IO(e)) => LostReason::Network(e.to_string()),
        Error::Ssh(russh::Error::HUP | russh::Error::Disconnect) => LostReason::Cut,
        other => LostReason::Other(other.to_string()),
    }
}

impl client::Handler for Client {
    type Error = Error;

    /// Appelé par russh à la fin de la connexion, AVANT la libération des canaux.
    async fn disconnected(&mut self, reason: client::DisconnectReason<Error>) -> Result<()> {
        let end = match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                CloseReason::ServerDisconnected(info.message)
            }
            client::DisconnectReason::Error(error) => {
                CloseReason::ConnectionLost(lost_reason(&error))
            }
        };
        if let Ok(mut slot) = self.slots.end.lock() {
            slot.get_or_insert(end);
        }
        Ok(())
    }

    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<()> {
        if let Ok(mut slot) = self.slots.algorithms.lock() {
            *slot = Some(Algorithms {
                kex: names.kex.as_ref().to_owned(),
                host_key: names.key.as_str().to_owned(),
                cipher: names.client_cipher.as_ref().to_owned(),
            });
        }
        Ok(())
    }

    /// Canal d'un tunnel distant : accepté seulement s'il correspond à un tunnel demandé.
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<()> {
        crate::tunnel::on_forwarded_channel(
            &self.slots.forwards,
            channel,
            connected_address,
            connected_port,
            reply,
        )
        .await;
        Ok(())
    }

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        // Certificat d'hôte : pas d'autorité de certification gérée, on vérifie la clé
        // publique certifiée comme une clé ordinaire.
        let key = key.public_key();
        let fingerprint = known_hosts::fingerprint(&key);
        // Une erreur (plutôt que `Ok(false)`) remonte un diagnostic précis à l'appelant.
        match &self.check {
            Check::Probe(seen) => {
                if let Ok(mut seen) = seen.lock() {
                    *seen = Some(key);
                }
                Ok(false)
            }
            Check::Policy(HostKeyPolicy::Fingerprint(expected)) => {
                verify_fingerprint(expected, &fingerprint)?;
                Ok(true)
            }
            Check::Policy(HostKeyPolicy::KnownHosts(known)) => {
                match known.check(&self.host, self.port, &key)? {
                    HostKeyStatus::Known => Ok(true),
                    HostKeyStatus::Unknown { other_types } => Err(Error::UnknownHostKey {
                        host: self.host.clone(),
                        port: self.port,
                        fingerprint,
                        key_type: known_hosts::key_type(&key),
                        other_types,
                    }),
                    HostKeyStatus::Changed { file, .. } => Err(Error::HostKeyChanged {
                        host: self.host.clone(),
                        port: self.port,
                        fingerprint,
                        file,
                    }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_quantum_kex_comes_first() {
        let names: Vec<&str> = KEX_ORDER.iter().map(|n| n.as_ref()).collect();
        assert_eq!(names[0], "mlkem768x25519-sha256");
        assert_eq!(names[1], "sntrup761x25519-sha512");
        // Tous les hybrides avant le premier échange classique.
        let classical = names
            .iter()
            .position(|n| *n == "curve25519-sha256")
            .unwrap();
        assert!(names[..classical].iter().all(|n| is_post_quantum_kex(n)));
        assert!(names[classical..].iter().all(|n| !is_post_quantum_kex(n)));
        // La parade à Terrapin reste proposée ; jamais de SHA-1 ni de groupe 1.
        assert!(names.contains(&"kex-strict-c-v00@openssh.com"));
        assert!(names.iter().all(|n| !n.ends_with("sha1")));
        // Chaque nom est connu de russh (sinon la feature manque, ex. `kex-sntrup`).
        for name in POST_QUANTUM_KEX {
            assert!(kex::Name::try_from(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn matching_fingerprint_is_accepted() {
        assert!(verify_fingerprint("SHA256:abc", "SHA256:abc").is_ok());
    }

    #[test]
    fn mismatch_reports_both_fingerprints() {
        let err = verify_fingerprint("SHA256:abc", "SHA256:xyz").unwrap_err();
        assert!(matches!(
            &err,
            Error::HostKeyMismatch { expected, actual }
                if expected == "SHA256:abc" && actual == "SHA256:xyz"
        ));
        let message = err.to_string();
        assert!(message.contains("SHA256:abc") && message.contains("SHA256:xyz"));
    }

    #[test]
    fn empty_expected_fingerprint_is_rejected() {
        assert!(verify_fingerprint("", "SHA256:xyz").is_err());
    }

    #[test]
    fn connection_loss_reasons_are_classified() {
        assert_eq!(
            lost_reason(&Error::Ssh(russh::Error::KeepaliveTimeout)),
            LostReason::Keepalive
        );
        assert_eq!(
            lost_reason(&Error::Ssh(russh::Error::IO(std::io::Error::other("x")))),
            LostReason::Network("x".into())
        );
        assert_eq!(lost_reason(&Error::Ssh(russh::Error::HUP)), LostReason::Cut);
    }

    #[test]
    fn close_reason_descriptions() {
        assert!(!CloseReason::Exited.is_unexpected());
        let lost = CloseReason::ConnectionLost(LostReason::Keepalive);
        assert!(lost.is_unexpected());
        assert_eq!(
            lost.to_string(),
            "connection lost: the server stopped responding (keepalive)"
        );
        assert_eq!(
            CloseReason::ServerDisconnected(String::new()).to_string(),
            "connection closed by the server"
        );
        assert_eq!(
            Error::ChannelRefused(ChannelRequest::Pty).to_string(),
            "the server refused the terminal (PTY)"
        );
    }

    #[test]
    fn default_keepalive_detects_loss_in_about_45_seconds() {
        let options = ConnectOptions::default();
        let detection = options.keepalive_interval * options.keepalive_max as u32;
        assert_eq!(detection, Duration::from_secs(45));
    }

    #[test]
    fn debug_never_prints_secrets() {
        let password = Auth::Password(Zeroizing::new("hunter2".into()));
        let key = Auth::Key {
            path: "/tmp/k".into(),
            passphrase: Some(Zeroizing::new("hunter2".into())),
        };
        let agent = Auth::Agent { socket: None };
        assert_eq!(format!("{agent:?}"), "Agent { socket: None }");
        for auth in [password, key, agent] {
            assert!(!format!("{auth:?}").contains("hunter2"));
        }
    }
}
