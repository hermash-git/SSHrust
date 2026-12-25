//! Plugins publiés dans les releases GitHub (étape 27b), sans réseau : le téléchargement est
//! fait par l'application, ce module lit la release, vérifie les signatures et installe.
//!
//! Une release contient `<id>-<version>.toml` et `<id>-<version>.wasm`, chacun avec son
//! `.minisig`. Le commentaire de confiance de chaque signature (signé lui aussi) doit nommer
//! le fichier : une ancienne version, même bien signée, ne peut pas passer pour une nouvelle.
//! La clé de l'auteur est celle de son manifeste à la PREMIÈRE installation ; ensuite seule la
//! clé retenue est acceptée.

use std::fmt;
use std::path::{Path, PathBuf};

use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

use crate::discovery::{MANIFEST_FILE, MODULE_FILE, sha256_hex};
use crate::manifest::is_slug;
use crate::{Manifest, ManifestError};

/// Taille maximale d'un manifeste téléchargé.
pub const MAX_MANIFEST: u64 = 64 * 1024;
/// Taille maximale d'une signature téléchargée.
pub const MAX_SIGNATURE: u64 = 4 * 1024;
/// Taille maximale de la réponse de GitHub décrivant une release.
pub const MAX_RELEASE_JSON: u64 = 1024 * 1024;
/// Dossier de la version précédente, dans le dossier du plugin.
pub const PREVIOUS_DIR: &str = "previous";

/// Paquet refusé.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("{0:?} is not a GitHub repository (expected owner/name)")]
    Repo(String),
    #[error("unreadable release description: {0}")]
    BadJson(String),
    #[error("the release tag {0:?} is not a version (expected v1.2.3)")]
    Tag(String),
    #[error("the release holds no plugin for version {0}")]
    NoPackage(String),
    #[error("the release holds several plugins for version {0}")]
    SeveralPackages(String),
    #[error("{0} is missing from the release")]
    Missing(String),
    #[error("{name} is too large ({size} bytes)")]
    TooLarge { name: String, size: u64 },
    #[error("{0} is not UTF-8 text")]
    NotText(String),
    #[error("{0}")]
    Manifest(ManifestError),
    #[error("the manifest has no public_key: a plugin installed from GitHub must be signed")]
    NoKey,
    #[error("the plugin is now signed by key {found}, not by key {pinned} kept at installation")]
    KeyChanged { pinned: String, found: String },
    #[error("bad signature for {0}")]
    BadSignature(String),
    #[error("the signature of {0} names another file")]
    OtherFile(String),
    #[error("the manifest is for plugin {manifest:?}, the release for {release:?}")]
    IdMismatch { manifest: String, release: String },
    #[error("the manifest is for version {manifest}, the release for {release}")]
    VersionMismatch { manifest: String, release: String },
    #[error("version {found} is not newer than the installed {installed}")]
    NotNewer { installed: String, found: String },
    #[error("plugin id {id:?} is reserved for the official plugin from {official}")]
    Reserved { id: String, official: String },
    #[error("version {version} of plugin {id:?} was withdrawn")]
    Revoked { id: String, version: String },
}

/// Dépôt GitHub `auteur/nom`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub owner: String,
    pub name: String,
}

impl Repo {
    /// Lit `auteur/nom` (ou `https://github.com/auteur/nom`), selon les règles de GitHub.
    pub fn parse(text: &str) -> Result<Self, PackageError> {
        let bad = || PackageError::Repo(text.trim().to_owned());
        let trimmed = text.trim().trim_end_matches('/');
        let path = trimmed
            .strip_prefix("https://github.com/")
            .or_else(|| trimmed.strip_prefix("github.com/"))
            .unwrap_or(trimmed);
        let path = path.strip_suffix(".git").unwrap_or(path);
        let (owner, name) = path.split_once('/').ok_or_else(bad)?;
        let owner_ok = (1..=39).contains(&owner.len())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !owner.starts_with('-');
        let name_ok = (1..=100).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && name != "."
            && name != "..";
        if !owner_ok || !name_ok {
            return Err(bad());
        }
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Chemin de l'API GitHub de la dernière release publiée.
    pub fn latest_release_path(&self) -> String {
        format!("repos/{}/{}/releases/latest", self.owner, self.name)
    }
}

impl fmt::Display for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Fichier d'une release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Plugin trouvé dans une release (rien n'est encore téléchargé ni vérifié).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub page: String,
    pub manifest: Asset,
    pub manifest_sig: Asset,
    pub module: Asset,
    pub module_sig: Asset,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Fichiers d'une release quelconque (liste officielle) : tag et pièces jointes.
pub fn parse_assets(json: &str) -> Result<(String, Vec<Asset>), PackageError> {
    let release: GhRelease =
        serde_json::from_str(json).map_err(|e| PackageError::BadJson(e.to_string()))?;
    let assets = release
        .assets
        .into_iter()
        .map(|a| Asset {
            name: a.name,
            url: a.browser_download_url,
            size: a.size,
        })
        .collect();
    Ok((release.tag_name, assets))
}

/// Version `x.y.z` comparable.
pub fn version_key(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.').map(|p| p.parse::<u64>().ok());
    let key = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(key)
}

/// Lit la description d'une release (réponse de `releases/latest`).
pub fn parse_release(json: &str) -> Result<Release, PackageError> {
    let release: GhRelease =
        serde_json::from_str(json).map_err(|e| PackageError::BadJson(e.to_string()))?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .unwrap_or(&release.tag_name)
        .to_owned();
    if version_key(&version).is_none() {
        return Err(PackageError::Tag(release.tag_name));
    }
    let suffix = format!("-{version}.toml");
    let ids: Vec<&str> = release
        .assets
        .iter()
        .filter_map(|a| a.name.strip_suffix(&suffix))
        .filter(|id| is_slug(id, 3, 40))
        .collect();
    let id = match ids.as_slice() {
        [id] => (*id).to_owned(),
        [] => return Err(PackageError::NoPackage(version)),
        _ => return Err(PackageError::SeveralPackages(version)),
    };
    let find = |name: String| -> Result<Asset, PackageError> {
        let asset = release
            .assets
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| PackageError::Missing(name.clone()))?;
        Ok(Asset {
            name,
            url: asset.browser_download_url.clone(),
            size: asset.size,
        })
    };
    let manifest = find(format!("{id}-{version}.toml"))?;
    let module = find(format!("{id}-{version}.wasm"))?;
    let manifest_sig = find(format!("{}.minisig", manifest.name))?;
    let module_sig = find(format!("{}.minisig", module.name))?;
    for (asset, max) in [
        (&manifest, MAX_MANIFEST),
        (&module, crate::runtime::MAX_MODULE as u64),
        (&manifest_sig, MAX_SIGNATURE),
        (&module_sig, MAX_SIGNATURE),
    ] {
        if asset.size > max {
            return Err(PackageError::TooLarge {
                name: asset.name.clone(),
                size: asset.size,
            });
        }
    }
    Ok(Release {
        id,
        version,
        page: release.html_url,
        manifest,
        manifest_sig,
        module,
        module_sig,
    })
}

/// Fichiers téléchargés d'une release (en mémoire seulement).
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub manifest: Vec<u8>,
    pub manifest_sig: String,
    pub module: Vec<u8>,
    pub module_sig: String,
}

/// Ce que l'installation attend.
#[derive(Debug, Clone, Copy, Default)]
pub struct Expect<'a> {
    /// Clé retenue à la première installation (mise à jour).
    pub pinned_key: Option<&'a str>,
    /// Version installée : la release doit être plus récente.
    pub installed_version: Option<&'a str>,
    /// Dépôt de la liste officielle : la release doit être signée par cette clé (« plugins »),
    /// qui remplace celle du manifeste et la clé retenue (la liste signée fait foi).
    pub official_key: Option<&'a str>,
}

/// Paquet vérifié, prêt à être installé après l'accord de l'utilisateur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub repo: Repo,
    pub manifest: Manifest,
    pub manifest_text: String,
    pub module: Vec<u8>,
    pub sha256: String,
    /// Clé de l'auteur (base64) qui a signé les deux fichiers.
    pub key: String,
    /// Signé par la clé « plugins » pour un dépôt de la liste officielle.
    pub official: bool,
}

/// Identifiant d'une clé publique minisign, comme l'affiche `minisign` (16 chiffres hexa).
pub fn key_id(key: &str) -> Option<String> {
    let bytes = base64_decode(key.trim())?;
    if bytes.len() != 42 || &bytes[..2] != b"Ed" {
        return None;
    }
    let id: [u8; 8] = bytes[2..10].try_into().ok()?;
    Some(format!("{:016X}", u64::from_le_bytes(id)))
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub(crate) fn check_signature(
    key: &PublicKey,
    bytes: &[u8],
    signature: &str,
    file: &str,
) -> Result<(), PackageError> {
    let signature =
        Signature::decode(signature).map_err(|_| PackageError::BadSignature(file.to_owned()))?;
    key.verify(bytes, &signature, false)
        .map_err(|_| PackageError::BadSignature(file.to_owned()))?;
    let named = signature
        .trusted_comment()
        .split_whitespace()
        .any(|part| part == format!("file:{file}"));
    if !named {
        return Err(PackageError::OtherFile(file.to_owned()));
    }
    Ok(())
}

/// Vérifie les fichiers téléchargés d'une release : signatures de la clé de l'auteur (celle
/// retenue s'il y en a une), noms signés, id et version identiques à ceux de la release.
pub fn verify(
    repo: &Repo,
    release: &Release,
    files: Downloaded,
    expect: Expect<'_>,
) -> Result<Verified, PackageError> {
    let manifest_text = String::from_utf8(files.manifest)
        .map_err(|_| PackageError::NotText(release.manifest.name.clone()))?;
    let manifest = Manifest::parse(&manifest_text).map_err(PackageError::Manifest)?;
    let key_text = match expect.official_key {
        Some(official) => official.trim().to_owned(),
        None => {
            let own_key = manifest.public_key.clone().ok_or(PackageError::NoKey)?;
            match expect.pinned_key {
                Some(pinned) if pinned.trim() != own_key.trim() => {
                    return Err(PackageError::KeyChanged {
                        pinned: key_id(pinned).unwrap_or_else(|| "?".into()),
                        found: key_id(&own_key).unwrap_or_else(|| "?".into()),
                    });
                }
                Some(pinned) => pinned.trim().to_owned(),
                None => own_key.trim().to_owned(),
            }
        }
    };
    let key = PublicKey::from_base64(&key_text)
        .map_err(|_| PackageError::Manifest(ManifestError::PublicKey(key_text.clone())))?;
    check_signature(
        &key,
        manifest_text.as_bytes(),
        &files.manifest_sig,
        &release.manifest.name,
    )?;
    check_signature(&key, &files.module, &files.module_sig, &release.module.name)?;
    if manifest.id != release.id {
        return Err(PackageError::IdMismatch {
            manifest: manifest.id,
            release: release.id.clone(),
        });
    }
    if manifest.version != release.version {
        return Err(PackageError::VersionMismatch {
            manifest: manifest.version,
            release: release.version.clone(),
        });
    }
    if files.module.len() > crate::runtime::MAX_MODULE {
        return Err(PackageError::TooLarge {
            name: release.module.name.clone(),
            size: files.module.len() as u64,
        });
    }
    if let Some(installed) = expect.installed_version
        && version_key(&release.version) <= version_key(installed)
    {
        return Err(PackageError::NotNewer {
            installed: installed.to_owned(),
            found: release.version.clone(),
        });
    }
    let sha256 = sha256_hex(&files.module);
    Ok(Verified {
        repo: repo.clone(),
        manifest,
        manifest_text,
        module: files.module,
        sha256,
        key: key_text,
        official: expect.official_key.is_some(),
    })
}

fn plugin_dir(plugins: &Path, id: &str) -> std::io::Result<PathBuf> {
    if !is_slug(id, 3, 40) {
        return Err(std::io::Error::other(format!("invalid plugin id {id:?}")));
    }
    Ok(plugins.join(id))
}

/// Remplace le dossier `<id>` par `staging` (renommages : jamais de plugin à moitié écrit).
fn swap_in(plugins: &Path, id: &str, staging: &Path) -> std::io::Result<()> {
    let current = plugins.join(id);
    let old = plugins.join(format!(".old-{id}"));
    if old.exists() {
        std::fs::remove_dir_all(&old)?;
    }
    if current.exists() {
        std::fs::rename(&current, &old)?;
    }
    std::fs::rename(staging, &current)?;
    if old.exists() {
        std::fs::remove_dir_all(&old)?;
    }
    Ok(())
}

fn fresh_staging(plugins: &Path, id: &str) -> std::io::Result<PathBuf> {
    let staging = plugins.join(format!(".incoming-{id}"));
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    Ok(staging)
}

/// Copie le manifeste et le module de `from` dans `to` (0600).
fn copy_plugin(from: &Path, to: &Path) -> std::io::Result<()> {
    for file in [MANIFEST_FILE, MODULE_FILE] {
        crate::files::write_private(&to.join(file), &std::fs::read(from.join(file))?)?;
    }
    Ok(())
}

fn is_complete(dir: &Path) -> bool {
    dir.join(MANIFEST_FILE).is_file() && dir.join(MODULE_FILE).is_file()
}

/// Installe un paquet vérifié dans `<plugins>/<id>/` ; la version en place, s'il y en a une,
/// est gardée dans `<id>/previous/`.
pub fn install(plugins: &Path, verified: &Verified) -> std::io::Result<PathBuf> {
    let id = &verified.manifest.id;
    let current = plugin_dir(plugins, id)?;
    let staging = fresh_staging(plugins, id)?;
    crate::files::write_private(
        &staging.join(MANIFEST_FILE),
        verified.manifest_text.as_bytes(),
    )?;
    crate::files::write_private(&staging.join(MODULE_FILE), &verified.module)?;
    if is_complete(&current) {
        copy_plugin(&current, &staging.join(PREVIOUS_DIR))?;
    }
    swap_in(plugins, id, &staging)?;
    Ok(current)
}

/// Une version précédente est-elle gardée ?
pub fn has_previous(plugin_dir: &Path) -> bool {
    is_complete(&plugin_dir.join(PREVIOUS_DIR))
}

/// Version gardée dans `previous/`, si elle est complète et lisible.
pub fn previous_version(plugin_dir: &Path) -> Option<String> {
    let previous = plugin_dir.join(PREVIOUS_DIR);
    if !is_complete(&previous) {
        return None;
    }
    let text = std::fs::read_to_string(previous.join(MANIFEST_FILE)).ok()?;
    Manifest::parse(&text).ok().map(|m| m.version)
}

/// Revient à la version précédente ; la version actuelle devient la précédente.
pub fn rollback(plugins: &Path, id: &str) -> std::io::Result<()> {
    let current = plugin_dir(plugins, id)?;
    let previous = current.join(PREVIOUS_DIR);
    if !is_complete(&previous) {
        return Err(std::io::Error::other("no previous version"));
    }
    let staging = fresh_staging(plugins, id)?;
    copy_plugin(&previous, &staging)?;
    copy_plugin(&current, &staging.join(PREVIOUS_DIR))?;
    swap_in(plugins, id, &staging)
}

/// Supprime le dossier du plugin (et ses dossiers de travail).
pub fn uninstall(plugins: &Path, id: &str) -> std::io::Result<()> {
    let current = plugin_dir(plugins, id)?;
    for dir in [
        current,
        plugins.join(format!(".incoming-{id}")),
        plugins.join(format!(".old-{id}")),
    ] {
        match std::fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}
