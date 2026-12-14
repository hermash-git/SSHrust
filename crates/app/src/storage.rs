//! Emplacements des fichiers et petites aides liées au temps.

use std::path::PathBuf;

use sshrust_core::KnownHosts;
use std::time::{SystemTime, UNIX_EPOCH};

/// Chemins utilisés par l'application.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `hosts.toml` (dossier de configuration de l'OS, ou `SSHRUST_HOSTS_FILE`).
    pub hosts_file: PathBuf,
    pub home: PathBuf,
    /// `~/.ssh/config` (ou `SSHRUST_SSH_CONFIG`), lu seulement à l'import.
    pub ssh_config: PathBuf,
    /// `known_hosts` de SSHRUST, à côté de `hosts.toml` (ou `SSHRUST_KNOWN_HOSTS`).
    pub known_hosts: PathBuf,
    /// `~/.ssh/known_hosts` d'OpenSSH (ou `SSHRUST_SSH_KNOWN_HOSTS`), LECTURE SEULE.
    pub ssh_known_hosts: PathBuf,
    /// Coffre chiffré `vault.age` (ou `SSHRUST_VAULT_FILE`).
    pub vault_file: PathBuf,
}

impl Paths {
    /// `~/.config/sshrust/hosts.toml` sous Linux, équivalents macOS/Windows via `directories`.
    /// `SSHRUST_HOSTS_FILE`, `SSHRUST_SSH_CONFIG`, `SSHRUST_KNOWN_HOSTS` et
    /// `SSHRUST_SSH_KNOWN_HOSTS` permettent d'utiliser d'autres fichiers (essais, tests
    /// manuels) sans toucher à la vraie configuration.
    /// Fichiers `known_hosts` consultés : celui de SSHRUST, puis celui d'OpenSSH en lecture.
    pub fn known_hosts(&self) -> KnownHosts {
        KnownHosts::new(&self.known_hosts, vec![self.ssh_known_hosts.clone()])
    }

    pub fn detect() -> Option<Self> {
        let base = directories::BaseDirs::new()?;
        let home = base.home_dir().to_owned();
        let config_dir = directories::ProjectDirs::from("", "", "sshrust")?
            .config_dir()
            .to_owned();
        let var =
            |name: &str, default: PathBuf| std::env::var_os(name).map_or(default, PathBuf::from);
        Some(Self {
            hosts_file: var("SSHRUST_HOSTS_FILE", config_dir.join("hosts.toml")),
            known_hosts: var("SSHRUST_KNOWN_HOSTS", config_dir.join("known_hosts")),
            vault_file: var("SSHRUST_VAULT_FILE", config_dir.join("vault.age")),
            ssh_known_hosts: var(
                "SSHRUST_SSH_KNOWN_HOSTS",
                home.join(".ssh").join("known_hosts"),
            ),
            ssh_config: std::env::var_os("SSHRUST_SSH_CONFIG")
                .map_or_else(|| home.join(".ssh").join("config"), PathBuf::from),
            home,
        })
    }
}

/// Utilisateur local, proposé par défaut dans le formulaire.
pub fn default_user() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "root".into())
}

/// Secondes depuis l'époque Unix.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// « à l'instant », « il y a 5 min », « il y a 3 h », « il y a 2 j ».
pub fn relative_time(now: u64, then: u64) -> String {
    let elapsed = now.saturating_sub(then);
    match elapsed {
        0..60 => crate::t!("time-just-now"),
        60..3600 => crate::t!("time-minutes-ago", n = elapsed / 60),
        3600..86_400 => crate::t!("time-hours-ago", n = elapsed / 3600),
        _ => crate::t!("time-days-ago", n = elapsed / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        assert_eq!(relative_time(100, 90), "à l'instant");
        assert_eq!(relative_time(1000, 700), "il y a 5 min");
        assert_eq!(relative_time(20_000, 9_000), "il y a 3 h");
        assert_eq!(relative_time(200_000, 0), "il y a 2 j");
        assert_eq!(relative_time(0, 50), "à l'instant", "horloge qui recule");
    }
}
