//! Erreurs du cœur SSH.
//!
//! Le cœur ne fabrique pas de phrases pour l'interface : chaque cas est une variante (ou une
//! petite énumération) que l'application traduit. `Display` donne un texte anglais, pour les
//! traces et le petit CLI de test.

use std::path::PathBuf;

/// Résultat du cœur SSH.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Erreurs possibles d'une session SSH.
///
/// Aucune variante ne contient de secret (mot de passe, passphrase, clé privée).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Le serveur est injoignable (refus, DNS, réseau).
    #[error("cannot connect to {addr}: {source}")]
    Connect {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    /// L'empreinte de la clé d'hôte ne correspond pas : connexion bloquée.
    #[error("unexpected host fingerprint: expected {expected}, received {actual}")]
    HostKeyMismatch { expected: String, actual: String },

    /// Clé d'hôte jamais approuvée : confirmation requise avant toute connexion.
    #[error(
        "unknown host key for {host}:{port} ({key_type}, {fingerprint}){}",
        if *other_types { "; the host is known with another key type" } else { "" }
    )]
    UnknownHostKey {
        host: String,
        port: u16,
        fingerprint: String,
        key_type: String,
        other_types: bool,
    },

    /// Une autre clé est enregistrée pour cet hôte : connexion BLOQUÉE.
    #[error(
        "the host key of {host}:{port} has CHANGED (received {fingerprint}, another key is \
         recorded in {}): connection blocked",
        file.display()
    )]
    HostKeyChanged {
        host: String,
        port: u16,
        fingerprint: String,
        file: PathBuf,
    },

    /// Fichier `known_hosts` illisible.
    #[error("unreadable host key file {}: {source}", path.display())]
    KnownHosts {
        path: PathBuf,
        #[source]
        source: russh::keys::Error,
    },

    /// Le serveur a refusé l'authentification.
    #[error("authentication rejected for \"{user}\" ({method})")]
    AuthRejected { user: String, method: AuthMethod },

    /// La clé privée est chiffrée et aucune passphrase n'a été fournie.
    #[error("the key {} is protected by a passphrase", path.display())]
    KeyNeedsPassphrase { path: PathBuf },

    /// La passphrase fournie ne déchiffre pas la clé privée.
    #[error("wrong passphrase for the key {}", path.display())]
    WrongPassphrase { path: PathBuf },

    /// La clé privée n'a pas pu être chargée (fichier absent, format non pris en charge…).
    #[error("cannot load the key {}: {source}", path.display())]
    KeyLoad {
        path: PathBuf,
        #[source]
        source: russh::keys::Error,
    },

    /// Le port local d'un tunnel n'a pas pu être ouvert (déjà pris, adresse absente…).
    #[error("cannot listen on {addr}: {source}")]
    TunnelBind {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    /// Le serveur refuse d'écouter pour un tunnel distant (souvent `AllowTcpForwarding no`
    /// ou port déjà pris sur le serveur).
    #[error(
        "the server refuses to listen on {address}:{port} (forwarding prohibited or port \
         already in use)"
    )]
    TunnelRefused { address: String, port: u16 },

    /// Réglage de tunnel invalide.
    #[error("invalid tunnel: {0}")]
    InvalidTunnel(TunnelProblem),

    /// Erreur SFTP, avec le fichier concerné quand il est connu.
    #[error(
        "SFTP: {}{problem}",
        file.as_ref().map(|f| format!("\"{f}\": ")).unwrap_or_default()
    )]
    Sftp {
        file: Option<String>,
        problem: SftpProblem,
    },

    /// Erreur sur un fichier local pendant un transfert.
    #[error("local file {}: {source}", path.display())]
    LocalIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Transfert annulé par l'utilisateur.
    #[error("transfer cancelled")]
    Cancelled,

    /// Le serveur a refusé le PTY, le shell ou le service SFTP.
    #[error("the server refused {0}")]
    ChannelRefused(ChannelRequest),

    /// Agent SSH absent, vide ou en erreur.
    #[error("SSH agent: {0}")]
    Agent(AgentProblem),

    /// Le serveur n'a pas répondu à temps.
    #[error("timed out connecting to {addr}")]
    Timeout { addr: String },

    /// Port série impossible à ouvrir (absent, occupé, droits, réglages refusés).
    #[error("serial port {port}: {source}")]
    Serial {
        port: String,
        #[source]
        source: serialport::Error,
    },

    /// Terminal local (étape 30) : shell impossible à lancer (introuvable, droits…).
    #[error("local shell {program}: {source}")]
    Local {
        program: String,
        #[source]
        source: std::io::Error,
    },

    /// Échec sur un rebond nommé (clé, authentification, réseau) : le message dit lequel.
    #[error("jump host \"{jump}\": {source}")]
    Jump {
        jump: String,
        #[source]
        source: Box<Error>,
    },

    /// Un rebond (`ProxyJump`) n'a pas ouvert la route vers le serveur suivant.
    #[error("the jump host {jump} could not reach {target}: {reason}")]
    JumpRefused {
        jump: String,
        target: String,
        reason: Refusal,
    },

    /// Autre erreur du protocole SSH.
    #[error("SSH error: {0}")]
    Ssh(#[from] russh::Error),
}

impl Error {
    /// Erreur SFTP sans fichier précis.
    pub fn sftp(problem: SftpProblem) -> Self {
        Self::Sftp {
            file: None,
            problem,
        }
    }
}

/// Méthode d'authentification refusée par le serveur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AuthMethod {
    #[error("password")]
    Password,
    #[error("public key")]
    PublicKey,
    #[error("SSH agent")]
    Agent,
}

/// Requête de canal que le serveur peut refuser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChannelRequest {
    #[error("the terminal (PTY)")]
    Pty,
    #[error("the shell")]
    Shell,
    #[error("the SFTP service")]
    Sftp,
}

/// Problème d'agent SSH.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentProblem {
    /// Unix : variable `SSH_AUTH_SOCK` absente.
    #[error("no SSH agent (SSH_AUTH_SOCK is not set)")]
    NoEnvVar,
    /// Unix : la socket indiquée n'existe pas.
    #[error("SSH agent socket not found")]
    SocketNotFound,
    /// Windows : tube nommé explicite injoignable.
    #[error("SSH agent unreachable ({pipe}): {detail}")]
    Unreachable { pipe: String, detail: String },
    /// Windows : ni le service OpenSSH ni Pageant ne répondent.
    #[error("no SSH agent: start the \"OpenSSH Authentication Agent\" service or Pageant")]
    NotRunning,
    #[error("the SSH agent is not supported on this system")]
    Unsupported,
    #[error("the SSH agent holds no keys")]
    Empty,
    /// Autre erreur rapportée par l'agent (texte technique de russh).
    #[error("{0}")]
    Other(String),
}

/// Pourquoi un serveur refuse d'ouvrir une redirection (canal `direct-tcpip`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// `AllowTcpForwarding no` ou équivalent.
    #[error("forwarding is prohibited (AllowTcpForwarding)")]
    Prohibited,
    /// Le serveur n'a pas pu joindre la destination.
    #[error("destination unreachable")]
    Unreachable,
    /// Tunnel distant : ce poste n'a pas pu joindre la destination (texte du système).
    #[error("destination unreachable from this computer ({0})")]
    LocalUnreachable(String),
    /// Autre erreur (texte technique de russh).
    #[error("{0}")]
    Other(String),
}

impl Refusal {
    pub(crate) fn from_russh(error: &russh::Error) -> Self {
        use russh::ChannelOpenFailure as Failure;
        match error {
            russh::Error::ChannelOpenFailure(Failure::AdministrativelyProhibited) => {
                Self::Prohibited
            }
            russh::Error::ChannelOpenFailure(Failure::ConnectFailed) => Self::Unreachable,
            other => Self::Other(other.to_string()),
        }
    }
}

/// Réglage de tunnel refusé par [`crate::TunnelSpec::validate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TunnelProblem {
    #[error("the listening address must be an IP address (e.g. 127.0.0.1)")]
    BindAddress,
    #[error("the name is too long or contains control characters")]
    Name,
    #[error("the destination port must be between 1 and 65535")]
    DestPort,
    #[error("the destination host is empty or contains spaces")]
    DestHost,
}

/// Erreur SFTP.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SftpProblem {
    #[error("no such file or folder")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("no disk space left on the server")]
    NoSpace,
    #[error("the SFTP server is not responding")]
    Timeout,
    /// Échec avec le message du serveur.
    #[error("failed: {0}")]
    Failed(String),
    /// Autre erreur (texte du serveur ou de la bibliothèque).
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// Vrai pour un problème passager (réseau, délai) qui justifie une reconnexion
    /// automatique. Jamais pour une clé d'hôte inconnue ou modifiée, une authentification
    /// refusée ou un problème de clé : ceux-là demandent l'utilisateur.
    pub fn is_retryable(&self) -> bool {
        if let Self::Jump { source, .. } = self {
            return source.is_retryable();
        }
        matches!(
            self,
            Self::Connect { .. }
                | Self::Timeout { .. }
                | Self::Ssh(
                    russh::Error::IO(_)
                        | russh::Error::Disconnect
                        | russh::Error::HUP
                        | russh::Error::KeepaliveTimeout
                        | russh::Error::ConnectionTimeout
                )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_transient_errors_are_retryable() {
        let io = || std::io::Error::other("réseau");
        assert!(
            Error::Connect {
                addr: "h:22".into(),
                source: io()
            }
            .is_retryable()
        );
        assert!(
            Error::Timeout {
                addr: "h:22".into()
            }
            .is_retryable()
        );
        assert!(Error::Ssh(russh::Error::IO(io())).is_retryable());
        assert!(
            !Error::HostKeyChanged {
                host: "h".into(),
                port: 22,
                fingerprint: "SHA256:x".into(),
                file: "/k".into()
            }
            .is_retryable()
        );
        assert!(
            !Error::UnknownHostKey {
                host: "h".into(),
                port: 22,
                fingerprint: "SHA256:x".into(),
                key_type: "ssh-ed25519".into(),
                other_types: false
            }
            .is_retryable()
        );
        assert!(
            !Error::AuthRejected {
                user: "u".into(),
                method: AuthMethod::Password
            }
            .is_retryable()
        );
        assert!(!Error::ChannelRefused(ChannelRequest::Shell).is_retryable());
        // Une erreur de rebond garde la nature de sa cause.
        let on_jump = |source| Error::Jump {
            jump: "bastion".into(),
            source: Box::new(source),
        };
        assert!(
            on_jump(Error::Timeout {
                addr: "b:22".into()
            })
            .is_retryable()
        );
        assert!(!on_jump(Error::ChannelRefused(ChannelRequest::Shell)).is_retryable());
    }
}
