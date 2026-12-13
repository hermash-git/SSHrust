//! Erreurs du cœur SSH, avec des messages lisibles par l'utilisateur.

use std::path::PathBuf;

/// Résultat du cœur SSH.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Erreurs possibles d'une session SSH.
///
/// Aucune variante ne contient de secret (mot de passe, passphrase, clé privée).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Le serveur est injoignable (refus, DNS, réseau).
    #[error("connexion à {addr} impossible : {source}")]
    Connect {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    /// L'empreinte de la clé d'hôte ne correspond pas : connexion bloquée.
    #[error("empreinte de l'hôte inattendue : attendue {expected}, reçue {actual}")]
    HostKeyMismatch { expected: String, actual: String },

    /// Clé d'hôte jamais approuvée : confirmation requise avant toute connexion.
    #[error(
        "clé d'hôte inconnue pour {host}:{port} ({key_type}, {fingerprint}){}",
        if *other_types { " ; l'hôte est connu avec un autre type de clé" } else { "" }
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
        "la clé d'hôte de {host}:{port} a CHANGÉ (reçue {fingerprint}, autre clé enregistrée \
         dans {}) : connexion bloquée",
        file.display()
    )]
    HostKeyChanged {
        host: String,
        port: u16,
        fingerprint: String,
        file: PathBuf,
    },

    /// Fichier `known_hosts` illisible.
    #[error("fichier de clés d'hôtes {} illisible : {source}", path.display())]
    KnownHosts {
        path: PathBuf,
        #[source]
        source: russh::keys::Error,
    },

    /// Le serveur a refusé l'authentification.
    #[error("authentification refusée pour « {user} » ({method})")]
    AuthRejected { user: String, method: &'static str },

    /// La clé privée est chiffrée et aucune passphrase n'a été fournie.
    #[error("la clé {} est protégée par une passphrase", path.display())]
    KeyNeedsPassphrase { path: PathBuf },

    /// La passphrase fournie ne déchiffre pas la clé privée.
    #[error("passphrase incorrecte pour la clé {}", path.display())]
    WrongPassphrase { path: PathBuf },

    /// La clé privée n'a pas pu être chargée (fichier absent, format non pris en charge…).
    #[error("impossible de charger la clé {} : {source}", path.display())]
    KeyLoad {
        path: PathBuf,
        #[source]
        source: russh::keys::Error,
    },

    /// Le port local d'un tunnel n'a pas pu être ouvert (déjà pris, adresse absente…).
    #[error("écoute sur {addr} impossible : {source}")]
    TunnelBind {
        addr: String,
        #[source]
        source: std::io::Error,
    },

    /// Le serveur refuse la redirection (souvent `AllowTcpForwarding no`).
    #[error("le serveur refuse {what}")]
    TunnelRefused { what: String },

    /// Réglage de tunnel invalide (message déjà lisible).
    #[error("tunnel invalide : {0}")]
    InvalidTunnel(String),

    /// Erreur SFTP (message déjà traduit).
    #[error("SFTP : {0}")]
    Sftp(String),

    /// Erreur sur un fichier local pendant un transfert.
    #[error("fichier local {} : {source}", path.display())]
    LocalIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Transfert annulé par l'utilisateur.
    #[error("transfert annulé")]
    Cancelled,

    /// Le serveur a refusé le PTY ou le shell.
    #[error("le serveur a refusé {0}")]
    ChannelRefused(&'static str),

    /// Agent SSH absent, vide ou en erreur.
    #[error("agent SSH : {0}")]
    Agent(String),

    /// Le serveur n'a pas répondu à temps.
    #[error("délai dépassé en se connectant à {addr}")]
    Timeout { addr: String },

    /// Échec sur un rebond nommé (clé, authentification, réseau) : le message dit lequel.
    #[error("rebond « {jump} » : {source}")]
    Jump {
        jump: String,
        #[source]
        source: Box<Error>,
    },

    /// Un rebond (`ProxyJump`) n'a pas ouvert la route vers le serveur suivant.
    #[error("le rebond {jump} n'a pas pu joindre {target} : {reason}")]
    JumpRefused {
        jump: String,
        target: String,
        reason: String,
    },

    /// Autre erreur du protocole SSH.
    #[error("erreur SSH : {0}")]
    Ssh(#[from] russh::Error),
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
                method: "mot de passe"
            }
            .is_retryable()
        );
        assert!(!Error::ChannelRefused("le shell").is_retryable());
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
        assert!(!on_jump(Error::ChannelRefused("le shell")).is_retryable());
    }
}
