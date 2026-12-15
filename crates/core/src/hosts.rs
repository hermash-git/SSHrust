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
    /// Rebond (`ProxyJump`) : identifiant d'un AUTRE hôte enregistré, qui peut lui-même
    /// avoir un rebond (chaîne de rebonds, voir [`HostStore::jump_chain`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<u64>,
    /// `ProxyJump` lu dans `~/.ssh/config`, résolu par [`HostStore::import`] ; jamais écrit.
    #[serde(skip)]
    pub import_jump: Option<String>,
    /// Règles de surlignage propres à l'hôte (`[[hosts.highlight]]`), prioritaires sur
    /// les règles globales.
    #[serde(default, rename = "highlight", skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<HighlightRule>,
    /// Barre de boutons : snippets affichés sous le terminal, dans l’ordre (identifiants,
    /// pas de copie : modifier un snippet met ses boutons à jour). Au plus [`MAX_BUTTONS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<u64>,
    /// Journal de session pour cet hôte (en plus du réglage global « toutes les sessions »).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log: bool,
}

fn default_port() -> u16 {
    22
}

/// Nombre maximal de boutons dans la barre d’un hôte.
pub const MAX_BUTTONS: usize = 20;

/// Nombre maximal de rebonds avant la cible (garde-fou contre une chaîne absurde).
pub const MAX_JUMPS: usize = 8;

/// Chaîne de rebonds inutilisable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JumpError {
    #[error("the jump host of \"{host}\" no longer exists (host deleted): choose another one")]
    Missing { host: String },
    #[error("the jump hosts of \"{host}\" form a loop")]
    Loop { host: String },
    #[error("more than {MAX_JUMPS} jump hosts for \"{host}\"")]
    TooLong { host: String },
}

/// Résultat d'un import de `~/.ssh/config`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    /// Hôtes ajoutés dont le `ProxyJump` n'a pas été repris (forme `user@hôte:port`, liste
    /// de rebonds, hôte inconnu) : à régler à la main.
    pub unresolved_jumps: Vec<String>,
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

/// Commande enregistrée (snippet), envoyée telle quelle dans une ou plusieurs sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: u64,
    pub name: String,
    pub command: String,
    /// Appuyer sur Entrée après l'envoi (sinon la commande attend dans le shell).
    #[serde(default = "default_run")]
    pub run: bool,
}

fn default_run() -> bool {
    true
}

impl Snippet {
    /// Recherche simple (nom ou commande), casse ignorée.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.command.to_lowercase().contains(&query)
    }
}

/// Couleur d'une règle de surlignage : une couleur du thème (palette ANSI), pour rester
/// lisible en clair comme en sombre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HighlightColor {
    #[default]
    Red,
    Green,
    Yellow,
    Blue,
    Magenta,
    Cyan,
}

impl HighlightColor {
    pub const ALL: [Self; 6] = [
        Self::Red,
        Self::Green,
        Self::Yellow,
        Self::Blue,
        Self::Magenta,
        Self::Cyan,
    ];

    /// Indice dans les 16 couleurs ANSI (couleurs normales 1 à 6).
    pub fn ansi_index(self) -> usize {
        match self {
            Self::Red => 1,
            Self::Green => 2,
            Self::Yellow => 3,
            Self::Blue => 4,
            Self::Magenta => 5,
            Self::Cyan => 6,
        }
    }
}

/// Règle de surlignage : un mot cherché tel quel, ou une expression régulière. Seul
/// l'affichage change, jamais les octets reçus.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HighlightRule {
    pub pattern: String,
    /// Expression régulière (sinon mot littéral, limites de mot ajoutées).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub regex: bool,
    #[serde(default)]
    pub color: HighlightColor,
}

/// Erreurs de lecture ou d'écriture du fichier d'hôtes.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("cannot read or write {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("unreadable hosts file ({}): {source}", path.display())]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("cannot encode the hosts: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("unsupported hosts file format (version {0})")]
    UnsupportedVersion(u32),
}

#[derive(Serialize, Deserialize)]
struct HostFile {
    version: u32,
    #[serde(default)]
    hosts: Vec<Host>,
    /// `[[snippet]]` : commandes enregistrées (sans lien avec un hôte).
    #[serde(default, rename = "snippet", skip_serializing_if = "Vec::is_empty")]
    snippets: Vec<Snippet>,
}

/// Liste d'hôtes persistée dans un fichier TOML.
#[derive(Debug)]
pub struct HostStore {
    path: PathBuf,
    hosts: Vec<Host>,
    snippets: Vec<Snippet>,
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
                    snippets: Vec::new(),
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
            snippets: file.snippets,
        })
    }

    /// Écrit le fichier de façon atomique : fichier temporaire puis renommage, pour qu'une
    /// coupure n'en laisse jamais une version à moitié écrite.
    pub fn save(&self) -> Result<(), StoreError> {
        let text = toml::to_string_pretty(&HostFile {
            version: FORMAT_VERSION,
            hosts: self.hosts.clone(),
            snippets: self.snippets.clone(),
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

    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn snippet(&self, id: u64) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Ajoute (`id` 0 ou inconnu) ou remplace un snippet ; renvoie son identifiant.
    pub fn upsert_snippet(&mut self, mut snippet: Snippet) -> u64 {
        if let Some(existing) = self
            .snippets
            .iter_mut()
            .find(|s| s.id == snippet.id && snippet.id != 0)
        {
            *existing = snippet;
            return existing.id;
        }
        snippet.id = self.snippets.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        let id = snippet.id;
        self.snippets.push(snippet);
        id
    }

    /// Supprime un snippet et le retire des barres de boutons ; renvoie aussi le nombre
    /// d’hôtes dont la barre a changé.
    pub fn remove_snippet(&mut self, id: u64) -> Option<(Snippet, usize)> {
        let index = self.snippets.iter().position(|s| s.id == id)?;
        let mut hosts = 0;
        for host in &mut self.hosts {
            let before = host.buttons.len();
            host.buttons.retain(|&b| b != id);
            hosts += usize::from(host.buttons.len() != before);
        }
        Some((self.snippets.remove(index), hosts))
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

    /// Ajoute les hôtes dont le nom n'existe pas encore. Leur `ProxyJump` devient un rebond
    /// s'il nomme UN hôte connu (déjà enregistré ou importé) ; sinon il est signalé.
    pub fn import(&mut self, hosts: Vec<Host>) -> ImportReport {
        let mut report = ImportReport::default();
        let mut pending = Vec::new();
        for host in hosts {
            if !self.hosts.iter().any(|h| h.name == host.name) {
                let jump = host.import_jump.clone();
                let id = self.upsert(Host {
                    id: 0,
                    jump: None,
                    import_jump: None,
                    ..host
                });
                report.added += 1;
                if let Some(jump) = jump.filter(|j| !j.eq_ignore_ascii_case("none")) {
                    pending.push((id, jump));
                }
            }
        }
        for (id, jump) in pending {
            let found = self.hosts.iter().find(|h| h.name == jump).map(|h| h.id);
            match found.filter(|&jump_id| !self.would_loop(id, jump_id)) {
                Some(jump_id) => {
                    if let Some(host) = self.hosts.iter_mut().find(|h| h.id == id) {
                        host.jump = Some(jump_id);
                    }
                }
                None => report
                    .unresolved_jumps
                    .extend(self.get(id).map(|h| h.name.clone())),
            }
        }
        report
    }

    /// Rebonds à traverser pour joindre `id`, du premier (joint en direct) au dernier.
    /// Vide = connexion directe.
    pub fn jump_chain(&self, id: u64) -> Result<Vec<&Host>, JumpError> {
        let Some(target) = self.get(id) else {
            return Ok(Vec::new());
        };
        let mut chain = Vec::new();
        let mut seen = vec![id];
        let mut next = target.jump;
        while let Some(jump_id) = next {
            let named = || target.name.clone();
            let Some(jump) = self.get(jump_id) else {
                return Err(JumpError::Missing { host: named() });
            };
            if seen.contains(&jump_id) {
                return Err(JumpError::Loop { host: named() });
            }
            if chain.len() == MAX_JUMPS {
                return Err(JumpError::TooLong { host: named() });
            }
            seen.push(jump_id);
            chain.push(jump);
            next = jump.jump;
        }
        chain.reverse();
        Ok(chain)
    }

    /// Vrai si passer par `jump` pour joindre `host` créerait une boucle (`jump` est `host`
    /// ou passe lui-même par `host`). `host` = 0 pour un hôte pas encore enregistré.
    pub fn would_loop(&self, host: u64, jump: u64) -> bool {
        let mut next = Some(jump);
        let mut steps = 0;
        while let Some(id) = next {
            if id == host || steps > self.hosts.len() {
                return true;
            }
            next = self.get(id).and_then(|h| h.jump);
            steps += 1;
        }
        false
    }

    /// Hôtes qui passent par `id` comme rebond (à signaler avant de le supprimer).
    pub fn used_as_jump_by(&self, id: u64) -> Vec<&Host> {
        self.hosts.iter().filter(|h| h.jump == Some(id)).collect()
    }
}

/// Erreur de lecture de `~/.ssh/config`.
#[derive(Debug, thiserror::Error)]
#[error("cannot read {}: {source}", path.display())]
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
            jump: None,
            // ssh2-config découpe la liste « a,b » ; on la recolle pour la signaler telle quelle.
            import_jump: params.proxy_jump.as_ref().map(|jumps| jumps.join(",")),
            highlights: Vec::new(),
            buttons: Vec::new(),
            log: false,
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
            jump: None,
            highlights: Vec::new(),
            buttons: Vec::new(),
            log: false,
            import_jump: None,
        }
    }

    #[test]
    fn jump_chain_is_ordered_saved_and_checked() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let bastion = store.upsert(host("bastion"));
        let inner = store.upsert(Host {
            jump: Some(bastion),
            ..host("inner")
        });
        let target = store.upsert(Host {
            jump: Some(inner),
            ..host("db")
        });
        let names = |store: &HostStore, id| -> Vec<String> {
            let chain = store.jump_chain(id).unwrap();
            chain.iter().map(|h| h.name.clone()).collect()
        };
        // Du premier rebond (joint en direct) au dernier.
        assert_eq!(names(&store, target), ["bastion", "inner"]);
        assert!(store.jump_chain(bastion).unwrap().is_empty());
        store.save().unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("jump = 2"));
        let store = HostStore::load(&path).unwrap();
        assert_eq!(names(&store, target), ["bastion", "inner"]);

        // Boucles refusées à la saisie (would_loop) et à la connexion (jump_chain).
        assert!(
            store.would_loop(bastion, target),
            "bastion → db → inner → bastion"
        );
        assert!(store.would_loop(target, target));
        assert!(!store.would_loop(target, bastion));
        assert!(!store.would_loop(0, target), "nouvel hôte");
        let mut looped = HostStore::load(&path).unwrap();
        let mut b = looped.get(bastion).unwrap().clone();
        b.jump = Some(target);
        looped.upsert(b);
        assert_eq!(
            looped.jump_chain(target).unwrap_err(),
            JumpError::Loop { host: "db".into() }
        );

        // Rebond supprimé : erreur claire, jamais une connexion directe silencieuse.
        let mut store = store;
        assert_eq!(store.used_as_jump_by(inner).len(), 1);
        store.remove(inner);
        assert_eq!(
            store.jump_chain(target).unwrap_err(),
            JumpError::Missing { host: "db".into() }
        );
    }

    #[test]
    fn too_many_jumps_are_refused() {
        let mut store = HostStore::load(temp_dir().join("h.toml")).unwrap();
        let mut previous = None;
        for i in 0..=MAX_JUMPS + 1 {
            previous = Some(store.upsert(Host {
                jump: previous,
                ..host(&format!("h{i}"))
            }));
        }
        assert!(matches!(
            store.jump_chain(previous.unwrap()),
            Err(JumpError::TooLong { .. })
        ));
    }

    #[test]
    fn import_resolves_simple_proxy_jumps() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config");
        std::fs::write(
            &path,
            "Host bastion\n    HostName 203.0.113.1\n\
             Host db\n    HostName 10.0.0.5\n    ProxyJump bastion\n\
             Host chain\n    HostName 10.0.0.6\n    ProxyJump bastion,db\n\
             Host spec\n    HostName 10.0.0.7\n    ProxyJump admin@203.0.113.9:2200\n\
             Host direct\n    HostName 10.0.0.8\n    ProxyJump none\n\
             Host known\n    HostName 10.0.0.9\n    ProxyJump existing\n",
        )
        .unwrap();
        let mut store = HostStore::load(dir.join("h.toml")).unwrap();
        let existing = store.upsert(host("existing"));
        let hosts = import_ssh_config(&path, Path::new("/home/u"), "u").unwrap();
        let report = store.import(hosts);
        assert_eq!(report.added, 6);
        assert_eq!(report.unresolved_jumps, ["chain", "spec"]);
        let jump_of = |name: &str| {
            let h = store.hosts().iter().find(|h| h.name == name).unwrap();
            h.jump.and_then(|id| store.get(id)).map(|j| j.name.clone())
        };
        assert_eq!(jump_of("db").as_deref(), Some("bastion"));
        assert_eq!(jump_of("chain"), None);
        assert_eq!(jump_of("spec"), None);
        assert_eq!(jump_of("direct"), None);
        assert_eq!(jump_of("known").as_deref(), Some("existing"));
        assert_eq!(store.get(existing).unwrap().jump, None);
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
    fn snippets_are_saved_edited_and_removed() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let snippet = |name: &str, command: &str| Snippet {
            id: 0,
            name: name.into(),
            command: command.into(),
            run: true,
        };
        let disk = store.upsert_snippet(snippet("Disque", "df -h"));
        let logs = store.upsert_snippet(snippet("Journaux", "journalctl -fu app\nexit"));
        assert_eq!((disk, logs), (1, 2));
        let mut edited = store.snippet(disk).cloned().unwrap();
        edited.run = false;
        store.upsert_snippet(edited);
        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[snippet]]"), "{text}");

        let mut reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.snippets(), store.snippets());
        assert!(!reloaded.snippet(disk).unwrap().run);
        assert!(reloaded.snippet(logs).unwrap().matches("JOURNAL"));
        assert!(reloaded.snippet(logs).unwrap().matches("journalctl"));
        assert!(reloaded.remove_snippet(disk).is_some());
        assert_eq!(reloaded.snippets().len(), 1);
        // Un fichier sans snippet reste sans section « snippet ».
        let mut empty = HostStore::load(temp_dir().join("hosts.toml")).unwrap();
        empty.upsert(host("a"));
        empty.save().unwrap();
        assert!(
            !std::fs::read_to_string(empty.path())
                .unwrap()
                .contains("snippet")
        );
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
    fn highlight_rules_are_saved_with_their_host_and_old_files_still_open() {
        use crate::{HighlightColor, HighlightRule};
        let path = temp_dir().join("hosts.toml");
        // Fichier d'avant l'étape 18 (aucune règle) : il s'ouvre sans perte.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "version = 1\n[[hosts]]\nid = 1\nname = \"r1\"\naddress = \"10.0.0.1\"\n\
             user = \"admin\"\nauth = { method = \"password\" }\n",
        )
        .unwrap();
        let mut store = HostStore::load(&path).unwrap();
        let mut h = store.get(1).unwrap().clone();
        assert!(h.highlights.is_empty());
        h.highlights = vec![
            HighlightRule {
                pattern: "up".into(),
                regex: false,
                color: HighlightColor::Green,
            },
            HighlightRule {
                pattern: r"Gi\d+/\d+".into(),
                regex: true,
                color: HighlightColor::Cyan,
            },
        ];
        store.upsert(h.clone());
        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[hosts.highlight]]"), "{text}");
        assert!(text.contains("color = \"cyan\""), "{text}");
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(1).unwrap().highlights, h.highlights);
    }

    #[test]
    fn button_bars_are_saved_per_host_and_follow_snippet_deletion() {
        let snippet = |name: &str, command: &str| Snippet {
            id: 0,
            name: name.into(),
            command: command.into(),
            run: true,
        };
        let path = temp_dir().join("hosts.toml");
        // Fichier d’avant l’étape 19 : aucune barre, rien n’est perdu.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "version = 1\n[[hosts]]\nid = 1\nname = \"r1\"\naddress = \"10.0.0.1\"\n\
             user = \"admin\"\nauth = { method = \"password\" }\n",
        )
        .unwrap();
        let mut store = HostStore::load(&path).unwrap();
        assert!(store.get(1).unwrap().buttons.is_empty());
        let disk = store.upsert_snippet(snippet("Disque", "df -h"));
        let up = store.upsert_snippet(snippet("Uptime", "uptime"));
        let mut r1 = store.get(1).unwrap().clone();
        r1.buttons = vec![up, disk];
        store.upsert(r1);
        let mut r2 = host("r2");
        r2.buttons = vec![disk];
        let r2 = store.upsert(r2);
        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("buttons = ["), "{text}");

        let mut reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(1).unwrap().buttons, [up, disk]);
        assert_eq!(reloaded.get(r2).unwrap().buttons, [disk]);
        // Supprimer un snippet le retire de toutes les barres.
        let (removed, hosts) = reloaded.remove_snippet(disk).unwrap();
        assert_eq!((removed.name.as_str(), hosts), ("Disque", 2));
        assert_eq!(reloaded.get(1).unwrap().buttons, [up]);
        assert!(reloaded.get(r2).unwrap().buttons.is_empty());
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
        assert_eq!(store.import(vec![host("a"), host("b")]).added, 1);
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
