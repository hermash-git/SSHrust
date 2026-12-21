//! Téléchargement d'un plugin publié sur GitHub (étape 27b), bloquant : appelé dans
//! `spawn_blocking`. Tout reste en mémoire ; la vérification est faite par
//! `sshrust_plugin::package`, rien n'est écrit sur le disque avant l'accord de l'utilisateur.

use std::io::Read;

use sshrust_plugin::package::{self, Downloaded, Expect, Repo, Verified};

use crate::t;
use crate::update::{agent, http_error};

/// API de GitHub ; `SSHRUST_GITHUB_API` la remplace pour les essais (serveur local, `http`
/// permis seulement dans ce cas).
const GITHUB_API: &str = "https://api.github.com/";

fn api_base() -> (String, bool) {
    match std::env::var("SSHRUST_GITHUB_API") {
        Ok(base) if !base.is_empty() => {
            let base = if base.ends_with('/') {
                base
            } else {
                format!("{base}/")
            };
            (base, true)
        }
        _ => (GITHUB_API.to_owned(), false),
    }
}

fn get(url: &str, limit: u64, test_server: bool) -> Result<Vec<u8>, String> {
    if !test_server && !url.starts_with("https://") {
        return Err(t!("plugins-install-insecure", url = url));
    }
    let mut response = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(http_error)?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .reader()
        .read_to_end(&mut bytes)
        .map_err(|e| t!("update-download-interrupted", error = e.to_string()))?;
    Ok(bytes)
}

fn text(bytes: Vec<u8>, file: &str) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| {
        crate::errors::plugin_package(&package::PackageError::NotText(file.to_owned()))
    })
}

/// Résultat d’une recherche.
#[derive(Debug, Clone)]
pub enum Fetched {
    /// Paquet vérifié, à montrer à l’utilisateur avant l’installation.
    New(Box<Verified>),
    /// Mise à jour demandée, mais la release n’est pas plus récente.
    UpToDate,
}

/// Cherche la dernière release de `repo`, télécharge le plugin et le vérifie. `pinned_key`
/// et `installed_version` : mise à jour d'un plugin déjà installé depuis ce dépôt.
pub fn fetch(
    repo: &Repo,
    pinned_key: Option<&str>,
    installed_version: Option<&str>,
) -> Result<Fetched, String> {
    let (base, test_server) = api_base();
    fetch_from(&base, test_server, repo, pinned_key, installed_version)
}

/// Comme [`fetch`], avec l’adresse de l’API donnée (`test_server` : `http` permis).
pub(crate) fn fetch_from(
    base: &str,
    test_server: bool,
    repo: &Repo,
    pinned_key: Option<&str>,
    installed_version: Option<&str>,
) -> Result<Fetched, String> {
    let url = format!("{base}{}", repo.latest_release_path());
    let json = match get(&url, package::MAX_RELEASE_JSON, test_server) {
        Ok(json) => text(json, "release")?,
        Err(e) if e == t!("update-http-status", code = 404) => {
            return Err(t!("plugins-install-none", repo = repo.to_string()));
        }
        Err(e) => return Err(e),
    };
    let release = package::parse_release(&json).map_err(|e| crate::errors::plugin_package(&e))?;
    let manifest = get(&release.manifest.url, package::MAX_MANIFEST, test_server)?;
    let manifest_sig = text(
        get(
            &release.manifest_sig.url,
            package::MAX_SIGNATURE,
            test_server,
        )?,
        &release.manifest_sig.name,
    )?;
    let module_sig = text(
        get(&release.module_sig.url, package::MAX_SIGNATURE, test_server)?,
        &release.module_sig.name,
    )?;
    let module = get(
        &release.module.url,
        sshrust_plugin::runtime::MAX_MODULE as u64,
        test_server,
    )?;
    match package::verify(
        repo,
        &release,
        Downloaded {
            manifest,
            manifest_sig,
            module,
            module_sig,
        },
        Expect {
            pinned_key,
            installed_version,
        },
    ) {
        Ok(verified) => Ok(Fetched::New(Box::new(verified))),
        Err(package::PackageError::NotNewer { .. }) => Ok(Fetched::UpToDate),
        Err(e) => Err(crate::errors::plugin_package(&e)),
    }
}
