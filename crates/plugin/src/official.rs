//! Liste des plugins officiels (étape 27b) : `official.toml`, publié dans une release du
//! dépôt `sshrust-plugins` et signé par la clé minisign « plugins » (distincte de celle de
//! l'application).
//!
//! Un plugin est officiel si son dépôt est dans la liste ET si sa release est signée par la
//! clé « plugins ». Les identifiants de la liste sont réservés : un autre dépôt ne peut pas
//! les prendre. Le numéro de liste ne redescend jamais (une liste plus ancienne, rejouée par
//! un réseau hostile, est refusée) et les versions retirées ne se lancent plus.

use minisign_verify::PublicKey;
use serde::Deserialize;

use crate::manifest::is_slug;
use crate::package::{PackageError, Repo, check_signature};

/// Nom du fichier signé dans la release.
pub const OFFICIAL_FILE: &str = "official.toml";
/// Noms et descriptions des plugins officiels, signés à part (même release, même clé) : une
/// liste qui les contiendrait serait refusée par SSHRUST 0.4.0, qui lit la liste strictement.
pub const CATALOG_FILE: &str = "catalog.toml";
/// Longueurs maximales dans le catalogue (en caractères).
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 300;
/// Taille maximale de la liste et de sa signature.
pub const MAX_LIST: u64 = 256 * 1024;

/// Plugin officiel : identifiant et dépôt GitHub (`auteur/dépôt`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfficialPlugin {
    pub id: String,
    pub repo: String,
}

/// Version retirée : elle ne se lance plus et ne s'installe plus.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoked {
    pub id: String,
    pub version: String,
}

/// Liste signée et vérifiée. Un champ inconnu au premier niveau est ignoré (ajouté par une
/// version plus récente) ; les entrées restent strictes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OfficialList {
    /// Numéro de la liste : le plus haut vu est retenu.
    pub serial: u64,
    #[serde(default, rename = "plugin")]
    pub plugins: Vec<OfficialPlugin>,
    #[serde(default)]
    pub revoked: Vec<Revoked>,
}

/// Place d'un plugin par rapport à la liste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// Dépôt listé pour cet identifiant.
    Official,
    /// Identifiant réservé à un autre dépôt.
    Reserved,
    /// Absent de la liste : plugin communautaire.
    Community,
}

/// Liste refusée.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OfficialError {
    #[error("official list: {0}")]
    Signature(PackageError),
    #[error("unreadable official list: {0}")]
    Syntax(String),
    #[error("invalid entry in the official list: {0}")]
    Entry(String),
    #[error("official list {found} is older than the known list {known}")]
    Older { known: u64, found: u64 },
}

impl OfficialList {
    /// Vérifie la signature (clé « plugins », commentaire de confiance qui nomme
    /// `official.toml`) puis lit la liste.
    pub fn verify(text: &str, signature: &str, key: &str) -> Result<Self, OfficialError> {
        let key = PublicKey::from_base64(key.trim())
            .map_err(|_| OfficialError::Signature(PackageError::NoKey))?;
        check_signature(&key, text.as_bytes(), signature, OFFICIAL_FILE)
            .map_err(OfficialError::Signature)?;
        let list: OfficialList =
            toml::from_str(text).map_err(|e| OfficialError::Syntax(e.message().to_owned()))?;
        for plugin in &list.plugins {
            if !is_slug(&plugin.id, 3, 40) || Repo::parse(&plugin.repo).is_err() {
                return Err(OfficialError::Entry(format!(
                    "{} {}",
                    plugin.id, plugin.repo
                )));
            }
        }
        Ok(list)
    }

    /// Refuse une liste plus ancienne que celle déjà retenue.
    pub fn not_older_than(&self, known: Option<&OfficialList>) -> Result<(), OfficialError> {
        match known {
            Some(known) if self.serial < known.serial => Err(OfficialError::Older {
                known: known.serial,
                found: self.serial,
            }),
            _ => Ok(()),
        }
    }

    /// Place de `id` publié par `repo` (dépôts comparés sans casse, comme GitHub).
    pub fn listing(&self, id: &str, repo: &Repo) -> Listing {
        let mut reserved = false;
        for plugin in self.plugins.iter().filter(|p| p.id == id) {
            if Repo::parse(&plugin.repo).is_ok_and(|listed| same_repo(&listed, repo)) {
                return Listing::Official;
            }
            reserved = true;
        }
        if reserved {
            Listing::Reserved
        } else {
            Listing::Community
        }
    }

    pub fn is_revoked(&self, id: &str, version: &str) -> bool {
        self.revoked
            .iter()
            .any(|r| r.id == id && r.version == version)
    }
}

/// Texte du catalogue en français et en anglais (l'anglais reprend le français s'il manque).
/// Souple : une autre langue ajoutée plus tard est ignorée.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CatalogText {
    pub fr: String,
    #[serde(default)]
    pub en: Option<String>,
}

impl CatalogText {
    pub fn get(&self, lang: &str) -> &str {
        match (lang, &self.en) {
            ("en", Some(en)) => en,
            _ => &self.fr,
        }
    }

    fn is_valid(&self, max: usize) -> bool {
        std::iter::once(&self.fr).chain(&self.en).all(|t| {
            !t.trim().is_empty() && t.chars().count() <= max && !t.chars().any(char::is_control)
        })
    }
}

/// Présentation d'un plugin officiel dans la page Plugins.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: CatalogText,
    pub description: CatalogText,
}

/// Catalogue signé : une entrée mal formée est écartée, pas tout le catalogue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Catalog {
    #[serde(default, rename = "plugin")]
    pub plugins: Vec<CatalogEntry>,
}

impl Catalog {
    /// Vérifie la signature (clé « plugins », commentaire qui nomme `catalog.toml`) puis lit.
    pub fn verify(text: &str, signature: &str, key: &str) -> Result<Self, OfficialError> {
        let key = PublicKey::from_base64(key.trim())
            .map_err(|_| OfficialError::Signature(PackageError::NoKey))?;
        check_signature(&key, text.as_bytes(), signature, CATALOG_FILE)
            .map_err(OfficialError::Signature)?;
        let mut catalog: Catalog =
            toml::from_str(text).map_err(|e| OfficialError::Syntax(e.message().to_owned()))?;
        catalog.plugins.retain(|p| {
            is_slug(&p.id, 3, 40)
                && p.name.is_valid(MAX_NAME)
                && p.description.is_valid(MAX_DESCRIPTION)
        });
        Ok(catalog)
    }

    pub fn entry(&self, id: &str) -> Option<&CatalogEntry> {
        self.plugins.iter().find(|p| p.id == id)
    }
}

fn same_repo(a: &Repo, b: &Repo) -> bool {
    a.to_string().eq_ignore_ascii_case(&b.to_string())
}

/// Copie locale de la dernière liste retenue, dans le dossier des plugins (fichiers ignorés
/// par la recherche de plugins) : revérifiée à chaque lecture.
fn cache_files(plugins_dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    (
        plugins_dir.join(OFFICIAL_FILE),
        plugins_dir.join(format!("{OFFICIAL_FILE}.minisig")),
    )
}

/// Catalogue gardé lors d’une vérification précédente, s’il est encore valide.
pub fn load_cached_catalog(plugins_dir: &std::path::Path, key: &str) -> Option<Catalog> {
    let text = std::fs::read_to_string(plugins_dir.join(CATALOG_FILE)).ok()?;
    let signature =
        std::fs::read_to_string(plugins_dir.join(format!("{CATALOG_FILE}.minisig"))).ok()?;
    Catalog::verify(&text, &signature, key).ok()
}

/// Garde le catalogue vérifié (0600, écriture atomique).
pub fn save_cached_catalog(
    plugins_dir: &std::path::Path,
    text: &str,
    signature: &str,
) -> std::io::Result<()> {
    crate::files::write_private(
        &plugins_dir.join(format!("{CATALOG_FILE}.minisig")),
        signature.as_bytes(),
    )?;
    crate::files::write_private(&plugins_dir.join(CATALOG_FILE), text.as_bytes())
}

/// Liste gardée lors d'une vérification précédente, si elle est encore valide.
pub fn load_cached(plugins_dir: &std::path::Path, key: &str) -> Option<OfficialList> {
    let (list, sig) = cache_files(plugins_dir);
    let text = std::fs::read_to_string(list).ok()?;
    let signature = std::fs::read_to_string(sig).ok()?;
    OfficialList::verify(&text, &signature, key).ok()
}

/// Garde la liste vérifiée (0600, écriture atomique).
pub fn save_cached(
    plugins_dir: &std::path::Path,
    text: &str,
    signature: &str,
) -> std::io::Result<()> {
    let (list, sig) = cache_files(plugins_dir);
    crate::files::write_private(&sig, signature.as_bytes())?;
    crate::files::write_private(&list, text.as_bytes())
}
