//! Connexion SSH : transport, vérification de l'empreinte d'hôte, authentification.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client;
use russh::keys::{PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use zeroize::Zeroizing;

use crate::known_hosts::{self, HostKeyStatus, KnownHosts};
use crate::shell::Shell;
use crate::{Error, Result};

/// Intervalle entre deux keepalives SSH.
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
/// Nombre de keepalives sans réponse avant de considérer la connexion perdue.
pub const KEEPALIVE_MAX: usize = 3;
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
            Auth::Agent { socket } => authenticate_with_agent(target, socket.as_deref()).await,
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

/// Authentification par agent : chaque clé de l'agent est proposée jusqu'à acceptation.
#[cfg(unix)]
async fn authenticate_with_agent(target: &Target, socket: Option<&Path>) -> Result<Session> {
    use russh::keys::agent::client::AgentClient;

    let agent_error = |e: russh::keys::Error| Error::Agent(e.to_string());
    let mut agent = match socket {
        Some(path) => AgentClient::connect_uds(path).await,
        None => AgentClient::connect_env().await,
    }
    .map_err(|e| match e {
        russh::keys::Error::EnvVar(_) => {
            Error::Agent("aucun agent SSH (variable SSH_AUTH_SOCK absente)".into())
        }
        russh::keys::Error::BadAuthSock => Error::Agent("socket de l'agent SSH introuvable".into()),
        other => agent_error(other),
    })?;
    let identities = agent.request_identities().await.map_err(agent_error)?;
    if identities.is_empty() {
        return Err(Error::Agent("l'agent SSH ne contient aucune clé".into()));
    }

    // L'agent est joint AVANT le serveur : un agent absent échoue sans trafic réseau.
    let mut handle = open_transport(target).await?;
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
            .map_err(|e| Error::Agent(e.to_string()))?;
        if result.success() {
            return Ok(Session { handle });
        }
    }
    Err(Error::AuthRejected {
        user: target.user.clone(),
        method: "agent SSH",
    })
}

#[cfg(not(unix))]
async fn authenticate_with_agent(_target: &Target, _socket: Option<&Path>) -> Result<Session> {
    Err(Error::Agent(
        "l'agent SSH n'est pas encore pris en charge sur ce système".into(),
    ))
}

fn config() -> Arc<client::Config> {
    Arc::new(client::Config {
        keepalive_interval: Some(KEEPALIVE_INTERVAL),
        keepalive_max: KEEPALIVE_MAX,
        ..Default::default()
    })
}

/// Transport + échange de clés + vérification de la clé d'hôte, commun à toutes les méthodes.
async fn open_transport(target: &Target) -> Result<client::Handle<Client>> {
    let check = Check::Policy(target.host_key.clone());
    connect_with(&target.host, target.port, check).await
}

async fn connect_with(host: &str, port: u16, check: Check) -> Result<client::Handle<Client>> {
    let addr = format!("{host}:{port}");
    let client = Client {
        host: host.to_owned(),
        port,
        check,
    };
    let connect = client::connect(config(), (host, port), client);
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Err(_) => Err(Error::Timeout { addr }),
        Ok(Err(Error::Ssh(russh::Error::IO(source)))) => Err(Error::Connect { addr, source }),
        Ok(result) => result,
    }
}

/// Lit la clé d'hôte SANS l'accepter ni s'authentifier : le gestionnaire mémorise la clé puis
/// la REFUSE, ce qui interrompt l'échange de clés.
pub async fn probe_host_key(host: &str, port: u16) -> Result<PublicKey> {
    let seen = Arc::new(Mutex::new(None));
    let result = connect_with(host, port, Check::Probe(seen.clone())).await;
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

/// Ce que le gestionnaire fait de la clé présentée.
enum Check {
    Policy(HostKeyPolicy),
    /// Mémorise la clé et la refuse (lecture sans connexion).
    Probe(Arc<Mutex<Option<PublicKey>>>),
}

/// Gestionnaire russh : ne sert qu'à vérifier la clé d'hôte.
struct Client {
    host: String,
    port: u16,
    check: Check,
}

impl client::Handler for Client {
    type Error = Error;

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
                    HostKeyStatus::Changed { file } => Err(Error::HostKeyChanged {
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
        let agent = Auth::Agent { socket: None };
        assert_eq!(format!("{agent:?}"), "Agent { socket: None }");
        for auth in [password, key, agent] {
            assert!(!format!("{auth:?}").contains("hunter2"));
        }
    }
}
