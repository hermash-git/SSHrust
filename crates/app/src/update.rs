//! Mises à jour : dernière version publiée sur GitHub, téléchargement du paquet de ce
//! système, signature minisign VÉRIFIÉE avant toute écriture sur le disque, installation.
//!
//! Tout ce module est bloquant (réseau, disque) : l'application l'appelle hors du fil de
//! l'interface (`spawn_blocking`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

use crate::t;

/// Version de cette application.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Dernière version publiée (l'API exclut les brouillons et les préversions).
const LATEST_URL: &str = "https://api.github.com/repos/hermash-git/SSHrust/releases/latest";

/// Clé publique minisign des paquets publiés. Seul un paquet signé par la clé privée
/// correspondante (secret du dépôt GitHub) est installé.
/// Clé du projet (identifiant A1801DA882CBF805), créée par l'utilisateur avec minisign 2.0.1
/// en Ed25519 (`-E`) : la clé privée ne quitte jamais son poste et le secret GitHub.
pub const PUBLIC_KEY: &str = "RWQF+MuCqB2AoepLchzZDtvgPotdVU23j16blG9DBiaMIAQRRyZCW+a+";

/// Une vérification automatique au plus par période.
pub const CHECK_EVERY: Duration = Duration::from_secs(24 * 3600);

/// Taille maximale d'un paquet et d'une signature (protège la mémoire).
const MAX_PACKAGE: u64 = 512 * 1024 * 1024;
const MAX_SIGNATURE: u64 = 4096;
const MAX_JSON: u64 = 1024 * 1024;

/// Version X.Y.Z (les préversions `-rc…` ne sont jamais proposées).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.').map(|p| p.parse::<u64>().ok());
        let version = Self(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    pub fn current() -> Self {
        Self::parse(CURRENT).unwrap_or(Self(0, 0, 0))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Forme du paquet, qui décide de la façon de l'installer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Linux, lancé depuis une AppImage : le fichier est remplacé.
    AppImage,
    /// Linux (paquet Debian) : installation par l'utilisateur (droits administrateur).
    Deb,
    /// Windows : l'installateur est lancé.
    WindowsInstaller,
    /// macOS : l'image disque est ouverte.
    Dmg,
}

/// Paquet de ce système dans une version publiée, avec sa signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub kind: Kind,
    pub name: String,
    pub url: String,
    pub signature_url: String,
    pub size: u64,
}

/// Version plus récente que celle-ci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Page de la version (notes).
    pub page: String,
    /// `None` : aucun paquet SIGNÉ pour ce système (voir la page).
    pub package: Option<Package>,
}

/// Système qui demande la mise à jour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Platform {
    pub os: &'static str,
    pub arch: &'static str,
    /// Lancé depuis une AppImage (variable `APPIMAGE` posée par son lanceur).
    pub appimage: bool,
}

impl Platform {
    pub fn current() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            appimage: appimage_path().is_some(),
        }
    }

    /// Forme de paquet attendue (et suffixe de son nom).
    fn wanted(self) -> Option<(Kind, &'static str)> {
        match self.os {
            "linux" if self.appimage => Some((Kind::AppImage, ".AppImage")),
            "linux" => Some((Kind::Deb, ".deb")),
            "windows" => Some((Kind::WindowsInstaller, "-setup.exe")),
            "macos" => Some((Kind::Dmg, ".dmg")),
            _ => None,
        }
    }

    /// Noms d'architecture utilisés par les paquets (`x86_64`, `amd64`, `x64`…).
    fn arch_names(self) -> &'static [&'static str] {
        match self.arch {
            "x86_64" => &["x86_64", "amd64", "x64"],
            "aarch64" => &["aarch64", "arm64"],
            _ => &[],
        }
    }
}

/// Chemin de l'AppImage en cours d'exécution, s'il y en a une.
fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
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

/// Lit la réponse de GitHub : `Some` seulement pour une version publiée PLUS RÉCENTE que
/// `current`, avec le paquet de `platform` s'il est signé.
pub fn parse_release(
    json: &str,
    current: Version,
    platform: Platform,
) -> Result<Option<Release>, String> {
    let release: GhRelease =
        serde_json::from_str(json).map_err(|e| t!("update-bad-json", error = e.to_string()))?;
    let Some(version) = Version::parse(&release.tag_name) else {
        return Ok(None);
    };
    if release.draft || release.prerelease || version <= current {
        return Ok(None);
    }
    let package = platform.wanted().and_then(|(kind, suffix)| {
        let arch = platform.arch_names();
        let asset = release
            .assets
            .iter()
            .find(|a| a.name.ends_with(suffix) && arch.iter().any(|name| a.name.contains(name)))?;
        let signature = format!("{}.minisig", asset.name);
        let signature = release.assets.iter().find(|a| a.name == signature)?;
        Some(Package {
            kind,
            name: asset.name.clone(),
            url: asset.browser_download_url.clone(),
            signature_url: signature.browser_download_url.clone(),
            size: asset.size,
        })
    });
    Ok(Some(Release {
        version,
        page: release.html_url,
        package,
    }))
}

pub(crate) fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(30 * 60)))
        .user_agent(format!("SSHRUST/{CURRENT}"))
        .build()
        .into()
}

pub(crate) fn http_error(error: ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(code) => t!("update-http-status", code = code),
        ureq::Error::BodyExceedsLimit(_) => t!("update-too-large"),
        other => t!("update-connection-failed", error = other.to_string()),
    }
}

/// Échec d'une demande à l'API de GitHub.
pub(crate) enum ApiError {
    NotFound,
    Other(String),
}

/// GET sur l'API de GitHub. Un refus pour quota dépassé (60 demandes par heure et par
/// adresse sans compte) dit dans combien de minutes réessayer, d'après `x-ratelimit-reset`.
pub(crate) fn api_get(url: &str) -> Result<ureq::http::Response<ureq::Body>, ApiError> {
    let response = agent()
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .config()
        .http_status_as_error(false)
        .build()
        .call()
        .map_err(|e| ApiError::Other(http_error(e)))?;
    let status = response.status().as_u16();
    if status < 400 {
        return Ok(response);
    }
    if status == 404 {
        return Err(ApiError::NotFound);
    }
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    if matches!(status, 403 | 429) && header("x-ratelimit-remaining").as_deref() == Some("0") {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let reset = header("x-ratelimit-reset").and_then(|v| v.parse::<u64>().ok());
        return Err(ApiError::Other(t!(
            "update-rate-limited",
            minutes = rate_limit_minutes(reset, now)
        )));
    }
    Err(ApiError::Other(t!("update-http-status", code = status)))
}

/// Minutes avant la réouverture du quota (au moins 1 ; 60 si GitHub ne dit rien).
fn rate_limit_minutes(reset: Option<u64>, now: u64) -> u64 {
    reset.map_or(60, |reset| reset.saturating_sub(now).div_ceil(60).max(1))
}

/// Demande à GitHub s'il existe une version plus récente.
pub fn check(platform: Platform) -> Result<Option<Release>, String> {
    check_from(Version::current(), platform)
}

fn check_from(current: Version, platform: Platform) -> Result<Option<Release>, String> {
    let mut response = match api_get(LATEST_URL) {
        Ok(response) => response,
        // Aucune version publiée : rien à proposer.
        Err(ApiError::NotFound) => return Ok(None),
        Err(ApiError::Other(e)) => return Err(e),
    };
    let json = response
        .body_mut()
        .with_config()
        .limit(MAX_JSON)
        .read_to_string()
        .map_err(http_error)?;
    parse_release(&json, current, platform)
}

/// Vérifie la signature minisign de `bytes`. Le commentaire de confiance (signé lui aussi)
/// doit nommer CE fichier : une ancienne version, même bien signée, ne peut pas être
/// présentée sous le nom d'une nouvelle.
pub fn verify(bytes: &[u8], signature: &str, file_name: &str, key: &str) -> Result<(), String> {
    let key = PublicKey::from_base64(key).map_err(|_| t!("update-bad-public-key"))?;
    let signature = Signature::decode(signature).map_err(|_| t!("update-unreadable-signature"))?;
    key.verify(bytes, &signature, false)
        .map_err(|_| t!("update-invalid-signature"))?;
    let named = signature
        .trusted_comment()
        .split_whitespace()
        .any(|part| part == format!("file:{file_name}"));
    if !named {
        return Err(t!("update-signature-other-file"));
    }
    Ok(())
}

/// Avancement d'un téléchargement (lu par l'interface).
#[derive(Debug, Default)]
pub struct Download {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

/// Télécharge le paquet et sa signature, puis vérifie la signature. Le paquet reste en
/// mémoire : rien n'est écrit sur le disque avant la vérification.
pub fn download(package: &Package, progress: &Arc<Download>) -> Result<Vec<u8>, String> {
    let agent = agent();
    let signature = agent
        .get(&package.signature_url)
        .call()
        .map_err(http_error)?
        .body_mut()
        .with_config()
        .limit(MAX_SIGNATURE)
        .read_to_string()
        .map_err(http_error)?;
    let mut response = agent.get(&package.url).call().map_err(http_error)?;
    let total = response
        .body()
        .content_length()
        .unwrap_or(package.size)
        .min(MAX_PACKAGE);
    progress.total.store(total, Ordering::Relaxed);
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_PACKAGE)
        .reader();
    let mut bytes = Vec::with_capacity(total as usize);
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|e| t!("update-download-interrupted", error = e.to_string()))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buffer[..n]);
        progress.done.store(bytes.len() as u64, Ordering::Relaxed);
    }
    verify(&bytes, &signature, &package.name, PUBLIC_KEY)?;
    Ok(bytes)
}

/// Résultat de l'installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// AppImage remplacée : relancer ce fichier pour utiliser la nouvelle version.
    Restart(PathBuf),
    /// Installateur Windows lancé : l'application doit se fermer.
    Launched,
    /// Image disque macOS ouverte : glisser l'application dans Applications.
    Opened(PathBuf),
    /// Paquet Debian enregistré : à installer avec la commande donnée.
    Saved { path: PathBuf, command: String },
}

/// Installe un paquet DÉJÀ VÉRIFIÉ par [`download`].
pub fn install(package: &Package, bytes: &[u8]) -> Result<Installed, String> {
    match package.kind {
        Kind::AppImage => {
            let target = appimage_path().ok_or_else(|| t!("update-no-appimage"))?;
            replace_file(&target, bytes)?;
            Ok(Installed::Restart(target))
        }
        Kind::WindowsInstaller => {
            let path = std::env::temp_dir().join(&package.name);
            write_new(&path, bytes)?;
            std::process::Command::new(&path)
                .spawn()
                .map_err(|e| t!("update-installer-failed", error = e.to_string()))?;
            Ok(Installed::Launched)
        }
        Kind::Dmg => {
            let path = downloads_dir().join(&package.name);
            write_new(&path, bytes)?;
            std::process::Command::new("open")
                .arg(&path)
                .spawn()
                .map_err(|e| t!("update-dmg-failed", error = e.to_string()))?;
            Ok(Installed::Opened(path))
        }
        Kind::Deb => {
            let path = downloads_dir().join(&package.name);
            write_new(&path, bytes)?;
            let command = format!("sudo apt install {}", shell_quote(&path));
            Ok(Installed::Saved { path, command })
        }
    }
}

fn downloads_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir)
}

/// Chemin entre apostrophes pour un shell POSIX.
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| {
        t!(
            "update-write-failed",
            file = path.display().to_string(),
            error = e.to_string()
        )
    })
}

/// Remplace `target` sans jamais le laisser à moitié écrit : fichier temporaire à côté,
/// exécutable, puis renommage (atomique sur un même disque).
fn replace_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let error = |e: std::io::Error| {
        t!(
            "update-replace-failed",
            file = target.display().to_string(),
            error = e.to_string()
        )
    };
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".update");
    let temp = target.with_file_name(name);
    let result = (|| {
        let mut file = std::fs::File::create(&temp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::rename(&temp, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_limit_says_when_to_try_again() {
        assert_eq!(rate_limit_minutes(Some(1_000 + 41 * 60), 1_000), 41);
        assert_eq!(rate_limit_minutes(Some(1_000 + 61), 1_000), 2);
        // Déjà passé, ou GitHub ne dit rien.
        assert_eq!(rate_limit_minutes(Some(900), 1_000), 1);
        assert_eq!(rate_limit_minutes(None, 1_000), 60);
    }

    /// Clé et signatures de test (paire jetable, voir `PUBLIC_KEY`).
    const KEY: &str = "RWT9ZZcJeb2GobDz6ha/0JoWSo9HfJaK8yF4RtozWy9/0vnxMuemM4Lb";
    const OTHER_KEY: &str = "RWR2k+mex1AkOHuEWgDOcfec+LGBO7z4sOuhDX27NQasgRoZGtKaUMIj";
    const DATA: &[u8] = b"contenu du paquet de test";
    const SIG: &str = "untrusted comment: signature from minisign secret key
RUT9ZZcJeb2GoXTeH2FAnH/6UHDrSeiHW5sk4C4Doqoc7WBIeuX0uBthEMrQDU9fPFHLQzVcljUP3D+XG+6IAfwgvl8GiK1CcgU=
trusted comment: timestamp:1765600000\tfile:sshrust_0.2.1_x86_64.AppImage\thashed
LHRqdVqPjN7BA7dISAjjLvrLPsYyYYtJ17K1GTF2LhMl9UGCu7EGkblt4rmtRVyKAO7GO659GKpVUi+u1zAYBw==
";
    const SIG_OLD_NAME: &str = "untrusted comment: signature from minisign secret key
RUT9ZZcJeb2GoXTeH2FAnH/6UHDrSeiHW5sk4C4Doqoc7WBIeuX0uBthEMrQDU9fPFHLQzVcljUP3D+XG+6IAfwgvl8GiK1CcgU=
trusted comment: timestamp:1765600000\tfile:sshrust_0.1.0_x86_64.AppImage\thashed
wSH4fBnA9Krne5KW+cj11zp7r4tSfvmfHnSeK5LssGwdRk5AF76AeNkVe5Zj52UayGQ5bY3SOQ0aOANKv93pCA==
";
    const NAME: &str = "sshrust_0.2.1_x86_64.AppImage";

    #[test]
    fn a_good_signature_is_accepted() {
        assert_eq!(verify(DATA, SIG, NAME, KEY), Ok(()));
    }

    #[test]
    fn anything_else_is_refused() {
        // Un seul octet modifié.
        let mut tampered = DATA.to_vec();
        tampered[0] ^= 1;
        assert!(verify(&tampered, SIG, NAME, KEY).is_err());
        // Signé par une autre clé.
        assert!(verify(DATA, SIG, NAME, OTHER_KEY).is_err());
        // Signature valide, mais pour un autre fichier (ancienne version rejouée).
        let err = verify(DATA, SIG_OLD_NAME, NAME, KEY).unwrap_err();
        assert!(err.contains("ne correspond pas"), "{err}");
        // Commentaire de confiance modifié : la signature globale ne tient plus.
        let forged = SIG_OLD_NAME.replace("sshrust_0.1.0", "sshrust_0.2.1");
        assert!(verify(DATA, &forged, NAME, KEY).is_err());
        // Signature illisible ou absente.
        assert!(verify(DATA, "pas une signature", NAME, KEY).is_err());
        assert!(verify(DATA, "", NAME, KEY).is_err());
    }

    #[test]
    fn the_embedded_key_is_readable() {
        assert!(PublicKey::from_base64(PUBLIC_KEY).is_ok());
        // La clé de test des vecteurs ci-dessous ne doit jamais être celle du projet.
        assert_ne!(PUBLIC_KEY, KEY);
    }

    #[test]
    fn versions_compare_and_reject_prereleases() {
        assert_eq!(Version::parse("v0.2.1"), Some(Version(0, 2, 1)));
        assert_eq!(Version::parse("1.10.0"), Some(Version(1, 10, 0)));
        assert!(Version::parse("1.10.0") > Version::parse("1.9.9"));
        assert_eq!(Version::parse("v0.3.0-rc1"), None);
        assert_eq!(Version::parse("0.3"), None);
        assert_eq!(Version::parse("0.3.0.1"), None);
        assert_eq!(Version::current().to_string(), CURRENT);
    }

    fn json(tag: &str, assets: &[&str]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|name| {
                format!(
                    r#"{{"name":"{name}","browser_download_url":"https://x/{name}","size":10}}"#
                )
            })
            .collect();
        format!(
            r#"{{"tag_name":"{tag}","html_url":"https://x/{tag}","draft":false,"prerelease":false,"assets":[{}]}}"#,
            assets.join(",")
        )
    }

    const ASSETS: &[&str] = &[
        "SSHRUST_0.2.1_aarch64.dmg",
        "SSHRUST_0.2.1_aarch64.dmg.minisig",
        "sshrust_0.2.1_amd64.deb",
        "sshrust_0.2.1_amd64.deb.minisig",
        "sshrust_0.2.1_x64-setup.exe",
        "sshrust_0.2.1_x64-setup.exe.minisig",
        "sshrust_0.2.1_x86_64.AppImage",
        "sshrust_0.2.1_x86_64.AppImage.minisig",
    ];

    fn platform(os: &'static str, arch: &'static str, appimage: bool) -> Platform {
        Platform { os, arch, appimage }
    }

    fn package(os: &'static str, arch: &'static str, appimage: bool) -> Option<Package> {
        let current = Version(0, 2, 0);
        parse_release(
            &json("v0.2.1", ASSETS),
            current,
            platform(os, arch, appimage),
        )
        .unwrap()
        .unwrap()
        .package
    }

    #[test]
    fn each_system_gets_its_own_signed_package() {
        let names = |p: Option<Package>| p.map(|p| (p.kind, p.name, p.signature_url));
        assert_eq!(
            names(package("linux", "x86_64", true)),
            Some((
                Kind::AppImage,
                "sshrust_0.2.1_x86_64.AppImage".into(),
                "https://x/sshrust_0.2.1_x86_64.AppImage.minisig".into()
            ))
        );
        assert_eq!(
            package("linux", "x86_64", false).map(|p| p.name),
            Some("sshrust_0.2.1_amd64.deb".into())
        );
        assert_eq!(
            package("windows", "x86_64", false).map(|p| p.kind),
            Some(Kind::WindowsInstaller)
        );
        assert_eq!(
            package("macos", "aarch64", false).map(|p| p.name),
            Some("SSHRUST_0.2.1_aarch64.dmg".into())
        );
        // Aucun paquet pour cette architecture (Linux ARM) : la version reste annoncée.
        assert_eq!(package("linux", "aarch64", true), None);
    }

    #[test]
    fn an_unsigned_package_is_never_offered() {
        let unsigned = json("v0.2.1", &["sshrust_0.2.1_x86_64.AppImage"]);
        let release = parse_release(
            &unsigned,
            Version(0, 2, 0),
            platform("linux", "x86_64", true),
        )
        .unwrap()
        .unwrap();
        assert_eq!(release.package, None);
        assert_eq!(release.page, "https://x/v0.2.1");
    }

    #[test]
    fn only_newer_published_versions_are_offered() {
        let at = |current| {
            parse_release(
                &json("v0.2.1", ASSETS),
                current,
                platform("linux", "x86_64", true),
            )
            .unwrap()
        };
        assert!(at(Version(0, 2, 0)).is_some());
        assert!(at(Version(0, 2, 1)).is_none());
        assert!(at(Version(0, 3, 0)).is_none());
        let pre = json("v0.3.0-rc1", ASSETS);
        assert_eq!(
            parse_release(&pre, Version(0, 2, 0), platform("linux", "x86_64", true)),
            Ok(None)
        );
        assert!(parse_release("{", Version(0, 2, 0), platform("linux", "x86_64", true)).is_err());
    }

    /// Interroge le vrai GitHub (réseau requis) : la v0.1.0 publiée n'a pas de signature,
    /// donc elle est annoncée sans paquet installable.
    #[test]
    #[ignore = "réseau : interroge api.github.com"]
    fn github_is_reachable_and_unsigned_packages_are_not_offered() {
        let release = check_from(Version(0, 0, 1), platform("linux", "x86_64", true))
            .expect("GitHub joignable")
            .expect("au moins une version publiée");
        assert!(release.version >= Version(0, 1, 0));
        eprintln!("{release:?}");
        if release.version == Version(0, 1, 0) {
            assert_eq!(release.package, None, "v0.1.0 sans signature");
        }
    }

    #[test]
    fn appimage_is_replaced_atomically_and_stays_executable() {
        let dir = std::env::temp_dir().join(format!("sshrust-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("SSHRUST.AppImage");
        std::fs::write(&target, b"ancienne").unwrap();
        replace_file(&target, b"nouvelle").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"nouvelle");
        assert!(!dir.join("SSHRUST.AppImage.update").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        assert_eq!(shell_quote(Path::new("/a b/c'd.deb")), r"'/a b/c'\''d.deb'");
        let _ = std::fs::remove_dir_all(dir);
    }
}
