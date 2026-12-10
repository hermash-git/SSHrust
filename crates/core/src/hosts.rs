//! Hôtes enregistrés et leur stockage TOML. Aucun secret n'est stocké ici.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{HostKeyPolicy, Target};

/// Version du format de `hosts.toml`.
pub const FORMAT_VERSION: u32 = 1;

/// Méthode d'authentification d'un hôte (le secret éventuel est demandé à la connexion).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "kebab-case")]
pub enum HostAuth {
    Password,
    Key { path: PathBuf },
    Agent,
}

/// Un hôte enregistré.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: u64,
    pub name: String,
    pub address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
    pub auth: HostAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// ANCIEN (étape 4) : empreinte approuvée avant l'arrivée de `known_hosts`. Elle n'est
    /// plus écrite ; à la première connexion qui correspond, la clé est ajoutée à
    /// `known_hosts` et ce champ est effacé (voir `docs/securite.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// Dernière connexion réussie (secondes depuis l'époque Unix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected: Option<u64>,
    /// Tunnels enregistrés pour cet hôte (`[[hosts.tunnel]]` dans le fichier ; aucun secret).
    #[serde(default, rename = "tunnel", skip_serializing_if = "Vec::is_empty")]
    pub tunnels: Vec<crate::TunnelSpec>,
}

fn default_port() -> u16 {
    22
}

impl Host {
    /// `utilisateur@adresse:port`
    pub fn label(&self) -> String {
        format!("{}@{}:{}", self.user, self.address, self.port)
    }

    /// Cible de connexion, avec la politique de vérification de la clé d'hôte.
    pub fn target(&self, host_key: HostKeyPolicy) -> Target {
        Target {
            host: self.address.clone(),
            port: self.port,
            user: self.user.clone(),
            host_key,
        }
    }

    /// Vrai si le nom ou l'adresse contient `query` (sans tenir compte de la casse).
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.address.to_lowercase().contains(&query)
    }
}

/// Erreurs de lecture ou d'écriture du fichier d'hôtes.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("impossible de lire ou d'écrire {} : {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("fichier d'hôtes illisible ({}) : {source}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("impossible d'encoder les hôtes : {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("format de fichier d'hôtes non pris en charge (version {0})")]
    UnsupportedVersion(u32),
}

#[derive(Serialize, Deserialize)]
struct HostFile {
    version: u32,
    #[serde(default)]
    hosts: Vec<Host>,
}

/// Liste d'hôtes persistée dans un fichier TOML.
#[derive(Debug)]
pub struct HostStore {
    path: PathBuf,
    hosts: Vec<Host>,
}

impl HostStore {
    /// Charge le fichier ; un fichier absent donne une liste vide. Un fichier illisible est
    /// une erreur (on ne l'écrase jamais, pour ne pas perdre de données).
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path,
                    hosts: Vec::new(),
                });
            }
            Err(source) => return Err(StoreError::Io { path, source }),
        };
        let file: HostFile = match toml::from_str(&text) {
            Ok(file) => file,
            Err(source) => return Err(StoreError::Parse { path, source }),
        };
        if file.version != FORMAT_VERSION {
            return Err(StoreError::UnsupportedVersion(file.version));
        }
        Ok(Self {
            path,
            hosts: file.hosts,
        })
    }

    /// Écrit le fichier de façon atomique : fichier temporaire puis renommage, pour qu'une
    /// coupure n'en laisse jamais une version à moitié écrite.
    pub fn save(&self) -> Result<(), StoreError> {
        let text = toml::to_string_pretty(&HostFile {
            version: FORMAT_VERSION,
            hosts: self.hosts.clone(),
        })?;
        let io = |source| StoreError::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = self.path.with_extension("toml.tmp");
        let mut file = open_private(&tmp).map_err(io)?;
        file.write_all(text.as_bytes()).map_err(io)?;
        file.sync_all().map_err(io)?;
        std::fs::rename(&tmp, &self.path).map_err(io)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    pub fn get(&self, id: u64) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    fn next_id(&self) -> u64 {
        self.hosts.iter().map(|h| h.id).max().unwrap_or(0) + 1
    }

    /// Ajoute (si `host.id == 0` ou inconnu) ou remplace un hôte ; renvoie son identifiant.
    pub fn upsert(&mut self, mut host: Host) -> u64 {
        if let Some(existing) = self
            .hosts
            .iter_mut()
            .find(|h| h.id == host.id && host.id != 0)
        {
            *existing = host;
            return existing.id;
        }
        host.id = self.next_id();
        let id = host.id;
        self.hosts.push(host);
        id
    }

    pub fn remove(&mut self, id: u64) -> Option<Host> {
        let index = self.hosts.iter().position(|h| h.id == id)?;
        Some(self.hosts.remove(index))
    }

    /// Copie un hôte sous le nom « … (copie) » ; renvoie l'identifiant de la copie.
    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        let mut copy = self.get(id)?.clone();
        copy.id = 0;
        copy.name = format!("{} (copie)", copy.name);
        copy.last_connected = None;
        Some(self.upsert(copy))
    }

    /// Note une connexion réussie.
    pub fn touch(&mut self, id: u64, now: u64) {
        if let Some(host) = self.hosts.iter_mut().find(|h| h.id == id) {
            host.last_connected = Some(now);
        }
    }

    /// Ajoute les hôtes dont le nom n'existe pas encore ; renvoie le nombre d'ajouts.
    pub fn import(&mut self, hosts: Vec<Host>) -> usize {
        let mut added = 0;
        for host in hosts {
            if !self.hosts.iter().any(|h| h.name == host.name) {
                self.upsert(Host { id: 0, ..host });
                added += 1;
            }
        }
        added
    }
}

/// Erreur de lecture de `~/.ssh/config`.
#[derive(Debug, thiserror::Error)]
#[error("lecture de {} impossible : {source}", path.display())]
pub struct ImportError {
    pub path: PathBuf,
    #[source]
    pub source: ssh2_config::SshParserError,
}

/// Lit un fichier au format `~/.ssh/config` (sans jamais le modifier) et en tire des hôtes.
///
/// Seuls les blocs `Host` nommés sans joker (`*`, `?`) ni négation deviennent des hôtes ;
/// leurs paramètres sont résolus comme le ferait `ssh` (première valeur trouvée).
/// `home` sert à développer `~`, `default_user` remplace un `User` absent.
pub fn import_ssh_config(
    path: &Path,
    home: &Path,
    default_user: &str,
) -> Result<Vec<Host>, ImportError> {
    use ssh2_config::{ParseRule, SshConfig};

    let error = |source| ImportError {
        path: path.to_owned(),
        source,
    };
    let file = std::fs::File::open(path).map_err(|e| error(ssh2_config::SshParserError::Io(e)))?;
    let config = SshConfig::default()
        .home_dir(home)
        .parse(
            &mut std::io::BufReader::new(file),
            ParseRule::ALLOW_UNKNOWN_FIELDS | ParseRule::ALLOW_UNSUPPORTED_FIELDS,
        )
        .map_err(error)?;

    let mut hosts: Vec<Host> = Vec::new();
    let aliases = config
        .get_hosts()
        .iter()
        .flat_map(|h| h.pattern.iter())
        .filter(|clause| !clause.negated && !clause.pattern.contains(['*', '?']))
        .map(|clause| clause.pattern.clone());
    for alias in aliases {
        if hosts.iter().any(|h| h.name == alias) {
            continue;
        }
        let params = config.query(&alias);
        let auth = match params
            .identity_file
            .as_ref()
            .and_then(|files| files.first())
        {
            Some(path) => HostAuth::Key { path: path.clone() },
            None => HostAuth::Password,
        };
        hosts.push(Host {
            id: 0,
            address: params.host_name.clone().unwrap_or_else(|| alias.clone()),
            port: params.port.unwrap_or(22),
            user: params
                .user
                .clone()
                .unwrap_or_else(|| default_user.to_owned()),
            auth,
            group: Some("~/.ssh/config".into()),
            tags: Vec::new(),
            fingerprint: None,
            last_connected: None,
            tunnels: Vec::new(),
            name: alias,
        });
    }
    Ok(hosts)
}

/// Fichier lisible par son seul propriétaire sous Unix (il ne contient pas de secret, mais
/// la liste des serveurs n'a pas à être publique).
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
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Dossier temporaire unique (sans dépendance supplémentaire).
    pub(crate) fn temp_dir() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sshrust-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    pub(crate) fn host(name: &str) -> Host {
        Host {
            id: 0,
            name: name.into(),
            address: "127.0.0.1".into(),
            port: 2222,
            user: "test".into(),
            auth: HostAuth::Password,
            group: Some("Docker".into()),
            tags: vec!["test".into()],
            fingerprint: Some("SHA256:abc".into()),
            last_connected: None,
            tunnels: Vec::new(),
        }
    }

    #[test]
    fn missing_file_is_empty_store() {
        let store = HostStore::load(temp_dir().join("hosts.toml")).unwrap();
        assert!(store.hosts().is_empty());
    }

    #[test]
    fn save_and_reload_round_trip() {
        let path = temp_dir().join("sub/hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let a = store.upsert(host("a"));
        let mut key_host = host("b");
        key_host.auth = HostAuth::Key {
            path: "/home/u/.ssh/id_ed25519".into(),
        };
        key_host.fingerprint = None;
        let b = store.upsert(key_host);
        store.touch(a, 1_700_000_000);
        store.save().unwrap();
        assert!(!path.with_extension("toml.tmp").exists());

        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.hosts(), store.hosts());
        assert_eq!((a, b), (1, 2));
        assert_eq!(reloaded.get(a).unwrap().last_connected, Some(1_700_000_000));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn file_format_is_readable_toml() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        store.upsert(host("docker"));
        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("version = 1"), "{text}");
        assert!(text.contains("name = \"docker\""), "{text}");
        assert!(text.contains("method = \"password\""), "{text}");
    }

    #[test]
    fn tunnels_are_saved_with_their_host() {
        use crate::{TunnelKind, TunnelSpec};
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let mut h = host("docker");
        h.tunnels = vec![
            TunnelSpec::new(TunnelKind::Local, 8080, "db", 5432),
            TunnelSpec {
                bind_address: "0.0.0.0".into(),
                ..TunnelSpec::new(TunnelKind::Remote, 9000, "localhost", 3000)
            },
        ];
        let id = store.upsert(h.clone());
        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[hosts.tunnel]]"), "{text}");
        assert!(text.contains("kind = \"remote\""), "{text}");
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(id).unwrap().tunnels, h.tunnels);
    }

    #[test]
    fn corrupted_file_is_an_error_and_is_kept() {
        let path = temp_dir().join("hosts.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "version = 1\n[[hosts]]\nname = ").unwrap();
        assert!(matches!(
            HostStore::load(&path),
            Err(StoreError::Parse { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "version = 1\n[[hosts]]\nname = "
        );
        std::fs::write(&path, "version = 99\n").unwrap();
        assert!(matches!(
            HostStore::load(&path),
            Err(StoreError::UnsupportedVersion(99))
        ));
    }

    #[test]
    fn upsert_remove_duplicate() {
        let mut store = HostStore::load(temp_dir().join("h.toml")).unwrap();
        let id = store.upsert(host("a"));
        let mut edited = store.get(id).unwrap().clone();
        edited.name = "renamed".into();
        assert_eq!(store.upsert(edited), id);
        assert_eq!(store.hosts().len(), 1);
        let copy = store.duplicate(id).unwrap();
        assert_eq!(store.get(copy).unwrap().name, "renamed (copie)");
        assert_eq!(store.remove(id).unwrap().name, "renamed");
        assert_eq!(store.hosts().len(), 1);
        // Les identifiants ne sont pas réutilisés tant qu'un plus grand existe.
        assert_eq!(store.upsert(host("c")), 3);
    }

    #[test]
    fn import_skips_existing_names() {
        let mut store = HostStore::load(temp_dir().join("h.toml")).unwrap();
        store.upsert(host("a"));
        assert_eq!(store.import(vec![host("a"), host("b")]), 1);
        assert_eq!(store.hosts().len(), 2);
    }

    #[test]
    fn imports_named_hosts_from_ssh_config() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config");
        std::fs::write(
            &path,
            "# commentaire\n\
             Host web prod-*\n    HostName web.example.com\n    Port 2200\n    IdentityFile ~/.ssh/id_web\n\
             Host db\n    HostName 10.0.0.5\n    User admin\n    ForwardAgent yes\n\
             Host !bad *.internal\n    Port 1\n\
             Host *\n    User defaultuser\n    ServerAliveInterval 30\n",
        )
        .unwrap();
        let hosts = import_ssh_config(&path, Path::new("/home/u"), "fallback").unwrap();
        let names: Vec<_> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["web", "db"]);

        let web = &hosts[0];
        assert_eq!((web.address.as_str(), web.port), ("web.example.com", 2200));
        assert_eq!(web.user, "defaultuser");
        assert_eq!(
            web.auth,
            HostAuth::Key {
                path: "/home/u/.ssh/id_web".into()
            }
        );
        assert_eq!(web.fingerprint, None, "l'empreinte reste à approuver");

        let db = &hosts[1];
        assert_eq!(
            (db.address.as_str(), db.port, db.user.as_str()),
            ("10.0.0.5", 22, "admin")
        );
        assert_eq!(db.auth, HostAuth::Password);
    }

    #[test]
    fn example_ssh_config_imports_two_hosts() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docker/ssh_config.example");
        let hosts = import_ssh_config(&path, Path::new("/home/u"), "u").unwrap();
        let names: Vec<_> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["sshrust-docker", "sshrust-docker-key"]);
        assert_eq!(hosts[0].label(), "test@127.0.0.1:2222");
        assert_eq!(
            hosts[1].auth,
            HostAuth::Key {
                path: "docker/test_key".into()
            }
        );
    }

    #[test]
    fn missing_ssh_config_is_an_error() {
        let err = import_ssh_config(&temp_dir().join("absent"), Path::new("/home/u"), "u");
        assert!(err.is_err());
    }

    #[test]
    fn search_and_target() {
        let h = host("Prod Web");
        assert!(h.matches("prod") && h.matches("127.0") && h.matches(" "));
        assert!(!h.matches("staging"));
        assert_eq!(h.label(), "test@127.0.0.1:2222");
        let policy = HostKeyPolicy::Fingerprint("SHA256:abc".into());
        let target = h.target(policy.clone());
        assert_eq!((target.host.as_str(), target.port), ("127.0.0.1", 2222));
        assert_eq!(target.host_key, policy);
    }
}
