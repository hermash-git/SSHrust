//! Téléchargement d'un plugin publié sur GitHub (étape 27b), bloquant : appelé dans
//! `spawn_blocking`. Tout reste en mémoire ; la vérification est faite par
//! `sshrust_plugin::package`, rien n'est écrit sur le disque avant l'accord de l'utilisateur.

use std::io::Read;

use sshrust_plugin::official::{
    CATALOG_FILE, Catalog, Listing, MAX_LIST, OFFICIAL_FILE, OfficialList,
};
use sshrust_plugin::package::{self, Downloaded, Expect, PackageError, Repo, Verified};

use crate::t;

/// API de GitHub ; `SSHRUST_GITHUB_API` la remplace pour les essais (serveur local, `http`
/// permis seulement dans ce cas).
const GITHUB_API: &str = "https://api.github.com/";

/// Dépôt de la liste des plugins officiels.
pub const OFFICIAL_REPO: &str = "hermash-git/sshrust-plugins";

/// Clé minisign « plugins » (base64), distincte de celle de l’application : elle signe la
/// liste officielle et les releases des plugins officiels. Clé 53C54BDDA676E364, créée par
/// l’utilisateur avec minisign (`-G -W -E`) le 2026-12-23 : la clé secrète reste sur son poste
/// et dans les secrets GitHub des dépôts officiels.
pub const PLUGINS_PUBLIC_KEY: Option<&str> =
    Some("RWRk43am3UvFU75+romwhrBuJx4qjKIKUkRgpypVjJAaIlmNdBbRZ4aq");

/// Clé « plugins » utilisée. `SSHRUST_PLUGINS_KEY` la remplace SEULEMENT avec le serveur
/// d’essai (`SSHRUST_GITHUB_API`) : jamais face au vrai GitHub.
pub fn plugins_key() -> Option<String> {
    let (_, test_server) = api_base();
    if test_server
        && let Ok(key) = std::env::var("SSHRUST_PLUGINS_KEY")
        && !key.trim().is_empty()
    {
        return Some(key.trim().to_owned());
    }
    PLUGINS_PUBLIC_KEY.map(str::to_owned)
}

pub(crate) fn api_base() -> (String, bool) {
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
    let mut response = crate::update::api_get(url).map_err(|e| match e {
        crate::update::ApiError::NotFound => t!("update-http-status", code = 404),
        crate::update::ApiError::Other(e) => e,
    })?;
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

/// Liste officielle connue et clé « plugins », pour une recherche.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    pub list: Option<OfficialList>,
    pub key: Option<String>,
}

/// Cherche la dernière release de `repo`, télécharge le plugin et le vérifie. `pinned_key`
/// et `installed_version` : mise à jour d'un plugin déjà installé depuis ce dépôt.
pub fn fetch(
    repo: &Repo,
    pinned_key: Option<&str>,
    installed_version: Option<&str>,
    trust: &Trust,
) -> Result<Fetched, String> {
    let (base, test_server) = api_base();
    fetch_from(
        &base,
        test_server,
        repo,
        pinned_key,
        installed_version,
        trust,
    )
}

/// Comme [`fetch`], avec l’adresse de l’API donnée (`test_server` : `http` permis).
pub(crate) fn fetch_from(
    base: &str,
    test_server: bool,
    repo: &Repo,
    pinned_key: Option<&str>,
    installed_version: Option<&str>,
    trust: &Trust,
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
    // Liste officielle : identifiant réservé à un autre dépôt, version retirée, ou dépôt
    // officiel dont la release doit être signée par la clé « plugins ».
    let refuse = |e: PackageError| Err(crate::errors::plugin_package(&e));
    let mut official_key = None;
    if let Some(list) = &trust.list {
        match list.listing(&release.id, repo) {
            Listing::Reserved => {
                let official = list
                    .plugins
                    .iter()
                    .find(|p| p.id == release.id)
                    .map(|p| p.repo.clone())
                    .unwrap_or_default();
                return refuse(PackageError::Reserved {
                    id: release.id.clone(),
                    official,
                });
            }
            Listing::Official => official_key = trust.key.as_deref(),
            Listing::Community => {}
        }
        if list.is_revoked(&release.id, &release.version) {
            return refuse(PackageError::Revoked {
                id: release.id.clone(),
                version: release.version.clone(),
            });
        }
    }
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
            official_key,
        },
    ) {
        Ok(verified) => Ok(Fetched::New(Box::new(verified))),
        Err(package::PackageError::NotNewer { .. }) => Ok(Fetched::UpToDate),
        Err(e) => Err(crate::errors::plugin_package(&e)),
    }
}

/// Liste officielle téléchargée et vérifiée, avec son texte et sa signature (à garder).
#[derive(Debug, Clone)]
pub struct FetchedList {
    pub list: OfficialList,
    pub text: String,
    pub signature: String,
    /// Catalogue signé de la même release (noms, descriptions), avec son texte et sa signature.
    /// Absent ou invalide : la page montre l’id et le dépôt seulement.
    pub catalog: Option<(Catalog, String, String)>,
}

/// Dernière liste officielle (release de [`OFFICIAL_REPO`]), vérifiée avec `key`.
pub(crate) fn fetch_official_from(
    base: &str,
    test_server: bool,
    key: &str,
) -> Result<FetchedList, String> {
    let repo = Repo::parse(OFFICIAL_REPO).map_err(|e| crate::errors::plugin_package(&e))?;
    let url = format!("{base}{}", repo.latest_release_path());
    let json = text(
        get(&url, package::MAX_RELEASE_JSON, test_server)?,
        "release",
    )?;
    let (_, assets) =
        package::parse_assets(&json).map_err(|e| crate::errors::plugin_package(&e))?;
    let find = |name: &str| {
        assets
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| crate::errors::plugin_package(&PackageError::Missing(name.to_owned())))
    };
    let list_asset = find(OFFICIAL_FILE)?;
    let sig_asset = find(&format!("{OFFICIAL_FILE}.minisig"))?;
    let list_text = text(get(&list_asset.url, MAX_LIST, test_server)?, OFFICIAL_FILE)?;
    let signature = text(
        get(&sig_asset.url, package::MAX_SIGNATURE, test_server)?,
        &sig_asset.name,
    )?;
    let list = OfficialList::verify(&list_text, &signature, key)
        .map_err(|e| crate::errors::official(&e))?;
    let catalog = (|| {
        let text_asset = assets.iter().find(|a| a.name == CATALOG_FILE)?;
        let sig_name = format!("{CATALOG_FILE}.minisig");
        let sig_asset = assets.iter().find(|a| a.name == sig_name)?;
        let catalog_text = text(
            get(&text_asset.url, MAX_LIST, test_server).ok()?,
            CATALOG_FILE,
        )
        .ok()?;
        let catalog_sig = text(
            get(&sig_asset.url, package::MAX_SIGNATURE, test_server).ok()?,
            &sig_name,
        )
        .ok()?;
        let catalog = Catalog::verify(&catalog_text, &catalog_sig, key).ok()?;
        Some((catalog, catalog_text, catalog_sig))
    })();
    Ok(FetchedList {
        list,
        text: list_text,
        signature,
        catalog,
    })
}

/// Version de la dernière release d’un plugin (sans rien télécharger d’autre).
pub(crate) fn latest_version_from(
    base: &str,
    test_server: bool,
    repo: &Repo,
) -> Result<String, String> {
    let url = format!("{base}{}", repo.latest_release_path());
    let json = text(
        get(&url, package::MAX_RELEASE_JSON, test_server)?,
        "release",
    )?;
    package::parse_release(&json)
        .map(|r| r.version)
        .map_err(|e| crate::errors::plugin_package(&e))
}

/// Résultat d’une vérification des plugins (au démarrage, ou demandée).
#[derive(Debug, Clone, Default)]
pub struct Checked {
    /// Liste officielle (absente sans clé « plugins »).
    pub official: Option<Result<FetchedList, String>>,
    /// Dernière version publiée de chaque plugin installé depuis GitHub.
    pub latest: Vec<(String, Result<String, String>)>,
}

/// Liste officielle puis dernière version de chaque plugin `(id, dépôt)`.
pub fn check_all(key: Option<String>, installed: Vec<(String, Repo)>) -> Checked {
    let (base, test_server) = api_base();
    check_all_from(&base, test_server, key.as_deref(), &installed)
}

pub(crate) fn check_all_from(
    base: &str,
    test_server: bool,
    key: Option<&str>,
    installed: &[(String, Repo)],
) -> Checked {
    Checked {
        official: key.map(|key| fetch_official_from(base, test_server, key)),
        latest: installed
            .iter()
            .map(|(id, repo)| (id.clone(), latest_version_from(base, test_server, repo)))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_plugins_key_is_readable_and_not_the_app_key() {
        let key = PLUGINS_PUBLIC_KEY.expect("plugins key embedded");
        assert!(minisign_verify::PublicKey::from_base64(key).is_ok());
        assert_ne!(key, crate::update::PUBLIC_KEY);
    }

    /// Réseau : la vraie liste de `hermash-git/sshrust-plugins`, signée par la clé intégrée.
    #[test]
    #[ignore = "needs the network (GitHub)"]
    fn the_real_official_list_is_signed_by_the_embedded_key() {
        let fetched = fetch_official_from(
            "https://api.github.com/",
            false,
            PLUGINS_PUBLIC_KEY.unwrap(),
        )
        .expect("official list");
        println!(
            "official list #{}: {} plugin(s)",
            fetched.list.serial,
            fetched.list.plugins.len()
        );
        assert!(fetched.list.serial >= 1);
        // Depuis la liste n° 3, chaque plugin listé a son nom et sa description signés.
        if fetched.list.serial >= 3 {
            let (catalog, _, _) = fetched.catalog.expect("signed catalog");
            for official in &fetched.list.plugins {
                let entry = catalog.entry(&official.id).expect("catalog entry");
                println!(
                    "  {} : {}",
                    entry.name.get("fr"),
                    entry.description.get("fr")
                );
            }
        }
    }
}
