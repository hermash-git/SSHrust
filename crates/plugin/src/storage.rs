//! Petites données propres à un plugin (permission `storage`) : clé → texte, 1 Mio au plus,
//! dans `<données>/sshrust/plugin-data/<id>/storage.json` (0600, écriture atomique).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Taille totale au plus (clés + valeurs, en octets).
pub const MAX_STORAGE: usize = 1024 * 1024;
/// Longueur d'une clé au plus (octets).
pub const MAX_KEY: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    #[error("invalid key (1 to 128 bytes, no control character)")]
    Key,
    #[error("storage full (at most 1 MiB)")]
    Full,
    #[error("storage could not be saved: {0}")]
    Io(String),
}

/// Données d'un plugin.
#[derive(Debug)]
pub struct Storage {
    path: PathBuf,
    values: BTreeMap<String, String>,
}

impl Storage {
    /// Lit le fichier ; absent ou illisible = vide (le fichier illisible n'est remplacé qu'à la
    /// prochaine écriture du plugin : ce sont SES données, pas celles de l'utilisateur).
    pub fn open(path: &Path) -> Self {
        let values = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path: path.to_owned(),
            values,
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// Écrit (ou efface avec `None`) une valeur et enregistre.
    pub fn set(&mut self, key: &str, value: Option<&str>) -> Result<(), StorageError> {
        if key.is_empty() || key.len() > MAX_KEY || key.chars().any(char::is_control) {
            return Err(StorageError::Key);
        }
        let mut next = self.values.clone();
        match value {
            Some(value) => {
                next.insert(key.to_owned(), value.to_owned());
            }
            None => {
                if next.remove(key).is_none() {
                    return Ok(());
                }
            }
        }
        let used: usize = next.iter().map(|(k, v)| k.len() + v.len()).sum();
        if used > MAX_STORAGE {
            return Err(StorageError::Full);
        }
        let bytes = serde_json::to_vec(&next).map_err(|e| StorageError::Io(e.to_string()))?;
        crate::files::write_private(&self.path, &bytes)
            .map_err(|e| StorageError::Io(e.to_string()))?;
        self.values = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_a_restart_and_the_size_is_limited() {
        let dir = crate::files::temp_dir();
        let path = dir.join("hello").join("storage.json");
        let mut storage = Storage::open(&path);
        storage.set("count", Some("3")).unwrap();
        assert_eq!(Storage::open(&path).get("count"), Some("3"));

        let big = "x".repeat(MAX_STORAGE);
        assert_eq!(storage.set("big", Some(&big)), Err(StorageError::Full));
        assert_eq!(storage.get("big"), None, "nothing kept after a refusal");
        assert_eq!(storage.set("", Some("a")), Err(StorageError::Key));
        assert_eq!(
            storage.set(&"k".repeat(MAX_KEY + 1), Some("a")),
            Err(StorageError::Key)
        );
        storage.set("count", None).unwrap();
        assert_eq!(Storage::open(&path).get("count"), None);
    }
}
