//! Connexion SSH : transport, vérification de l'empreinte d'hôte, authentification.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey};
use zeroize::Zeroizing;

use crate::shell::Shell;
use crate::{Error, Result};

/// Intervalle entre deux keepalives SSH.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// Nombre de keepalives sans réponse avant de considérer la connexion perdue.
pub const KEEPALIVE_MAX: usize = 3;

/// Serveur à joindre.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Empreinte attendue de la clé d'hôte, format `SHA256:…` (celui de `ssh-keygen -lf`).
    pub host_fingerprint: String,
}

impl Target {
    fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// Méthode d'authentification. Les secrets s'effacent de la mémoire à la destruction.
pub enum Auth {
    Password(Zeroizing<String>),
    Key {
        path: PathBuf,
        passphrase: Option<Zeroizing<String>>,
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
        }
    }
}

/// Session SSH authentifiée.
pub struct Session {
    handle: client::Handle<Client>,
}

impl Session {
    /// Se connecte, vérifie l'empreinte d'hôte puis s'authentifie.
    ///
    /// La clé privée éventuelle est chargée AVANT toute connexion : une mauvaise passphrase
    /// échoue immédiatement, sans trafic réseau.
    pub async fn connect(target: &Target, auth: &Auth) -> Result<Self> {
        match auth {
            Auth::Password(password) => {
                let mut handle = open_transport(target).await?;
                // Limite connue : russh recopie le mot de passe dans un `String` interne
                // qui n'est pas effacé. `Zeroizing` ne protège que notre propre copie.
                let result = handle
                    .authenticate_password(target.user.as_str(), password.as_str())
                    .await?;
                ensure_success(result.success(), target, "mot de passe")?;
                Ok(Self { handle })
            }
            Auth::Key { path, passphrase } => {
                let key = load_key(path, passphrase.as_ref().map(|p| p.as_str()))?;
                let mut handle = open_transport(target).await?;
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), None);
                let result = handle
                    .authenticate_publickey(target.user.as_str(), key)
                    .await?;
                ensure_success(result.success(), target, "clé publique")?;
                Ok(Self { handle })
            }
        }
    }

    /// Ouvre un shell interactif avec un PTY `xterm-256color` de `cols` × `rows`.
    pub async fn open_shell(&self, cols: u32, rows: u32) -> Result<Shell> {
        let channel = self.handle.channel_open_session().await?;
        channel
            .request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
            .await?;
        channel.request_shell(false).await?;
        Ok(Shell::new(channel))
    }

    /// Ferme proprement la connexion.
    pub async fn disconnect(&self) -> Result<()> {
        self.handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await?;
        Ok(())
    }
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        keepalive_max: KEEPALIVE_MAX,
        ..Default::default()
    })
}

/// Transport + échange de clés + vérification d'empreinte, commun à toutes les méthodes.
async fn open_transport(target: &Target) -> Result<client::Handle<Client>> {
    let client = Client {
        expected_fingerprint: target.host_fingerprint.clone(),
    };
    client::connect(config(), (target.host.as_str(), target.port), client)
        .await
        .map_err(|err| match err {
            Error::Ssh(russh::Error::IO(source)) => Error::Connect {
                addr: target.addr(),
                source,
            },
            other => other,
        })
}

fn load_key(path: &PathBuf, passphrase: Option<&str>) -> Result<russh::keys::PrivateKey> {
    // Limite connue : russh lit le fichier de clé dans un `String` interne non effacé.
    use russh::keys::{Error as KeyError, ssh_key};
    russh::keys::load_secret_key(path, passphrase).map_err(|source| match source {
        KeyError::KeyIsEncrypted => Error::KeyNeedsPassphrase { path: path.clone() },
        // Le déchiffrement OpenSSH échoue sur son contrôle interne (`checkint`) : mauvaise passphrase.
        KeyError::SshKey(ssh_key::Error::Crypto) if passphrase.is_some() => {
            Error::WrongPassphrase { path: path.clone() }
        }
        source => Error::KeyLoad {
            path: path.clone(),
            source,
        },
    })
}

fn ensure_success(success: bool, target: &Target, method: &'static str) -> Result<()> {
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

/// Gestionnaire russh : ne sert qu'à vérifier la clé d'hôte.
struct Client {
    expected_fingerprint: String,
}

impl client::Handler for Client {
    type Error = Error;

    async fn check_server_key(&mut self, key: &PublicKey) -> Result<bool> {
        let actual = key.fingerprint(HashAlg::Sha256).to_string();
        // Renvoyer une erreur (et non `Ok(false)`) permet de remonter l'empreinte reçue.
        verify_fingerprint(&self.expected_fingerprint, &actual)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn debug_never_prints_secrets() {
        let password = Auth::Password(Zeroizing::new("hunter2".into()));
        let key = Auth::Key {
            path: "/tmp/k".into(),
            passphrase: Some(Zeroizing::new("hunter2".into())),
        };
        for auth in [password, key] {
            assert!(!format!("{auth:?}").contains("hunter2"));
        }
    }
}
