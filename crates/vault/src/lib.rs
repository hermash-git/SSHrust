//! Coffre chiffré de SSHRUST : mots de passe et passphrases, protégés par un mot de passe
//! maître.
//!
//! Chiffrement : format **age** (`scrypt` pour dériver la clé du mot de passe maître,
//! ChaCha20-Poly1305 en flux). Nous n'écrivons ni format, ni gestion de nonces, ni paramètres
//! cryptographiques : tout vient de la crate `age`. Le fichier est illisible dans un éditeur.
//!
//! Le coût de `scrypt` vise ~1 s par opération : [`Vault::create`], [`Vault::unlock`] et
//! [`SaveJob::write`] sont donc à exécuter hors du fil de l'interface.

use std::collections::HashMap;
use std::fmt;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use age::secrecy::SecretString;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub use age::secrecy;

/// Longueur minimale du mot de passe maître (en caractères).
pub const MIN_MASTER_LEN: usize = 10;

/// Version du contenu (déchiffré) du coffre.
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("a keychain already exists ({})", .0.display())]
    AlreadyExists(PathBuf),
    #[error("no keychain ({})", .0.display())]
    NotFound(PathBuf),
    #[error("wrong master password")]
    WrongPassword,
    /// Détail technique (texte de age ou de toml, en anglais).
    #[error("keychain damaged or modified: {0}")]
    Corrupted(String),
    #[error("unsupported keychain format (version {0})")]
    UnsupportedVersion(u32),
    #[error("cannot read or write the keychain {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("encryption failed: {0}")]
    Encrypt(String),
}

/// Nouveau mot de passe maître refusé par [`check_master`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MasterProblem {
    /// Moins de [`MIN_MASTER_LEN`] caractères.
    #[error("at least {MIN_MASTER_LEN} characters")]
    TooShort,
    #[error("the two entries do not match")]
    Mismatch,
}

pub type Result<T> = std::result::Result<T, VaultError>;

/// Contenu déchiffré, tel que sérialisé en TOML à l'intérieur du fichier age.
#[derive(Serialize, Deserialize)]
struct Contents {
    version: u32,
    #[serde(default)]
    secrets: Vec<Entry>,
    /// Secrets des actions à la connexion (étape 23) ; absent d'un ancien coffre.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    action_secrets: Vec<ActionEntry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    host_id: u64,
    secret: String,
}

#[derive(Serialize, Deserialize)]
struct ActionEntry {
    action_id: u64,
    secret: String,
}

/// Vérifie la robustesse minimale d'un nouveau mot de passe maître.
pub fn check_master(password: &str, confirmation: &str) -> std::result::Result<(), MasterProblem> {
    if password.chars().count() < MIN_MASTER_LEN {
        Err(MasterProblem::TooShort)
    } else if password != confirmation {
        Err(MasterProblem::Mismatch)
    } else {
        Ok(())
    }
}

/// Coffre déverrouillé : secrets en clair EN MÉMOIRE seulement, dans des types qui
/// s'effacent à la destruction. Verrouiller = détruire cette valeur.
pub struct Vault {
    path: PathBuf,
    master: SecretString,
    secrets: HashMap<u64, Zeroizing<String>>,
    /// Secrets des actions à la connexion, par identifiant d'action.
    action_secrets: HashMap<u64, Zeroizing<String>>,
    /// `None` : coût `scrypt` choisi par age (~1 s). `Some` : tests uniquement.
    work_factor: Option<u8>,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault")
            .field("path", &self.path)
            .field("secrets", &self.secrets.len())
            .field("action_secrets", &self.action_secrets.len())
            .finish_non_exhaustive()
    }
}

impl Vault {
    pub fn exists(path: &Path) -> bool {
        path.is_file()
    }

    /// Crée un coffre vide et l'écrit (opération lente).
    pub fn create(path: impl Into<PathBuf>, master: SecretString) -> Result<Self> {
        Self::create_with(path.into(), master, None)
    }

    fn create_with(path: PathBuf, master: SecretString, work_factor: Option<u8>) -> Result<Self> {
        if Self::exists(&path) {
            return Err(VaultError::AlreadyExists(path));
        }
        let vault = Self {
            path,
            master,
            secrets: HashMap::new(),
            action_secrets: HashMap::new(),
            work_factor,
        };
        vault.save_job()?.write()?;
        Ok(vault)
    }

    /// Déchiffre le coffre (opération lente).
    pub fn unlock(path: impl Into<PathBuf>, master: SecretString) -> Result<Self> {
        let path = path.into();
        let io = |source| VaultError::Io {
            path: path.clone(),
            source,
        };
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(VaultError::NotFound(path));
            }
            Err(e) => return Err(io(e)),
        };
        let decryptor = age::Decryptor::new_buffered(&bytes[..])
            .map_err(|e| VaultError::Corrupted(e.to_string()))?;
        let identity = age::scrypt::Identity::new(master.clone());
        let mut reader = decryptor
            .decrypt(std::iter::once(&identity as &dyn age::Identity))
            .map_err(|e| match e {
                age::DecryptError::DecryptionFailed
                | age::DecryptError::KeyDecryptionFailed
                | age::DecryptError::NoMatchingKeys => VaultError::WrongPassword,
                other => VaultError::Corrupted(other.to_string()),
            })?;
        // Le contenu déchiffré est effacé de la mémoire à la fin de la fonction.
        let mut plaintext = Zeroizing::new(Vec::new());
        reader
            .read_to_end(&mut plaintext)
            .map_err(|e| VaultError::Corrupted(e.to_string()))?;
        let text = std::str::from_utf8(&plaintext)
            .map_err(|_| VaultError::Corrupted("content is not UTF-8".into()))?;
        let contents: Contents =
            toml::from_str(text).map_err(|e| VaultError::Corrupted(e.to_string()))?;
        if contents.version != FORMAT_VERSION {
            return Err(VaultError::UnsupportedVersion(contents.version));
        }
        let secrets = contents
            .secrets
            .into_iter()
            // Déplacer le `String` garde le même tampon : `Zeroizing` l'effacera.
            .map(|entry| (entry.host_id, Zeroizing::new(entry.secret)))
            .collect();
        let action_secrets = contents
            .action_secrets
            .into_iter()
            .map(|entry| (entry.action_id, Zeroizing::new(entry.secret)))
            .collect();
        Ok(Self {
            path,
            master,
            secrets,
            action_secrets,
            work_factor: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Nombre de secrets (hôtes et actions).
    pub fn len(&self) -> usize {
        self.secrets.len() + self.action_secrets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.secrets.is_empty() && self.action_secrets.is_empty()
    }

    /// Secret d'une action à la connexion (copie qui s'efface à la destruction).
    pub fn action(&self, action_id: u64) -> Option<Zeroizing<String>> {
        self.action_secrets.get(&action_id).cloned()
    }

    /// Identifiants des actions qui ont un secret enregistré.
    pub fn action_ids(&self) -> Vec<u64> {
        let mut ids: Vec<u64> = self.action_secrets.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Enregistre le secret d'une action ; renvoie l'écriture à exécuter (lente).
    pub fn set_action(&mut self, action_id: u64, secret: Zeroizing<String>) -> Result<SaveJob> {
        self.action_secrets.insert(action_id, secret);
        self.save_job()
    }

    /// Oublie le secret d'une action ; renvoie l'écriture à exécuter (lente).
    pub fn remove_action(&mut self, action_id: u64) -> Result<SaveJob> {
        self.action_secrets.remove(&action_id);
        self.save_job()
    }

    /// Secret enregistré pour un hôte (copie qui s'efface à la destruction).
    pub fn get(&self, host_id: u64) -> Option<Zeroizing<String>> {
        self.secrets.get(&host_id).cloned()
    }

    pub fn contains(&self, host_id: u64) -> bool {
        self.secrets.contains_key(&host_id)
    }

    /// Enregistre un secret ; renvoie l'écriture à exécuter (lente).
    pub fn set(&mut self, host_id: u64, secret: Zeroizing<String>) -> Result<SaveJob> {
        self.secrets.insert(host_id, secret);
        self.save_job()
    }

    /// Oublie un secret ; renvoie l'écriture à exécuter (lente).
    pub fn remove(&mut self, host_id: u64) -> Result<SaveJob> {
        self.secrets.remove(&host_id);
        self.save_job()
    }

    /// Vérifie le mot de passe maître actuel (avant de le changer), sans relire le fichier.
    /// Comparaison en temps constant sur des longueurs égales.
    pub fn verify_master(&self, candidate: &str) -> bool {
        use age::secrecy::ExposeSecret;
        let (a, b) = (self.master.expose_secret().as_bytes(), candidate.as_bytes());
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    /// Change le mot de passe maître ; renvoie l'écriture à exécuter (lente).
    pub fn change_master(&mut self, master: SecretString) -> Result<SaveJob> {
        self.master = master;
        self.save_job()
    }

    /// Prépare l'écriture : contenu sérialisé (dans un tampon effaçable) et mot de passe
    /// maître, prêts à être chiffrés ailleurs.
    pub fn save_job(&self) -> Result<SaveJob> {
        let mut entries: Vec<Entry> = self
            .secrets
            .iter()
            .map(|(&host_id, secret)| Entry {
                host_id,
                secret: secret.as_str().to_owned(),
            })
            .collect();
        entries.sort_by_key(|e| e.host_id);
        let mut action_entries: Vec<ActionEntry> = self
            .action_secrets
            .iter()
            .map(|(&action_id, secret)| ActionEntry {
                action_id,
                secret: secret.as_str().to_owned(),
            })
            .collect();
        action_entries.sort_by_key(|e| e.action_id);
        let contents = Contents {
            version: FORMAT_VERSION,
            secrets: entries,
            action_secrets: action_entries,
        };
        let plaintext = toml::to_string(&contents).map(Zeroizing::new);
        // Copies temporaires des secrets : effacées avant de rendre la main.
        for mut entry in contents.secrets {
            zeroize::Zeroize::zeroize(&mut entry.secret);
        }
        for mut entry in contents.action_secrets {
            zeroize::Zeroize::zeroize(&mut entry.secret);
        }
        Ok(SaveJob {
            path: self.path.clone(),
            master: self.master.clone(),
            plaintext: plaintext.map_err(|e| VaultError::Encrypt(e.to_string()))?,
            work_factor: self.work_factor,
        })
    }
}

/// Écriture chiffrée en attente (à exécuter hors du fil de l'interface).
pub struct SaveJob {
    path: PathBuf,
    master: SecretString,
    plaintext: Zeroizing<String>,
    work_factor: Option<u8>,
}

impl fmt::Debug for SaveJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveJob")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl SaveJob {
    /// Chiffre et écrit le coffre de façon atomique (fichier temporaire puis renommage,
    /// droits 0600 sous Unix).
    pub fn write(self) -> Result<()> {
        let mut recipient = age::scrypt::Recipient::new(self.master.clone());
        if let Some(log_n) = self.work_factor {
            recipient.set_work_factor(log_n);
        }
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .map_err(|e| VaultError::Encrypt(e.to_string()))?;
        let mut encrypted = Vec::new();
        let mut writer = encryptor
            .wrap_output(&mut encrypted)
            .map_err(|e| VaultError::Encrypt(e.to_string()))?;
        writer
            .write_all(self.plaintext.as_bytes())
            .and_then(|()| writer.finish().map(|_| ()))
            .map_err(|e| VaultError::Encrypt(e.to_string()))?;

        let io = |source| VaultError::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = self.path.with_extension("age.tmp");
        let mut file = open_private(&tmp).map_err(io)?;
        file.write_all(&encrypted).map_err(io)?;
        file.sync_all().map_err(io)?;
        std::fs::rename(&tmp, &self.path).map_err(io)?;
        Ok(())
    }
}

fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Coût `scrypt` réduit pour des tests rapides (jamais utilisé hors tests).
    const TEST_WORK_FACTOR: u8 = 10;
    const MASTER: &str = "correct horse battery";

    fn temp_path() -> PathBuf {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-vault-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vault.age");
        let _ = std::fs::remove_file(&path);
        path
    }

    fn master(s: &str) -> SecretString {
        SecretString::from(s.to_owned())
    }

    fn create(path: &Path) -> Vault {
        Vault::create_with(path.to_owned(), master(MASTER), Some(TEST_WORK_FACTOR)).unwrap()
    }

    fn secret(s: &str) -> Zeroizing<String> {
        Zeroizing::new(s.to_owned())
    }

    #[test]
    fn create_unlock_round_trip() {
        let path = temp_path();
        let mut vault = create(&path);
        vault.set(1, secret("hunter2")).unwrap().write().unwrap();
        vault
            .set(7, secret("pass phrase é"))
            .unwrap()
            .write()
            .unwrap();

        let reopened = Vault::unlock(&path, master(MASTER)).unwrap();
        assert_eq!(reopened.len(), 2);
        assert_eq!(
            reopened.get(1).as_deref().map(String::as_str),
            Some("hunter2")
        );
        assert_eq!(
            reopened.get(7).as_deref().map(String::as_str),
            Some("pass phrase é")
        );
        assert!(reopened.get(2).is_none());
    }

    #[test]
    fn action_secrets_are_kept_apart_from_host_secrets() {
        let path = temp_path();
        let mut vault = create(&path);
        vault.set(1, secret("hôte")).unwrap().write().unwrap();
        vault
            .set_action(1, secret("enable"))
            .unwrap()
            .write()
            .unwrap();
        let mut reopened = Vault::unlock(&path, master(MASTER)).unwrap();
        assert_eq!(reopened.len(), 2);
        assert_eq!(reopened.get(1).as_deref().map(String::as_str), Some("hôte"));
        assert_eq!(
            reopened.action(1).as_deref().map(String::as_str),
            Some("enable")
        );
        assert_eq!(reopened.action_ids(), vec![1]);
        reopened.remove_action(1).unwrap().write().unwrap();
        let reopened = Vault::unlock(&path, master(MASTER)).unwrap();
        assert!(reopened.action(1).is_none());
        assert_eq!(reopened.len(), 1);
    }

    #[test]
    fn an_old_vault_without_action_secrets_opens() {
        let path = temp_path();
        let old = Contents {
            version: FORMAT_VERSION,
            secrets: vec![Entry {
                host_id: 3,
                secret: "ancien".into(),
            }],
            action_secrets: Vec::new(),
        };
        let text = toml::to_string(&old).unwrap();
        assert!(!text.contains("action"), "ancien format : {text}");
        let vault = Vault {
            path: path.clone(),
            master: master(MASTER),
            secrets: HashMap::new(),
            action_secrets: HashMap::new(),
            work_factor: Some(TEST_WORK_FACTOR),
        };
        let mut job = vault.save_job().unwrap();
        job.plaintext = Zeroizing::new(text);
        job.write().unwrap();
        let reopened = Vault::unlock(&path, master(MASTER)).unwrap();
        assert_eq!(
            reopened.get(3).as_deref().map(String::as_str),
            Some("ancien")
        );
        assert!(reopened.action_ids().is_empty());
    }

    #[test]
    fn remove_is_persisted() {
        let path = temp_path();
        let mut vault = create(&path);
        vault.set(1, secret("a")).unwrap().write().unwrap();
        vault.remove(1).unwrap().write().unwrap();
        assert!(Vault::unlock(&path, master(MASTER)).unwrap().is_empty());
    }

    #[test]
    fn wrong_password_is_rejected() {
        let path = temp_path();
        create(&path);
        let err = Vault::unlock(&path, master("mauvais mot de passe")).unwrap_err();
        assert!(matches!(err, VaultError::WrongPassword), "{err}");
    }

    #[test]
    fn file_is_unreadable_and_private() {
        let path = temp_path();
        let mut vault = create(&path);
        vault
            .set(42, secret("SuperSecretValue"))
            .unwrap()
            .write()
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"age-encryption.org/v1"));
        let text = String::from_utf8_lossy(&bytes);
        for leak in ["SuperSecretValue", "host_id", "secrets", MASTER] {
            assert!(!text.contains(leak), "« {leak} » lisible dans le fichier");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(!path.with_extension("age.tmp").exists());
    }

    #[test]
    fn tampering_is_detected() {
        let path = temp_path();
        let mut vault = create(&path);
        vault.set(1, secret("hunter2")).unwrap().write().unwrap();
        let original = std::fs::read(&path).unwrap();
        // Un octet modifié dans la charge chiffrée (fin du fichier) puis dans l'en-tête.
        for index in [original.len() - 5, 30] {
            let mut bytes = original.clone();
            bytes[index] ^= 0x01;
            std::fs::write(&path, &bytes).unwrap();
            assert!(
                Vault::unlock(&path, master(MASTER)).is_err(),
                "modification à l'octet {index} non détectée"
            );
        }
    }

    #[test]
    fn change_master_password() {
        let path = temp_path();
        let mut vault = create(&path);
        vault.set(1, secret("a")).unwrap().write().unwrap();
        vault
            .change_master(master("nouveau mot de passe maître"))
            .unwrap()
            .write()
            .unwrap();
        assert!(matches!(
            Vault::unlock(&path, master(MASTER)),
            Err(VaultError::WrongPassword)
        ));
        let vault = Vault::unlock(&path, master("nouveau mot de passe maître")).unwrap();
        assert_eq!(vault.get(1).as_deref().map(String::as_str), Some("a"));
    }

    #[test]
    fn create_refuses_to_overwrite_and_unlock_needs_a_file() {
        let path = temp_path();
        create(&path);
        assert!(matches!(
            Vault::create_with(path.clone(), master(MASTER), Some(TEST_WORK_FACTOR)),
            Err(VaultError::AlreadyExists(_))
        ));
        assert!(matches!(
            Vault::unlock(temp_path(), master(MASTER)),
            Err(VaultError::NotFound(_))
        ));
    }

    #[test]
    fn debug_never_prints_secrets() {
        let path = temp_path();
        let mut vault = create(&path);
        let job = vault.set(1, secret("hunter2")).unwrap();
        for text in [format!("{vault:?}"), format!("{job:?}")] {
            assert!(
                !text.contains("hunter2") && !text.contains(MASTER),
                "{text}"
            );
        }
    }

    #[test]
    fn verify_master_password() {
        let vault = create(&temp_path());
        assert!(vault.verify_master(MASTER));
        assert!(!vault.verify_master("autre chose"));
        assert!(!vault.verify_master(""));
        assert!(!vault.verify_master(&format!("{MASTER} ")));
    }

    #[test]
    fn master_password_rules() {
        assert_eq!(check_master("court", "court"), Err(MasterProblem::TooShort));
        assert_eq!(
            check_master("assez long mot", "autre chose"),
            Err(MasterProblem::Mismatch)
        );
        assert!(check_master("assez long mot", "assez long mot").is_ok());
    }
}
