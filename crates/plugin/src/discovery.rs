//! Plugins installés : un dossier par plugin, `<plugins>/<id>/plugin.toml` et `plugin.wasm`.
//! Le nom du dossier doit être l'identifiant du manifeste.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Manifest, ManifestError};

/// Nom du manifeste dans le dossier d'un plugin.
pub const MANIFEST_FILE: &str = "plugin.toml";
/// Nom du module dans le dossier d'un plugin.
pub const MODULE_FILE: &str = "plugin.wasm";

/// Plugin trouvé sur le disque (pas encore chargé).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// Empreinte SHA-256 du `.wasm` (hexadécimal, minuscules).
    pub sha256: String,
}

/// Dossier de plugin refusé.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FindError {
    #[error("{0}")]
    Manifest(ManifestError),
    #[error("the folder {folder:?} holds the plugin {id:?}: they must have the same name")]
    FolderName { folder: String, id: String },
    #[error("{0} is missing")]
    Missing(&'static str),
    #[error("the module is too large ({0} bytes)")]
    TooLarge(u64),
    #[error("the module changed since it was approved")]
    Changed,
    #[error("{0}")]
    Io(String),
}

/// Empreinte SHA-256 en hexadécimal.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Lit les plugins d'un dossier, triés par nom de dossier. Dossier absent = aucun plugin.
/// Chaque dossier refusé est rendu avec son nom et la raison.
pub fn scan(dir: &Path) -> Vec<Result<Found, (String, FindError)>> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        // Dossiers de travail de l’installation (`.incoming-<id>`, `.old-<id>`).
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .map(|path| {
            let folder = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            read(&path).map_err(|e| (folder, e))
        })
        .collect()
}

/// Lit un dossier de plugin : manifeste vérifié, nom du dossier, empreinte du module.
pub fn read(path: &Path) -> Result<Found, FindError> {
    let text = std::fs::read_to_string(path.join(MANIFEST_FILE)).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => FindError::Missing(MANIFEST_FILE),
        _ => FindError::Io(e.to_string()),
    })?;
    let manifest = Manifest::parse(&text).map_err(FindError::Manifest)?;
    let folder = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if folder != manifest.id {
        return Err(FindError::FolderName {
            folder,
            id: manifest.id,
        });
    }
    let wasm = read_module(path)?;
    Ok(Found {
        dir: path.to_owned(),
        manifest,
        sha256: sha256_hex(&wasm),
    })
}

fn read_module(dir: &Path) -> Result<Vec<u8>, FindError> {
    let path = dir.join(MODULE_FILE);
    let size = std::fs::metadata(&path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => FindError::Missing(MODULE_FILE),
            _ => FindError::Io(e.to_string()),
        })?
        .len();
    if size > crate::runtime::MAX_MODULE as u64 {
        return Err(FindError::TooLarge(size));
    }
    std::fs::read(&path).map_err(|e| FindError::Io(e.to_string()))
}

impl Found {
    /// Lit le module et vérifie qu'il est TOUJOURS celui dont l'empreinte a été accordée (le
    /// fichier a pu être remplacé depuis la recherche).
    pub fn module(&self, approved_sha256: &str) -> Result<Vec<u8>, FindError> {
        let wasm = read_module(&self.dir)?;
        if sha256_hex(&wasm) != approved_sha256 {
            return Err(FindError::Changed);
        }
        Ok(wasm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "id = \"hello\"\nname = \"Hello\"\nversion = \"0.1.0\"\napi = \"0.1\"\n";

    #[test]
    fn plugins_are_found_by_folder_and_checked() {
        let root = crate::files::temp_dir();
        assert!(scan(&root.join("absent")).is_empty());

        let hello = root.join("hello");
        std::fs::create_dir_all(&hello).unwrap();
        std::fs::write(hello.join(MANIFEST_FILE), MANIFEST).unwrap();
        std::fs::write(hello.join(MODULE_FILE), b"\0asm").unwrap();
        let wrong = root.join("other");
        std::fs::create_dir_all(&wrong).unwrap();
        std::fs::write(wrong.join(MANIFEST_FILE), MANIFEST).unwrap();
        let empty = root.join("zzz");
        std::fs::create_dir_all(&empty).unwrap();

        let found = scan(&root);
        assert_eq!(found.len(), 3);
        let hello_found = found[0].clone().unwrap();
        assert_eq!(hello_found.manifest.id, "hello");
        assert_eq!(hello_found.sha256, sha256_hex(b"\0asm"));
        assert!(matches!(&found[1], Err((f, FindError::FolderName { .. })) if f == "other"));
        assert!(matches!(
            &found[2],
            Err((_, FindError::Missing(MANIFEST_FILE)))
        ));

        // Module remplacé après la recherche : refusé au chargement.
        assert!(hello_found.module(&hello_found.sha256).is_ok());
        std::fs::write(hello.join(MODULE_FILE), b"\0asm\x01").unwrap();
        assert_eq!(
            hello_found.module(&hello_found.sha256),
            Err(FindError::Changed)
        );
    }

    #[test]
    fn known_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
