//! Hôtes enregistrés et leur stockage TOML. Aucun secret n'est stocké ici.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{HostKeyPolicy, Target};

/// Version du format de `hosts.toml`.
pub const FORMAT_VERSION: u32 = 1;

/// Nouveaux identifiants : tirés au hasard, pour que deux machines ne donnent jamais le même
/// et qu'un élément créé ne reprenne pas celui d'un élément supprimé (secret du trousseau,
/// accès Docker d'un plugin). Au-dessus de 2^32, ils ne croisent pas ceux d'avant l'étape 37
/// (1, 2, 3…) ; sous 2^53, ils restent exacts dans tout lecteur JSON.
const NEW_IDS: std::ops::Range<u64> = (1 << 32)..(1 << 53);

fn new_id(taken: impl Fn(u64) -> bool) -> u64 {
    loop {
        let id = rand::random_range(NEW_IDS);
        if !taken(id) {
            return id;
        }
    }
}

/// Méthode d'authentification d'un hôte (le secret éventuel est demandé à la connexion).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "kebab-case")]
pub enum HostAuth {
    Password,
    Key {
        path: PathBuf,
    },
    Agent,
    /// Méthode du dossier le plus proche qui en définit une (mot de passe sinon). N'apparaît
    /// que dans l'hôte enregistré : [`HostStore::get`] renvoie toujours la méthode résolue.
    Inherit,
}

/// Un hôte enregistré.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Host {
    pub id: u64,
    pub name: String,
    pub address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Vide = utilisateur hérité du dossier (voir [`Folder`]).
    #[serde(default)]
    pub user: String,
    pub auth: HostAuth,
    /// Dossier : chemin « Client/Site/Équipement » (voir [`normalize_folder`]). Un ancien
    /// groupe à un niveau est un dossier de premier niveau.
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
    /// Couleur de repère (onglet, carte), par exemple rouge pour la production.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<HighlightColor>,
    /// Actions à la connexion (`[[hosts.action]]`), dans l'ordre. Vide = celles du dossier.
    #[serde(default, rename = "action", skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<LogonAction>,
    /// Mots de passe tapés à la demande dans la session (`[[hosts.password]]`, étape 25).
    /// Vide = ceux du dossier.
    #[serde(default, rename = "password", skip_serializing_if = "Vec::is_empty")]
    pub passwords: Vec<SessionPassword>,
    /// Transport (étape 24) : SSH par défaut, absent du fichier dans ce cas.
    #[serde(default, skip_serializing_if = "Protocol::is_ssh")]
    pub protocol: Protocol,
    /// Réglages de la ligne d'un hôte série (`[hosts.serial]`) ; l'adresse est alors le nom
    /// du port (`/dev/ttyUSB0`, `COM3`). Absent = 9600 8N1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serial: Option<crate::serial::SerialSettings>,
}

/// Transport d'un hôte. Telnet n'est PAS chiffré : ni clé d'hôte, ni authentification SSH,
/// ni SFTP, tunnels ou rebonds ; l'identifiant se tape dans le terminal (ou par une action
/// à la connexion, dont le secret est alors demandé à chaque fois, jamais enregistré).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    Ssh,
    Telnet,
    /// Port série local (console d'un équipement) : rien ne passe par le réseau.
    Serial,
}

impl Protocol {
    pub fn is_ssh(&self) -> bool {
        *self == Self::Ssh
    }

    /// Port par défaut proposé dans le formulaire (aucun pour le série : l'adresse est le
    /// nom du port).
    pub fn default_port(self) -> u16 {
        match self {
            Self::Ssh => 22,
            Self::Telnet => crate::telnet::DEFAULT_PORT,
            Self::Serial => 0,
        }
    }
}

/// Réglages d'un dossier, hérités par ses hôtes et ses sous-dossiers (`[[folder]]`). Un
/// champ vide n'impose rien : la valeur vient du dossier parent. Aucun secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    /// Chemin normalisé (voir [`normalize_folder`]).
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<HostAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<u64>,
    /// Journal pour tous les hôtes du dossier.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub log: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<HighlightColor>,
    /// Barre de boutons des hôtes qui n'en ont pas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<u64>,
    /// Règles de surlignage, après celles de l'hôte et avant les règles globales.
    #[serde(default, rename = "highlight", skip_serializing_if = "Vec::is_empty")]
    pub highlights: Vec<HighlightRule>,
    /// Actions à la connexion des hôtes qui n'en ont pas.
    #[serde(default, rename = "action", skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<LogonAction>,
    /// Mots de passe à la demande des hôtes qui n'en ont pas.
    #[serde(default, rename = "password", skip_serializing_if = "Vec::is_empty")]
    pub passwords: Vec<SessionPassword>,
}

impl Folder {
    /// Aucun réglage : l'entrée n'a pas besoin d'être enregistrée.
    pub fn is_empty(&self) -> bool {
        *self
            == Self {
                path: self.path.clone(),
                ..Self::default()
            }
    }
}

/// Dossier des hôtes importés de `~/.ssh/config`.
pub const IMPORT_FOLDER: &str = "SSH config";

/// Ancien nom de ce dossier (avant l'étape 22), qui serait lu comme trois niveaux.
const LEGACY_IMPORT_GROUP: &str = "~/.ssh/config";

/// Séparateur des niveaux d'un chemin de dossier.
pub const FOLDER_SEPARATOR: char = '/';

/// « Client / Site/ » → `Some("Client/Site")` (niveaux sans espaces autour, niveaux vides
/// retirés) ; `None` si rien ne reste.
pub fn normalize_folder(path: &str) -> Option<String> {
    let parts: Vec<&str> = path
        .split(FOLDER_SEPARATOR)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// « A/B/C » → `["A/B/C", "A/B", "A"]` : du dossier lui-même au premier niveau.
pub fn folder_ancestors(path: &str) -> Vec<String> {
    let Some(path) = normalize_folder(path) else {
        return Vec::new();
    };
    let mut chain = vec![path.clone()];
    let mut rest = path.as_str();
    while let Some((parent, _)) = rest.rsplit_once(FOLDER_SEPARATOR) {
        chain.push(parent.to_owned());
        rest = parent;
    }
    chain
}

fn default_port() -> u16 {
    22
}

/// Nombre maximal de boutons dans la barre d’un hôte.
pub const MAX_BUTTONS: usize = 20;

/// Nombre maximal d'actions à la connexion d'un hôte ou d'un dossier.
pub const MAX_ACTIONS: usize = 16;

/// Délai d'attente d'une action : par défaut et maximum (secondes).
pub const DEFAULT_ACTION_TIMEOUT: u32 = 10;
pub const MAX_ACTION_TIMEOUT: u32 = 120;

/// Action à la connexion (étape 23) : attendre un texte affiché par le serveur, puis envoyer
/// une commande (suivie d'Entrée) ou un secret du trousseau. Aucun secret ici : `secret`
/// dit seulement qu'il faut prendre celui enregistré sous `id` dans le trousseau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogonAction {
    /// Identifiant unique dans `hosts.toml` (clé du secret dans le trousseau), donné à
    /// l'enregistrement ; 0 = nouvelle action.
    #[serde(default)]
    pub id: u64,
    /// Texte attendu (mot littéral, casse comprise, ou expression régulière).
    pub expect: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub regex: bool,
    /// Commande envoyée (Entrée ajoutée) ; ignorée si `secret`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub send: String,
    /// Envoyer le secret du trousseau enregistré pour cette action.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// Délai maximal d'attente du texte, en secondes (1 à [`MAX_ACTION_TIMEOUT`]).
    #[serde(default = "default_action_timeout", rename = "timeout")]
    pub timeout_secs: u32,
}

fn default_action_timeout() -> u32 {
    DEFAULT_ACTION_TIMEOUT
}

impl LogonAction {
    /// Délai borné (un fichier modifié à la main ne peut imposer ni 0 ni une heure).
    pub fn timeout(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.timeout_secs.clamp(1, MAX_ACTION_TIMEOUT)))
    }
}

/// Nombre maximal de mots de passe à la demande d'un hôte ou d'un dossier.
pub const MAX_PASSWORDS: usize = 8;

/// Mot de passe utilisé DANS une session (`sudo`, `su`, `enable`…), tapé à la demande
/// (étape 25). Aucun secret ici : il est dans le trousseau sous `id` (même suite
/// d'identifiants que les actions à la connexion), ou demandé au moment de l'envoi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPassword {
    /// Identifiant unique dans `hosts.toml` (clé du secret dans le trousseau) ; 0 = nouveau.
    #[serde(default)]
    pub id: u64,
    /// Nom affiché : « sudo », « enable »…
    pub name: String,
    /// Texte de l'invite qui appelle CE mot de passe (facultatif, littéral) ; sinon les
    /// invites habituelles (`[sudo] password for …:`, `Password:`) le proposent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// Appuyer sur Entrée après le mot de passe.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub enter: bool,
}

fn yes() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // signature imposée par serde
fn is_yes(value: &bool) -> bool {
    *value
}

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
        match self.protocol {
            Protocol::Ssh => format!("{}@{}:{}", self.user, self.address, self.port),
            // Telnet : l'identifiant se tape dans le terminal.
            Protocol::Telnet => format!("telnet://{}:{}", self.address, self.port),
            // Série : le nom du port ; les réglages de la ligne sont dans la pastille.
            Protocol::Serial => self.address.clone(),
        }
    }

    /// Réglages de la ligne série (9600 8N1 s'ils ne sont pas enregistrés).
    pub fn serial_settings(&self) -> crate::serial::SerialSettings {
        self.serial.unwrap_or_default()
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
    /// `[[folder]]` : réglages hérités par les hôtes des dossiers (étape 22).
    #[serde(default, rename = "folder", skip_serializing_if = "Vec::is_empty")]
    folders: Vec<Folder>,
}

/// Liste d'hôtes persistée dans un fichier TOML.
///
/// Deux vues des hôtes : `raw`, tels qu'enregistrés (valeurs propres, champs hérités vides),
/// et `hosts`, résolus avec les réglages de leurs dossiers, recalculés après chaque
/// changement. [`hosts`](Self::hosts) et [`get`](Self::get) donnent les hôtes résolus (ceux
/// qu'on utilise pour se connecter) ; [`raw`](Self::raw) sert au formulaire d'édition.
#[derive(Debug)]
pub struct HostStore {
    path: PathBuf,
    raw: Vec<Host>,
    hosts: Vec<Host>,
    snippets: Vec<Snippet>,
    folders: Vec<Folder>,
}

impl HostStore {
    /// Charge le fichier ; un fichier absent donne une liste vide. Un fichier illisible est
    /// une erreur (on ne l'écrase jamais, pour ne pas perdre de données).
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let path = path.into();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::empty(path));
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
        let mut raw = file.hosts;
        for host in &mut raw {
            if host.group.as_deref() == Some(LEGACY_IMPORT_GROUP) {
                host.group = Some(IMPORT_FOLDER.into());
            }
        }
        let mut store = Self {
            path,
            raw,
            hosts: Vec::new(),
            snippets: file.snippets,
            folders: file.folders,
        };
        store.resolve();
        Ok(store)
    }

    fn empty(path: PathBuf) -> Self {
        Self {
            path,
            raw: Vec::new(),
            hosts: Vec::new(),
            snippets: Vec::new(),
            folders: Vec::new(),
        }
    }

    /// Écrit le fichier de façon atomique : fichier temporaire puis renommage, pour qu'une
    /// coupure n'en laisse jamais une version à moitié écrite. Les hôtes sont écrits tels
    /// qu'enregistrés (les valeurs héritées restent dans les dossiers).
    pub fn save(&self) -> Result<(), StoreError> {
        let text = toml::to_string_pretty(&HostFile {
            version: FORMAT_VERSION,
            hosts: self.raw.clone(),
            snippets: self.snippets.clone(),
            folders: self.folders.clone(),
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

    /// Hôtes résolus (réglages des dossiers appliqués).
    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    /// Hôte résolu (réglages des dossiers appliqués) : celui qu'on utilise pour se connecter.
    pub fn get(&self, id: u64) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// Hôte tel qu'enregistré (valeurs propres seulement) : pour le modifier.
    pub fn raw(&self, id: u64) -> Option<&Host> {
        self.raw.iter().find(|h| h.id == id)
    }

    /// Modifie l'hôte enregistré (jamais une copie résolue, qui figerait les valeurs
    /// héritées) ; renvoie `false` si l'hôte n'existe pas.
    pub fn update(&mut self, id: u64, change: impl FnOnce(&mut Host)) -> bool {
        let Some(host) = self.raw.iter_mut().find(|h| h.id == id) else {
            return false;
        };
        change(host);
        self.resolve();
        true
    }

    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    pub fn folder(&self, path: &str) -> Option<&Folder> {
        let path = normalize_folder(path)?;
        self.folders.iter().find(|f| f.path == path)
    }

    /// Enregistre les réglages d'un dossier (chemin normalisé) ; des réglages vides retirent
    /// l'entrée.
    pub fn set_folder(&mut self, mut folder: Folder) {
        let Some(path) = normalize_folder(&folder.path) else {
            return;
        };
        folder.path = path;
        if folder.auth == Some(HostAuth::Inherit) {
            folder.auth = None;
        }
        self.number_secrets(&mut folder.actions, &mut folder.passwords);
        self.folders.retain(|f| f.path != folder.path);
        if !folder.is_empty() {
            self.folders.push(folder);
            self.folders.sort_by(|a, b| a.path.cmp(&b.path));
        }
        self.resolve();
    }

    /// Valeurs que le dossier `path` transmet à ses hôtes : chaque champ vient du dossier le
    /// plus proche qui le définit (surlignage : règles de tous les niveaux, du plus proche au
    /// plus lointain ; journal : un seul niveau suffit). `path` = `None` : aucun dossier.
    pub fn inherited(&self, path: Option<&str>) -> Folder {
        let chain: Vec<&Folder> = path
            .map(folder_ancestors)
            .unwrap_or_default()
            .iter()
            .filter_map(|p| self.folders.iter().find(|f| &f.path == p))
            .collect();
        Folder {
            path: path.and_then(normalize_folder).unwrap_or_default(),
            user: chain.iter().find_map(|f| f.user.clone()),
            auth: chain
                .iter()
                .find_map(|f| f.auth.clone().filter(|a| *a != HostAuth::Inherit)),
            jump: chain.iter().find_map(|f| f.jump),
            log: chain.iter().any(|f| f.log),
            color: chain.iter().find_map(|f| f.color),
            buttons: chain
                .iter()
                .find(|f| !f.buttons.is_empty())
                .map(|f| f.buttons.clone())
                .unwrap_or_default(),
            highlights: chain
                .iter()
                .flat_map(|f| f.highlights.iter().cloned())
                .collect(),
            actions: chain
                .iter()
                .find(|f| !f.actions.is_empty())
                .map(|f| f.actions.clone())
                .unwrap_or_default(),
            passwords: chain
                .iter()
                .find(|f| !f.passwords.is_empty())
                .map(|f| f.passwords.clone())
                .unwrap_or_default(),
        }
    }

    /// Hôte avec les valeurs héritées de ses dossiers : une valeur propre l'emporte toujours.
    fn resolved(&self, raw: &Host) -> Host {
        let from = self.inherited(raw.group.as_deref());
        let mut host = raw.clone();
        if host.user.is_empty() {
            host.user = from.user.unwrap_or_default();
        }
        if host.auth == HostAuth::Inherit {
            host.auth = from.auth.unwrap_or(HostAuth::Password);
        }
        // Un hôte n'est jamais son propre rebond (le rebond d'un dossier est souvent rangé
        // dans ce même dossier).
        if host.jump.is_none() {
            host.jump = from.jump.filter(|&jump| jump != host.id);
        }
        if host.buttons.is_empty() {
            host.buttons = from.buttons;
        }
        if host.actions.is_empty() {
            host.actions = from.actions;
        }
        if host.passwords.is_empty() {
            host.passwords = from.passwords;
        }
        host.highlights.extend(from.highlights);
        host.log |= from.log;
        if host.color.is_none() {
            host.color = from.color;
        }
        host
    }

    /// Recalcule les hôtes résolus (après tout changement d'hôte ou de dossier).
    fn resolve(&mut self) {
        self.hosts = self.raw.iter().map(|raw| self.resolved(raw)).collect();
    }

    /// Chemins de dossiers connus (ceux des hôtes, des réglages et tous leurs parents), triés.
    pub fn folder_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self
            .raw
            .iter()
            .filter_map(|h| h.group.as_deref())
            .chain(self.folders.iter().map(|f| f.path.as_str()))
            .flat_map(folder_ancestors)
            .collect();
        paths.sort();
        paths.dedup();
        paths
    }

    /// Première chaîne de rebonds cassée parmi les hôtes (boucle créée par un rebond hérité,
    /// par exemple), pour refuser un réglage de dossier qui la causerait.
    pub fn first_jump_error(&self) -> Option<JumpError> {
        self.hosts
            .iter()
            .find_map(|h| self.jump_chain(h.id).err())
            .filter(|e| !matches!(e, JumpError::Missing { .. }))
    }

    /// Toutes les actions enregistrées (hôtes et dossiers).
    fn all_actions(&self) -> impl Iterator<Item = &LogonAction> {
        self.raw
            .iter()
            .flat_map(|h| &h.actions)
            .chain(self.folders.iter().flat_map(|f| &f.actions))
    }

    /// Action d'identifiant `id` et son propriétaire : `Ok(nom de l'hôte)` ou
    /// `Err(chemin du dossier)`.
    pub fn find_action(&self, id: u64) -> Option<(Result<&str, &str>, &LogonAction)> {
        self.raw
            .iter()
            .find_map(|h| {
                h.actions
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| (Ok(h.name.as_str()), a))
            })
            .or_else(|| {
                self.folders.iter().find_map(|f| {
                    f.actions
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| (Err(f.path.as_str()), a))
                })
            })
    }

    /// Tous les mots de passe à la demande enregistrés (hôtes et dossiers).
    fn all_passwords(&self) -> impl Iterator<Item = &SessionPassword> {
        self.raw
            .iter()
            .flat_map(|h| &h.passwords)
            .chain(self.folders.iter().flat_map(|f| &f.passwords))
    }

    /// Mot de passe d'identifiant `id` et son propriétaire : `Ok(nom de l'hôte)` ou
    /// `Err(chemin du dossier)`.
    pub fn find_password(&self, id: u64) -> Option<(Result<&str, &str>, &SessionPassword)> {
        self.raw
            .iter()
            .find_map(|h| {
                h.passwords
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| (Ok(h.name.as_str()), p))
            })
            .or_else(|| {
                self.folders.iter().find_map(|f| {
                    f.passwords
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| (Err(f.path.as_str()), p))
                })
            })
    }

    /// Identifiants des secrets que le trousseau peut garder (actions et mots de passe
    /// enregistrés) : le secret d'une entrée disparue peut être oublié.
    pub fn secret_ids(&self) -> std::collections::HashSet<u64> {
        self.all_actions()
            .map(|a| a.id)
            .chain(self.all_passwords().map(|p| p.id))
            .collect()
    }

    /// Donne un identifiant aux nouvelles actions et aux nouveaux mots de passe (0), et à
    /// ceux dont l'identifiant est en double ; une seule suite pour les deux (clés du
    /// trousseau). Garde au plus [`MAX_ACTIONS`] actions et [`MAX_PASSWORDS`] mots de passe.
    fn number_secrets(&self, actions: &mut Vec<LogonAction>, passwords: &mut Vec<SessionPassword>) {
        actions.truncate(MAX_ACTIONS);
        passwords.truncate(MAX_PASSWORDS);
        let taken = self.secret_ids();
        let mut seen = std::collections::HashSet::new();
        let ids = actions
            .iter_mut()
            .map(|a| &mut a.id)
            .chain(passwords.iter_mut().map(|p| &mut p.id));
        for id in ids {
            if *id == 0 || !seen.insert(*id) {
                *id = new_id(|id| taken.contains(&id) || seen.contains(&id));
                seen.insert(*id);
            }
        }
    }

    /// Ajoute ou remplace un hôte ; renvoie son identifiant. `host.id == 0` : nouvel
    /// identifiant ; identifiant inconnu : ajouté tel quel.
    /// `host` contient les valeurs PROPRES de l'hôte (formulaire, [`raw`](Self::raw)).
    pub fn upsert(&mut self, mut host: Host) -> u64 {
        self.number_secrets(&mut host.actions, &mut host.passwords);
        if let Some(existing) = self
            .raw
            .iter_mut()
            .find(|h| h.id == host.id && host.id != 0)
        {
            *existing = host;
            let id = existing.id;
            self.resolve();
            return id;
        }
        if host.id == 0 {
            host.id = new_id(|id| self.raw.iter().any(|h| h.id == id));
        }
        let id = host.id;
        self.raw.push(host);
        self.resolve();
        id
    }

    pub fn snippets(&self) -> &[Snippet] {
        &self.snippets
    }

    pub fn snippet(&self, id: u64) -> Option<&Snippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Ajoute ou remplace un snippet ; renvoie son identifiant (0 = nouveau, comme
    /// [`upsert`](Self::upsert)).
    pub fn upsert_snippet(&mut self, mut snippet: Snippet) -> u64 {
        if let Some(existing) = self
            .snippets
            .iter_mut()
            .find(|s| s.id == snippet.id && snippet.id != 0)
        {
            *existing = snippet;
            return existing.id;
        }
        if snippet.id == 0 {
            snippet.id = new_id(|id| self.snippets.iter().any(|s| s.id == id));
        }
        let id = snippet.id;
        self.snippets.push(snippet);
        id
    }

    /// Supprime un snippet et le retire des barres de boutons ; renvoie aussi le nombre
    /// d’hôtes dont la barre a changé.
    pub fn remove_snippet(&mut self, id: u64) -> Option<(Snippet, usize)> {
        let index = self.snippets.iter().position(|s| s.id == id)?;
        // Hôtes dont la barre affichée (propre ou héritée) contenait le snippet.
        let hosts = self
            .hosts
            .iter()
            .filter(|h| h.buttons.contains(&id))
            .count();
        for host in &mut self.raw {
            host.buttons.retain(|&b| b != id);
        }
        for folder in &mut self.folders {
            folder.buttons.retain(|&b| b != id);
        }
        self.folders.retain(|f| !f.is_empty());
        self.resolve();
        Some((self.snippets.remove(index), hosts))
    }

    pub fn remove(&mut self, id: u64) -> Option<Host> {
        let index = self.raw.iter().position(|h| h.id == id)?;
        let host = self.raw.remove(index);
        self.resolve();
        Some(host)
    }

    /// Copie un hôte sous le nom « … (copie) » ; renvoie l'identifiant de la copie.
    pub fn duplicate(&mut self, id: u64) -> Option<u64> {
        let mut copy = self.raw(id)?.clone();
        copy.id = 0;
        copy.name = format!("{} (copie)", copy.name);
        copy.last_connected = None;
        // Nouvelles actions : le secret d'une action reste lié à l'hôte d'origine.
        for action in &mut copy.actions {
            action.id = 0;
        }
        for password in &mut copy.passwords {
            password.id = 0;
        }
        Some(self.upsert(copy))
    }

    /// Note une connexion réussie.
    pub fn touch(&mut self, id: u64, now: u64) {
        self.update(id, |host| host.last_connected = Some(now));
    }

    /// Ajoute les hôtes dont le nom n'existe pas encore. Leur `ProxyJump` devient un rebond
    /// s'il nomme UN hôte connu (déjà enregistré ou importé) ; sinon il est signalé.
    pub fn import(&mut self, hosts: Vec<Host>) -> ImportReport {
        let mut report = ImportReport::default();
        let mut pending = Vec::new();
        for host in hosts {
            if !self.raw.iter().any(|h| h.name == host.name) {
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
            let found = self.raw.iter().find(|h| h.name == jump).map(|h| h.id);
            match found.filter(|&jump_id| !self.would_loop(id, jump_id)) {
                Some(jump_id) => {
                    self.update(id, |host| host.jump = Some(jump_id));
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
            passwords: Vec::new(),
            id: 0,
            address: params.host_name.clone().unwrap_or_else(|| alias.clone()),
            port: params.port.unwrap_or(22),
            user: params
                .user
                .clone()
                .unwrap_or_else(|| default_user.to_owned()),
            auth,
            group: Some(IMPORT_FOLDER.into()),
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
            color: None,
            actions: Vec::new(),
            protocol: Default::default(),
            serial: None,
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
            passwords: Vec::new(),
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
            color: None,
            actions: Vec::new(),
            protocol: Default::default(),
            serial: None,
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
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&format!("jump = {inner}")), "{text}");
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
        assert!(a != b && NEW_IDS.contains(&a) && NEW_IDS.contains(&b));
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
        assert!(disk != logs && NEW_IDS.contains(&disk) && NEW_IDS.contains(&logs));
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
        // L'identifiant d'un hôte supprimé n'est pas redonné, même si c'était le plus grand.
        store.remove(copy).unwrap();
        let new = store.upsert(host("c"));
        assert!(new != copy && new != id);
    }

    #[test]
    fn two_machines_never_give_the_same_ids() {
        let ids = || {
            let mut store = HostStore::load(temp_dir().join("h.toml")).unwrap();
            let action = || LogonAction {
                id: 0,
                expect: "$".into(),
                regex: false,
                send: "ls".into(),
                secret: false,
                timeout_secs: 5,
            };
            let mut ids = Vec::new();
            for n in 0..50 {
                let mut new = host(&format!("h{n}"));
                new.actions = vec![action(), action()];
                ids.push(store.upsert(new));
                ids.push(store.upsert_snippet(Snippet {
                    id: 0,
                    name: "s".into(),
                    command: "ls".into(),
                    run: false,
                }));
            }
            ids.extend(store.secret_ids());
            store.save().unwrap();
            let reloaded = HostStore::load(store.path()).unwrap();
            assert_eq!(reloaded.hosts(), store.hosts(), "relus à l'identique");
            ids
        };
        let mut all = ids();
        all.extend(ids());
        assert!(all.iter().all(|id| NEW_IDS.contains(id)));
        let count = all.len();
        assert_eq!(count, 2 * 50 * 4);
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
    }

    #[test]
    fn older_small_ids_are_kept() {
        let mut store = HostStore::load(temp_dir().join("h.toml")).unwrap();
        let mut old = host("ancien");
        old.id = 1;
        assert_eq!(store.upsert(old), 1);
        let mut edited = store.raw(1).unwrap().clone();
        edited.name = "modifié".into();
        assert_eq!(store.upsert(edited), 1);
        assert!(store.upsert(host("nouveau")) > 1 << 32);
        assert_eq!(store.hosts().len(), 2);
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

    #[test]
    fn folder_paths_are_normalized() {
        assert_eq!(
            normalize_folder(" Client / Site//Baie "),
            Some("Client/Site/Baie".into())
        );
        assert_eq!(normalize_folder(" / "), None);
        assert_eq!(
            folder_ancestors("Client/Site/Baie"),
            ["Client/Site/Baie", "Client/Site", "Client"]
        );
        assert!(folder_ancestors("").is_empty());
    }

    /// Un fichier d'avant l'étape 22 (groupes à un niveau, sans `[[folder]]`) s'ouvre tel
    /// quel, et l'enregistrer n'y change rien (sauf l'ancien nom du dossier d'import).
    #[test]
    fn an_old_hosts_file_opens_and_is_saved_without_loss() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hosts.toml");
        let old = r#"version = 1

[[hosts]]
id = 1
name = "web"
address = "10.0.0.1"
port = 22
user = "deploy"
group = "Prod"
tags = ["api"]
buttons = [1]
log = true

[hosts.auth]
method = "key"
path = "/home/u/.ssh/id_ed25519"

[[hosts.tunnel]]
name = "db"
kind = "local"
bind_address = "127.0.0.1"
bind_port = 5433
dest_host = "127.0.0.1"
dest_port = 5432

[[hosts.highlight]]
pattern = "error"
color = "red"

[[hosts]]
id = 2
name = "imported"
address = "10.0.0.2"
user = "admin"
group = "~/.ssh/config"

[hosts.auth]
method = "password"

[[snippet]]
id = 1
name = "uptime"
command = "uptime"
"#;
        std::fs::write(&path, old).unwrap();
        let store = HostStore::load(&path).unwrap();
        let web = store.get(1).unwrap();
        assert_eq!(web, store.raw(1).unwrap(), "rien à hériter");
        assert_eq!(web.user, "deploy");
        assert_eq!(web.group.as_deref(), Some("Prod"));
        assert_eq!(web.tunnels.len(), 1);
        assert_eq!(web.highlights.len(), 1);
        assert_eq!((web.buttons.as_slice(), web.log), (&[1][..], true));
        assert_eq!(web.color, None);
        assert_eq!(
            store.get(2).unwrap().group.as_deref(),
            Some(IMPORT_FOLDER),
            "l'ancien nom serait lu comme trois dossiers"
        );
        assert_eq!(store.folder_paths(), ["Prod", IMPORT_FOLDER]);

        store.save().unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("[[folder]]"), "{saved}");
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.hosts(), store.hosts());
        assert_eq!(reloaded.snippets(), store.snippets());
    }

    /// Étape 24 : `protocol = "telnet"` enregistré, absent pour SSH (ancien fichier = SSH).
    #[test]
    fn the_protocol_is_saved_and_old_files_are_ssh() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let ssh = store.upsert(host("serveur"));
        let telnet = store.upsert(Host {
            port: 23,
            protocol: Protocol::Telnet,
            ..host("switch")
        });
        store.save().unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(saved.matches("protocol").count(), 1, "{saved}");
        assert!(saved.contains("protocol = \"telnet\""), "{saved}");
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(ssh).unwrap().protocol, Protocol::Ssh);
        let switch = reloaded.get(telnet).unwrap();
        assert_eq!(switch.protocol, Protocol::Telnet);
        assert_eq!(switch.label(), "telnet://127.0.0.1:23");
        assert_eq!(Protocol::Telnet.default_port(), 23);
        assert_eq!(Protocol::Ssh.default_port(), 22);
    }

    /// Étape 24b : hôte série = nom du port + réglages de la ligne (`[hosts.serial]`).
    #[test]
    fn serial_hosts_keep_their_line_settings() {
        use crate::serial::{FlowControl, Parity, SerialSettings};
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let console = store.upsert(Host {
            address: "/dev/ttyUSB0".into(),
            port: 0,
            protocol: Protocol::Serial,
            ..host("console")
        });
        let line = SerialSettings {
            baud: 115_200,
            data_bits: 8,
            parity: Parity::Even,
            stop_bits: 1,
            flow: FlowControl::Hardware,
        };
        let custom = store.upsert(Host {
            address: "COM3".into(),
            port: 0,
            protocol: Protocol::Serial,
            serial: Some(line),
            ..host("routeur")
        });
        store.save().unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("protocol = \"serial\""), "{saved}");
        assert_eq!(saved.matches("[hosts.serial]").count(), 1, "{saved}");
        let reloaded = HostStore::load(&path).unwrap();
        let console = reloaded.get(console).unwrap();
        assert_eq!(console.serial_settings(), SerialSettings::default());
        assert_eq!(console.label(), "/dev/ttyUSB0");
        assert_eq!(console.serial_settings().summary(), "9600 8N1");
        let custom = reloaded.get(custom).unwrap();
        assert_eq!(custom.serial, Some(line));
        assert_eq!(custom.serial_settings().summary(), "115200 8E1");
    }

    /// Étape 25 : mots de passe à la demande nommés, sans secret dans le fichier, hérités du
    /// dossier, identifiants partagés avec les actions (clés du trousseau).
    #[test]
    fn session_passwords_share_secret_ids_and_are_inherited() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let password = |name: &str| SessionPassword {
            id: 0,
            name: name.into(),
            prompt: String::new(),
            enter: true,
        };
        store.set_folder(Folder {
            path: "Linux".into(),
            passwords: vec![password("sudo")],
            ..Folder::default()
        });
        let mut web = host("web-01");
        web.group = Some("Linux".into());
        let web = store.upsert(web);
        let mut sw = host("sw-01");
        sw.actions = vec![LogonAction {
            id: 0,
            expect: "Password:".into(),
            regex: false,
            send: String::new(),
            secret: true,
            timeout_secs: DEFAULT_ACTION_TIMEOUT,
        }];
        sw.passwords = vec![
            SessionPassword {
                prompt: "Password:".into(),
                enter: false,
                ..password("enable")
            },
            password("enable"),
        ];
        let sw = store.upsert(sw);

        // Une seule suite d'identifiants pour les actions et les mots de passe.
        let ids = store.secret_ids();
        assert_eq!(ids.len(), 4, "{ids:?}");
        assert!(!ids.contains(&0));
        let resolved = store.get(web).unwrap();
        assert_eq!(resolved.passwords[0].name, "sudo");
        assert!(
            store.raw(web).unwrap().passwords.is_empty(),
            "hérité, pas copié"
        );
        let sudo = resolved.passwords[0].id;
        assert_eq!(store.find_password(sudo).unwrap().0, Err("Linux"));
        let enable = store.get(sw).unwrap().passwords[0].id;
        assert_eq!(store.find_password(enable).unwrap().0, Ok("sw-01"));

        // Copie : nouveaux identifiants (le secret reste à l'original).
        let copy = store.duplicate(sw).unwrap();
        let copied = &store.raw(copy).unwrap().passwords;
        assert!(copied.iter().all(|p| !ids.contains(&p.id)), "{copied:?}");

        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[hosts.password]]") && text.contains("[[folder.password]]"));
        // « enter = true » (par défaut) n'est pas écrit ; une invite vide non plus.
        assert_eq!(text.matches("enter = false").count(), 2, "{text}");
        assert!(!text.contains("enter = true") && !text.contains("prompt = \"\""));
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(sw), store.get(sw));
        assert_eq!(reloaded.secret_ids(), store.secret_ids());
        // Ancien fichier (sans mots de passe) : liste vide.
        let old: Host = toml::from_str(
            "id = 1\nname = \"a\"\naddress = \"h\"\nport = 22\nuser = \"u\"\n\
             [auth]\nmethod = \"password\"\n",
        )
        .unwrap();
        assert!(old.passwords.is_empty());
    }

    #[test]
    fn logon_actions_get_unique_ids_are_saved_and_inherited() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let action = |expect: &str| LogonAction {
            id: 0,
            expect: expect.into(),
            regex: false,
            send: "terminal length 0".into(),
            secret: false,
            timeout_secs: DEFAULT_ACTION_TIMEOUT,
        };
        store.set_folder(Folder {
            path: "Cisco".into(),
            actions: vec![
                action("#"),
                LogonAction {
                    secret: true,
                    send: String::new(),
                    ..action("Password:")
                },
            ],
            ..Folder::default()
        });
        let mut sw = host("sw-01");
        sw.group = Some("Cisco".into());
        let sw = store.upsert(sw);
        let mut own = host("sw-02");
        own.group = Some("Cisco".into());
        own.actions = vec![action(">"), action(">")];
        let own = store.upsert(own);

        // Identifiants donnés à l'enregistrement, uniques dans tout le fichier.
        let ids = store.secret_ids();
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(&0));
        // Hôte sans action : celles du dossier ; une liste propre l'emporte.
        assert_eq!(store.get(sw).unwrap().actions.len(), 2);
        assert!(store.get(sw).unwrap().actions[1].secret);
        assert_eq!(store.get(own).unwrap().actions[0].expect, ">");
        assert!(store.raw(sw).unwrap().actions.is_empty());

        // Copie : nouvelles actions, pas les identifiants (ni donc les secrets) de l'original.
        let copy = store.duplicate(own).unwrap();
        let copied: Vec<u64> = store
            .raw(copy)
            .unwrap()
            .actions
            .iter()
            .map(|a| a.id)
            .collect();
        assert!(copied.iter().all(|id| !ids.contains(id)), "{copied:?}");

        store.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[hosts.action]]") && text.contains("[[folder.action]]"));
        assert!(!text.contains("timeout_secs"), "{text}");
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.get(sw), store.get(sw));
        assert_eq!(reloaded.secret_ids(), store.secret_ids());

        // Délai d'un fichier modifié à la main : borné.
        let wild = LogonAction {
            timeout_secs: 0,
            ..action("x")
        };
        assert_eq!(wild.timeout(), std::time::Duration::from_secs(1));
        let wild = LogonAction {
            timeout_secs: 99_999,
            ..action("x")
        };
        assert_eq!(wild.timeout().as_secs(), u64::from(MAX_ACTION_TIMEOUT));
    }

    #[test]
    fn hosts_inherit_from_their_folders_and_their_own_values_win() {
        let path = temp_dir().join("hosts.toml");
        let mut store = HostStore::load(&path).unwrap();
        let bastion = store.upsert(host("bastion"));
        let mut sw = host("sw-01");
        sw.user = String::new();
        sw.auth = HostAuth::Inherit;
        sw.group = Some("Client/Site".into());
        sw.highlights = vec![rule("own")];
        let sw = store.upsert(sw);
        let mut core = host("core-01");
        core.user = "admin".into();
        core.auth = HostAuth::Agent;
        core.group = Some("Client/Site".into());
        core.color = Some(HighlightColor::Green);
        core.buttons = vec![9];
        let core = store.upsert(core);

        store.set_folder(Folder {
            path: "Client".into(),
            user: Some("netops".into()),
            auth: Some(HostAuth::Key {
                path: "/k/client".into(),
            }),
            jump: Some(bastion),
            color: Some(HighlightColor::Red),
            buttons: vec![1, 2],
            highlights: vec![rule("client")],
            ..Folder::default()
        });
        store.set_folder(Folder {
            path: " Client / Site ".into(),
            user: Some("site-user".into()),
            log: true,
            highlights: vec![rule("site")],
            ..Folder::default()
        });

        // Le dossier le plus proche l'emporte, puis ses parents.
        let h = store.get(sw).unwrap();
        assert_eq!(h.user, "site-user");
        assert_eq!(
            h.auth,
            HostAuth::Key {
                path: "/k/client".into()
            }
        );
        assert_eq!(h.jump, Some(bastion));
        assert_eq!(h.color, Some(HighlightColor::Red));
        assert_eq!(h.buttons, [1, 2]);
        assert!(h.log);
        let patterns: Vec<_> = h.highlights.iter().map(|r| r.pattern.as_str()).collect();
        assert_eq!(
            patterns,
            ["own", "site", "client"],
            "hôte, puis du plus proche au plus loin"
        );
        assert_eq!(
            store.jump_chain(sw).unwrap()[0].name,
            "bastion",
            "le rebond hérité sert à se connecter"
        );

        // Valeurs propres de l'hôte : elles l'emportent.
        let h = store.get(core).unwrap();
        assert_eq!((h.user.as_str(), &h.auth), ("admin", &HostAuth::Agent));
        assert_eq!(h.color, Some(HighlightColor::Green));
        assert_eq!(h.buttons, [9]);

        // L'hôte enregistré garde ses champs vides : l'héritage suit les dossiers.
        let raw = store.raw(sw).unwrap();
        assert_eq!((raw.user.as_str(), &raw.auth), ("", &HostAuth::Inherit));
        store.set_folder(Folder {
            path: "Client/Site".into(),
            ..Folder::default()
        });
        assert_eq!(store.get(sw).unwrap().user, "netops");
        assert_eq!(
            store.folders().len(),
            1,
            "des réglages vides retirent l'entrée"
        );

        // Enregistré puis relu : mêmes hôtes résolus.
        store.save().unwrap();
        let reloaded = HostStore::load(&path).unwrap();
        assert_eq!(reloaded.hosts(), store.hosts());
        assert_eq!(reloaded.raw(sw), store.raw(sw));

        // Sans aucun dossier, une méthode « héritée » donne le mot de passe.
        store.update(sw, |h| h.group = None);
        assert_eq!(store.get(sw).unwrap().auth, HostAuth::Password);
    }

    #[test]
    fn an_inherited_jump_never_points_to_itself_and_loops_are_found() {
        let mut store = HostStore::load(temp_dir().join("hosts.toml")).unwrap();
        let mut a = host("a");
        a.group = Some("Prod".into());
        let a = store.upsert(a);
        let mut b = host("b");
        b.group = Some("Prod".into());
        let b = store.upsert(b);
        store.set_folder(Folder {
            path: "Prod".into(),
            jump: Some(a),
            ..Folder::default()
        });
        assert_eq!(
            store.get(a).unwrap().jump,
            None,
            "a est le rebond du dossier"
        );
        assert_eq!(store.get(b).unwrap().jump, Some(a));
        assert_eq!(store.first_jump_error(), None);

        // a passe par b, qui hérite de a : boucle détectée.
        store.update(a, |h| h.jump = Some(b));
        assert!(matches!(
            store.first_jump_error(),
            Some(JumpError::Loop { .. })
        ));
    }

    #[test]
    fn a_deleted_snippet_leaves_folder_bars_too() {
        let mut store = HostStore::load(temp_dir().join("hosts.toml")).unwrap();
        let s1 = store.upsert_snippet(Snippet {
            id: 0,
            name: "a".into(),
            command: "a".into(),
            run: true,
        });
        let mut h = host("h");
        h.group = Some("F".into());
        let h = store.upsert(h);
        store.set_folder(Folder {
            path: "F".into(),
            buttons: vec![s1],
            ..Folder::default()
        });
        assert_eq!(store.get(h).unwrap().buttons, [s1]);
        assert_eq!(store.remove_snippet(s1).map(|(_, n)| n), Some(1));
        assert!(store.get(h).unwrap().buttons.is_empty());
        assert!(store.folders().is_empty());
    }

    #[test]
    fn duplicating_a_host_keeps_inheritance() {
        let mut store = HostStore::load(temp_dir().join("hosts.toml")).unwrap();
        let mut h = host("h");
        h.user = String::new();
        h.group = Some("F".into());
        let h = store.upsert(h);
        store.set_folder(Folder {
            path: "F".into(),
            user: Some("u".into()),
            ..Folder::default()
        });
        let copy = store.duplicate(h).unwrap();
        assert_eq!(store.raw(copy).unwrap().user, "", "la copie hérite encore");
        assert_eq!(store.get(copy).unwrap().user, "u");
    }

    fn rule(pattern: &str) -> HighlightRule {
        HighlightRule {
            pattern: pattern.into(),
            regex: false,
            color: HighlightColor::Red,
        }
    }
}
