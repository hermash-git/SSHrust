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

    /// Le serveur n'a pas répondu à temps.
    #[error("délai dépassé en se connectant à {addr}")]
    Timeout { addr: String },

    /// Autre erreur du protocole SSH.
    #[error("erreur SSH : {0}")]
    Ssh(#[from] russh::Error),
}
