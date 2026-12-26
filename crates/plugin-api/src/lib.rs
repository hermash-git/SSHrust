//! Protocole des plugins SSHRUST, version 0.5 (INSTABLE : peut changer jusqu'à la 1.0). Un
//! plugin écrit pour une version plus ancienne est toujours accepté (la 0.2 ajoute Docker, la
//! 0.3 `docker compose` et « Shell dans le conteneur », la 0.4 Tailscale, la 0.5 des éléments
//! de page plus riches — icônes, grille, jauges, courbes, onglets, éditeur —, une minuterie et
//! les fichiers des stacks compose).
//!
//! Un plugin est un module WebAssembly SANS aucun import : il ne peut rien faire seul. C'est
//! une machine à messages : SSHRUST lui envoie un [`Event`], il répond par une [`Response`]
//! (la page à afficher, décrite par une [`View`], et des [`Request`] que SSHRUST vérifie
//! contre les permissions accordées puis exécute lui-même). Les messages sont en JSON.
//!
//! # Exports attendus du module
//!
//! | Export | Signature | Rôle |
//! |---|---|---|
//! | `memory` | mémoire | mémoire linéaire du plugin |
//! | `sshrust_api` | `() -> i32` | version du protocole : [`API_NUMBER`] |
//! | `sshrust_alloc` | `(len: i32) -> i32` | réserve `len` octets, renvoie leur adresse |
//! | `sshrust_handle` | `(ptr: i32, len: i32) -> i64` | traite l'événement JSON écrit à `ptr` |
//!
//! `sshrust_handle` devient propriétaire du tampon de l'événement (il le libère). Il renvoie
//! l'adresse de la réponse JSON dans les 32 bits de poids fort et sa longueur dans ceux de
//! poids faible ; ce tampon reste valable jusqu'à l'appel suivant.

use serde::{Deserialize, Serialize};

/// Version du protocole, telle qu'écrite dans le manifeste (`api = "0.2"`).
pub const API: &str = "0.5";
/// Versions acceptées dans un manifeste.
pub const SUPPORTED_APIS: [&str; 5] = ["0.1", "0.2", "0.3", "0.4", "0.5"];
/// Version du protocole renvoyée par l'export `sshrust_api`.
pub const API_NUMBER: i32 = 1;

/// Permission qu'un plugin demande dans son manifeste et que l'utilisateur accorde.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Permission {
    /// Lire la liste des hôtes (sans aucun secret).
    #[serde(rename = "hosts.read")]
    HostsRead,
    /// Garder de petites données propres au plugin (1 Mio au plus).
    #[serde(rename = "storage")]
    Storage,
    /// Parler au démon Docker des hôtes choisis par l'utilisateur (API 0.2). Accès au socket
    /// Docker = droits de root sur ces machines.
    #[serde(rename = "docker")]
    Docker,
    /// Lire et modifier les fichiers des stacks compose (API 0.5), sur les hôtes où Docker est
    /// permis seulement : SSHRUST n'accepte que les fichiers compose que `docker compose ls`
    /// donne pour la stack, et le `.env` de leur dossier.
    #[serde(rename = "docker.files")]
    DockerFiles,
    /// Lire l'état de Tailscale sur CETTE machine (API 0.4) : SSHRUST lance lui-même
    /// `tailscale status --json` et ne donne que des champs filtrés (ni clé ni adresse de
    /// connexion).
    #[serde(rename = "tailscale.read")]
    TailscaleRead,
    /// Proposer des hôtes à ajouter (API 0.4) : SSHRUST demande confirmation à chaque fois,
    /// les range dans le dossier du plugin, ne supprime ni ne modifie jamais un hôte.
    #[serde(rename = "hosts.propose")]
    HostsPropose,
}

impl Permission {
    pub const ALL: [Permission; 6] = [
        Self::HostsRead,
        Self::Storage,
        Self::Docker,
        Self::DockerFiles,
        Self::TailscaleRead,
        Self::HostsPropose,
    ];

    /// Nom écrit dans le manifeste.
    pub fn name(self) -> &'static str {
        match self {
            Self::HostsRead => "hosts.read",
            Self::Storage => "storage",
            Self::Docker => "docker",
            Self::DockerFiles => "docker.files",
            Self::TailscaleRead => "tailscale.read",
            Self::HostsPropose => "hosts.propose",
        }
    }
}

/// Message de SSHRUST vers le plugin. De nouveaux événements arrivent avec l’API
/// (`non_exhaustive`) : un plugin garde une branche `_` pour ceux qu’il ignore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// Premier message : version du protocole, langue de l'interface (`fr`, `en`) et
    /// permissions accordées.
    Init {
        api: String,
        lang: String,
        granted: Vec<Permission>,
        /// Hôtes où l'utilisateur permet Docker ([`Permission::Docker`], API 0.2).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        docker_hosts: Vec<u64>,
    },
    /// Une section du plugin est affichée (identifiant donné dans le manifeste).
    Open { section: String },
    /// Geste de l'utilisateur dans la page du plugin.
    Ui(UiEvent),
    /// Réponse à [`Request::Hosts`].
    Hosts { hosts: Vec<HostInfo> },
    /// Réponse à [`Request::StorageGet`].
    Stored { key: String, value: Option<String> },
    /// Une demande a été refusée (permission absente, limite dépassée).
    Refused { request: String, reason: String },
    /// Réponse du démon Docker à [`Request::Docker`] (corps en texte, UTF-8 avec
    /// remplacement).
    DockerReply {
        id: String,
        status: u16,
        body: String,
    },
    /// Résultat de [`Request::DockerCompose`] (API 0.3) : code de sortie (`None` si le serveur
    /// n'en a pas donné) et sorties, bornées (`truncated`). Une commande qui échoue n'est
    /// pas une erreur : son code et sa sortie d'erreur sont donnés ici.
    DockerOutput {
        id: String,
        status: Option<u32>,
        stdout: String,
        stderr: String,
        #[serde(default)]
        truncated: bool,
    },
    /// Réponse à [`Request::TailscaleStatus`] (API 0.4) : `status` ou `error` (Tailscale
    /// absent, arrêté, réponse illisible).
    TailscaleStatus {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<Tailnet>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Réponse à [`Request::ProposeHosts`] (API 0.4) : clés des hôtes ajoutés, clés déjà
    /// présentes (même adresse), ou proposition refusée par l'utilisateur.
    HostsAdded {
        #[serde(default)]
        added: Vec<String>,
        #[serde(default)]
        existing: Vec<String>,
        #[serde(default)]
        cancelled: bool,
    },
    /// Réponse à [`Request::StackRead`] (API 0.5). `content` absent = le fichier n'existe pas
    /// encore (`.env`). `version` est l'empreinte à redonner pour écrire.
    StackFile {
        id: String,
        file: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        /// Présent si `file` est un chemin vu dans un conteneur : le vrai fichier.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<StackPlace>,
    },
    /// Fichier écrit par [`Request::StackWrite`] (API 0.5), avec sa nouvelle empreinte.
    StackSaved {
        id: String,
        file: String,
        version: String,
    },
    /// Le fichier a changé sur le serveur depuis sa lecture (API 0.5) : RIEN n'a été écrit.
    StackConflict { id: String, file: String },
    /// Morceau d'un flux [`Request::DockerStream`] (journaux, statistiques) ou de la sortie
    /// d'un [`Request::DockerCompose`] suivi en direct (`live`).
    DockerData { id: String, data: String },
    /// Fin d'une minuterie [`Request::Timer`] (API 0.5).
    Timer { id: String },
    /// Fin d'une demande Docker : `error` absent = fin normale d'un flux ; présent = échec
    /// (connexion, socket refusé, réponse trop grande…), pour une demande simple aussi.
    DockerEnd {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Emplacement réel d'un fichier de stack (API 0.5). Un outil qui tourne dans un conteneur
/// donne à Docker des chemins de CE conteneur : SSHRUST les traduit par ses montages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackPlace {
    /// Chemin sur le serveur.
    pub path: String,
    /// Conteneur de l'outil.
    pub container: String,
}

/// Geste dans la page : `id` est celui donné à l'élément dans la [`View`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UiEvent {
    Click {
        id: String,
    },
    Input {
        id: String,
        value: String,
    },
    Submit {
        id: String,
    },
    Toggle {
        id: String,
        value: bool,
    },
    Select {
        id: String,
        value: String,
    },
    /// Ligne choisie dans un tableau (`row` = identifiant de la ligne).
    Row {
        id: String,
        row: String,
    },
    /// Case d'une ligne de [`View::Grid`] cochée ou décochée (API 0.5) ; `row` vide = la
    /// case de l'en-tête (toutes les lignes).
    Check {
        id: String,
        row: String,
        value: bool,
    },
}

/// Hôte tel qu'un plugin le voit : jamais de secret, ni méthode d'authentification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub id: u64,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub user: String,
    pub folder: Option<String>,
    /// `ssh`, `telnet` ou `serial`.
    pub protocol: String,
}

/// État du tailnet vu par la machine locale (champs filtrés par SSHRUST).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tailnet {
    /// `Running`, `Stopped`, `NeedsLogin`… tel que donné par Tailscale.
    pub state: String,
    #[serde(default)]
    pub magic_dns_suffix: String,
    /// Identifiant de cette machine dans `machines` (vide si inconnu).
    #[serde(default)]
    pub self_id: String,
    #[serde(default)]
    pub machines: Vec<Machine>,
}

/// Machine du tailnet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// Nom MagicDNS complet, sans point final (vide si absent).
    #[serde(default)]
    pub dns_name: String,
    #[serde(default)]
    pub ips: Vec<String>,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub online: bool,
    /// Tags ACL (`tag:prod`).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Dernière connexion (texte RFC 3339 tel que donné, vide si inconnue).
    #[serde(default)]
    pub last_seen: String,
}

/// Hôte proposé par un plugin ([`Request::ProposeHosts`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedHost {
    /// Clé propre au plugin, renvoyée dans [`Event::HostsAdded`].
    pub key: String,
    pub name: String,
    pub address: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn ssh_port() -> u16 {
    22
}

/// Pastille affichée par SSHRUST à côté des sections du plugin (API 0.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Badge {
    /// Texte court (24 caractères au plus) ; vide = pastille retirée.
    pub text: String,
    #[serde(default)]
    pub tone: Tone,
}

/// Réponse du plugin à un événement.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// Nouvelle page ; absente = la page affichée ne change pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<View>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<Request>,
    /// Nouvelle pastille (API 0.4) ; absente = inchangée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<Badge>,
}

/// Demande à SSHRUST, exécutée seulement si la permission est accordée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Liste des hôtes ([`Permission::HostsRead`]) : réponse [`Event::Hosts`].
    Hosts,
    /// Lire une valeur ([`Permission::Storage`]) : réponse [`Event::Stored`].
    StorageGet { key: String },
    /// Écrire (ou effacer avec `None`) une valeur ([`Permission::Storage`]).
    StorageSet { key: String, value: Option<String> },
    /// Requête à l'API Docker d'un hôte permis ([`Permission::Docker`]) : `method` GET, POST,
    /// PUT, DELETE ou HEAD, `path` absolu (`/containers/json?all=1`), corps JSON facultatif.
    /// Réponse [`Event::DockerReply`] ou [`Event::DockerEnd`] avec une erreur. `id` est
    /// choisi par le plugin pour reconnaître la réponse.
    Docker {
        id: String,
        host: u64,
        method: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },
    /// GET dont la réponse arrive en morceaux ([`Event::DockerData`] puis
    /// [`Event::DockerEnd`]) : journaux avec `follow=1`, statistiques. Avec `post`, un POST
    /// sans corps dont la réponse décrit l'avancement (API 0.5) : téléchargement d'une image.
    DockerStream {
        id: String,
        host: u64,
        path: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        post: bool,
    },
    /// Arrête un flux ; [`Event::DockerEnd`] suit.
    DockerCancel { id: String },
    /// `docker compose` (API 0.3), liste fermée d'actions : SSHRUST vérifie le projet
    /// (`[a-z0-9][a-z0-9_-]*`) et les fichiers (chemins absolus, 8 au plus), protège chaque
    /// argument et lance la commande (avec `sudo` si l'hôte en a besoin). `ls` ne prend ni
    /// projet ni fichier. Réponse [`Event::DockerOutput`] ou [`Event::DockerEnd`] en erreur.
    DockerCompose {
        id: String,
        host: u64,
        action: ComposeAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<String>,
        /// Options de `up` (API 0.5), liste fermée.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<ComposeOption>,
        /// Sortie envoyée au fur et à mesure (API 0.5) : [`Event::DockerData`] pendant la
        /// commande, puis [`Event::DockerOutput`] avec le code et des sorties vides.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        live: bool,
        /// Avec `config` seulement (API 0.5) : texte vérifié à la place de l'un des
        /// `files`, sans rien écrire sur le serveur.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<ComposeDraft>,
    },
    /// Lire un fichier d'une stack ([`Permission::DockerFiles`], API 0.5) : un des fichiers
    /// compose donnés par `compose ls`, ou le `.env` de leur dossier ; 60 Kio au plus, en
    /// UTF-8. Réponse [`Event::StackFile`] ou [`Event::DockerEnd`] avec une erreur.
    StackRead {
        id: String,
        host: u64,
        project: String,
        file: String,
    },
    /// Écrire un fichier d'une stack ([`Permission::DockerFiles`], API 0.5), mêmes fichiers
    /// et mêmes limites. `version` = empreinte lue (absente = le fichier ne doit pas exister).
    /// Réponse [`Event::StackSaved`], [`Event::StackConflict`] ou [`Event::DockerEnd`].
    StackWrite {
        id: String,
        host: u64,
        project: String,
        file: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    /// Demande à SSHRUST d'ouvrir un onglet terminal dans le conteneur (API 0.3) : SSHRUST
    /// demande d'abord confirmation à l'utilisateur ; aucune réponse au plugin.
    DockerShell { host: u64, container: String },
    /// État Tailscale de la machine locale ([`Permission::TailscaleRead`], API 0.4) :
    /// réponse [`Event::TailscaleStatus`].
    TailscaleStatus { id: String },
    /// Hôtes à ajouter ([`Permission::HostsPropose`], API 0.4) : SSHRUST demande
    /// confirmation ; réponse [`Event::HostsAdded`].
    ProposeHosts { hosts: Vec<ProposedHost> },
    /// Minuterie (API 0.5, sans permission) : [`Event::Timer`] une seule fois dans
    /// `seconds` secondes (1 à 3600), SEULEMENT quand une page du plugin est affichée — une
    /// minuterie échue pendant qu'elle est cachée attend son retour. Le même `id` remplace
    /// la précédente ; 8 au plus.
    Timer { id: String, seconds: u32 },
}

/// Actions `docker compose` permises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeAction {
    /// Liste des projets (`compose ls --all --format json`).
    Ls,
    /// `up -d`.
    Up,
    Down,
    Restart,
    Pull,
    /// Vérification des fichiers (`config -q`, API 0.5) : ne donne que les erreurs, jamais le
    /// fichier résolu (il contiendrait les valeurs du `.env`).
    Config,
}

/// Options de `docker compose up` (API 0.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeOption {
    /// `--pull always` : cherche une image plus récente.
    PullAlways,
    /// `--build` : reconstruit les images locales.
    Build,
    /// `--force-recreate` : recrée même les conteneurs inchangés.
    ForceRecreate,
    /// `--remove-orphans` : supprime les conteneurs des services retirés du fichier.
    RemoveOrphans,
}

/// Texte à vérifier à la place d'un fichier compose (API 0.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeDraft {
    /// Un des `files` de la demande.
    pub file: String,
    pub content: String,
}

impl Request {
    /// Permission nécessaire (`None` : aucune).
    pub fn permission(&self) -> Option<Permission> {
        Some(match self {
            Self::Timer { .. } => return None,
            Self::Hosts => Permission::HostsRead,
            Self::StorageGet { .. } | Self::StorageSet { .. } => Permission::Storage,
            Self::Docker { .. }
            | Self::DockerStream { .. }
            | Self::DockerCancel { .. }
            | Self::DockerCompose { .. }
            | Self::DockerShell { .. } => Permission::Docker,
            Self::StackRead { .. } | Self::StackWrite { .. } => Permission::DockerFiles,
            Self::TailscaleStatus { .. } => Permission::TailscaleRead,
            Self::ProposeHosts { .. } => Permission::HostsPropose,
        })
    }

    /// Nom court (messages de refus).
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hosts => "hosts",
            Self::StorageGet { .. } => "storage_get",
            Self::StorageSet { .. } => "storage_set",
            Self::Docker { .. } => "docker",
            Self::DockerStream { .. } => "docker_stream",
            Self::DockerCancel { .. } => "docker_cancel",
            Self::DockerCompose { .. } => "docker_compose",
            Self::DockerShell { .. } => "docker_shell",
            Self::StackRead { .. } => "stack_read",
            Self::StackWrite { .. } => "stack_write",
            Self::TailscaleStatus { .. } => "tailscale_status",
            Self::ProposeHosts { .. } => "propose_hosts",
            Self::Timer { .. } => "timer",
        }
    }

    /// Hôte visé par une demande Docker.
    pub fn docker_host(&self) -> Option<u64> {
        match self {
            Self::Docker { host, .. }
            | Self::DockerStream { host, .. }
            | Self::DockerCompose { host, .. }
            | Self::StackRead { host, .. }
            | Self::StackWrite { host, .. }
            | Self::DockerShell { host, .. } => Some(*host),
            _ => None,
        }
    }
}

/// Style d'un texte, pris dans le thème de SSHRUST (le plugin ne choisit aucune couleur).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextStyle {
    Title,
    #[default]
    Body,
    Muted,
    Mono,
    Success,
    Warning,
    Error,
    /// Texte courant en semi-gras (API 0.5).
    Strong,
    /// Petit texte atténué, sous un autre (API 0.5).
    Caption,
    /// Petit texte atténué en police mono : image, identifiant (API 0.5).
    MonoCaption,
}

/// Style d'un bouton.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    Primary,
    #[default]
    Secondary,
    Danger,
    /// Texte seul, fond au survol (API 0.5).
    Ghost,
}

/// État d'une pastille.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Neutral,
    Success,
    Warning,
    Error,
    /// Bleu (API 0.5).
    Info,
    /// Violet (API 0.5).
    Accent,
}

/// Icône dessinée par SSHRUST dans la couleur du thème (API 0.5) : liste fermée, un plugin ne
/// fournit aucune image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Icon {
    Play,
    Stop,
    Restart,
    Pause,
    Terminal,
    Log,
    Trash,
    Search,
    Check,
    Close,
    Plus,
    Refresh,
    Upload,
    Download,
    Container,
    Layers,
    Disk,
    Network,
    Folder,
    Dashboard,
    Activity,
    Warning,
    Copy,
    Key,
    Back,
    More,
    ChevronDown,
    ChevronRight,
}

impl Icon {
    pub const ALL: [Icon; 28] = [
        Self::Play,
        Self::Stop,
        Self::Restart,
        Self::Pause,
        Self::Terminal,
        Self::Log,
        Self::Trash,
        Self::Search,
        Self::Check,
        Self::Close,
        Self::Plus,
        Self::Refresh,
        Self::Upload,
        Self::Download,
        Self::Container,
        Self::Layers,
        Self::Disk,
        Self::Network,
        Self::Folder,
        Self::Dashboard,
        Self::Activity,
        Self::Warning,
        Self::Copy,
        Self::Key,
        Self::Back,
        Self::More,
        Self::ChevronDown,
        Self::ChevronRight,
    ];
}

/// Onglet de [`View::Tabs`] (API 0.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabItem {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    /// Compteur affiché après le libellé.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

/// Coloration de [`View::Editor`] (API 0.5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Plain,
    Yaml,
    /// Fichier `.env` (`NOM=valeur`).
    Env,
}

/// Ligne signalée dans la marge de [`View::Editor`] (API 0.5), à partir de 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorMark {
    pub line: u32,
    #[serde(default)]
    pub tone: Tone,
}

/// Colonne de [`View::Grid`] (API 0.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridColumn {
    pub title: String,
    /// Part de la largeur (1 à 100) par rapport aux autres colonnes.
    pub width: u16,
}

/// Ligne de [`View::Grid`] (API 0.5) : chaque cellule est un élément de page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridRow {
    pub id: String,
    pub cells: Vec<View>,
    /// Ligne mise en avant (fiche ouverte).
    #[serde(default)]
    pub selected: bool,
    /// Case à cocher au début de la ligne ([`UiEvent::Check`]) ; absente = pas de case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

/// Ligne d'un tableau.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRow {
    pub id: String,
    pub cells: Vec<String>,
}

fn yes() -> bool {
    true
}

/// Page d'un plugin, dessinée par SSHRUST. Pas de champ secret en 0.1 : une page de plugin
/// ne peut pas imiter une invite de mot de passe de SSHRUST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum View {
    Column {
        children: Vec<View>,
    },
    Row {
        children: Vec<View>,
    },
    Card {
        children: Vec<View>,
    },
    Text {
        text: String,
        #[serde(default)]
        style: TextStyle,
    },
    Button {
        id: String,
        label: String,
        #[serde(default)]
        style: ButtonStyle,
        #[serde(default = "yes")]
        enabled: bool,
    },
    Input {
        id: String,
        value: String,
        #[serde(default)]
        placeholder: String,
    },
    Toggle {
        id: String,
        label: String,
        value: bool,
    },
    Select {
        id: String,
        options: Vec<String>,
        #[serde(default)]
        selected: Option<String>,
    },
    Table {
        id: String,
        columns: Vec<String>,
        rows: Vec<TableRow>,
    },
    /// Lignes en police mono, défilées vers le bas (journal).
    Log {
        lines: Vec<String>,
    },
    Badge {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    Divider,
    Space,
    /// Éléments côte à côte qui passent à la ligne quand la place manque (API 0.5).
    Wrap {
        children: Vec<View>,
    },
    /// Éléments empilés sans espace : un texte et sa légende (API 0.5).
    Lines {
        children: Vec<View>,
    },
    /// Barre d'outils (API 0.5) : `start` à gauche passe à la ligne si besoin, `end` à droite.
    Bar {
        start: Vec<View>,
        #[serde(default)]
        end: Vec<View>,
    },
    /// Encadré teinté : sélection en cours, avertissement (API 0.5).
    Notice {
        #[serde(default)]
        tone: Tone,
        children: Vec<View>,
    },
    /// Icône seule (API 0.5).
    Icon {
        icon: Icon,
        #[serde(default)]
        tone: Tone,
    },
    /// Bouton avec icône (API 0.5), événement [`UiEvent::Click`]. `compact` : icône seule, le
    /// libellé devient la bulle d'aide.
    Action {
        id: String,
        icon: Icon,
        label: String,
        #[serde(default)]
        style: ButtonStyle,
        #[serde(default)]
        compact: bool,
        #[serde(default = "yes")]
        enabled: bool,
    },
    /// Pastille d'état avec un point de couleur (API 0.5).
    Status {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// Jauge de 0 à 100 (API 0.5).
    Meter {
        value: u8,
        #[serde(default)]
        tone: Tone,
    },
    /// Petite courbe des dernières valeurs, la plus récente à droite (API 0.5, 120 au plus) ;
    /// l'échelle va de 0 à la plus grande valeur, ou à `max` si elle est plus haute.
    Sparkline {
        values: Vec<u32>,
        #[serde(default)]
        max: u32,
        #[serde(default)]
        tone: Tone,
    },
    /// Rangée d'onglets (API 0.5), événement [`UiEvent::Select`] avec l'`id` de l'onglet.
    Tabs {
        id: String,
        items: Vec<TabItem>,
        selected: String,
    },
    /// Champ de recherche étroit avec une loupe (API 0.5), mêmes événements que `Input`.
    Search {
        id: String,
        value: String,
        #[serde(default)]
        placeholder: String,
    },
    /// Deux colonnes, `side` plus étroite à droite ; l'une sous l'autre quand la place manque
    /// (API 0.5).
    Split {
        main: Vec<View>,
        side: Vec<View>,
    },
    /// Éditeur de texte avec numéros de ligne (API 0.5). SSHRUST garde le texte tapé et envoie
    /// [`UiEvent::Input`] avec le texte entier à chaque modification, [`UiEvent::Submit`] à
    /// Ctrl+S. `value` n'est repris QUE quand `revision` change : chargement, correction
    /// faite par le plugin ; le curseur va alors à `line` (à partir de 1) si elle est donnée.
    Editor {
        id: String,
        value: String,
        revision: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
        #[serde(default)]
        language: Language,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        marks: Vec<EditorMark>,
    },
    /// Tableau dont chaque cellule est un élément (API 0.5). Un clic hors d'un bouton donne
    /// [`UiEvent::Row`]. `check_all` : case de l'en-tête (absente = pas de case).
    Grid {
        id: String,
        columns: Vec<GridColumn>,
        rows: Vec<GridRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check_all: Option<bool>,
    },
}

impl View {
    /// Éléments contenus dans celui-ci (y compris les cellules d'une grille).
    pub fn children(&self) -> Vec<&View> {
        match self {
            Self::Column { children }
            | Self::Row { children }
            | Self::Card { children }
            | Self::Wrap { children }
            | Self::Lines { children }
            | Self::Notice { children, .. } => children.iter().collect(),
            Self::Bar { start, end }
            | Self::Split {
                main: start,
                side: end,
            } => start.iter().chain(end).collect(),
            Self::Grid { rows, .. } => rows.iter().flat_map(|r| &r.cells).collect(),
            _ => Vec::new(),
        }
    }

    /// Nombre d'éléments et profondeur (limites vérifiées par SSHRUST).
    pub fn size(&self) -> (usize, usize) {
        let own = match self {
            Self::Grid { rows, columns, .. } => 1 + rows.len() + columns.len(),
            Self::Tabs { items, .. } => 1 + items.len(),
            Self::Editor { marks, .. } => 1 + marks.len(),
            _ => 1,
        };
        match self {
            Self::Table { rows, .. } => (1 + rows.len(), 1),
            Self::Log { lines } => (1 + lines.len(), 1),
            _ => self
                .children()
                .into_iter()
                .fold((own, 1), |(count, depth), child| {
                    let (c, d) = child.size();
                    (count + c, depth.max(d + 1))
                }),
        }
    }

    /// Plus long texte porté par la page (limite par texte).
    pub fn longest_text(&self) -> usize {
        let many =
            |texts: &mut dyn Iterator<Item = &String>| texts.map(String::len).max().unwrap_or(0);
        let inside = self
            .children()
            .into_iter()
            .map(View::longest_text)
            .max()
            .unwrap_or(0);
        let own = match self {
            Self::Text { text, .. } | Self::Badge { text, .. } | Self::Status { text, .. } => {
                text.len()
            }
            Self::Button { id, label, .. }
            | Self::Toggle { id, label, .. }
            | Self::Action { id, label, .. } => id.len().max(label.len()),
            Self::Input {
                id,
                value,
                placeholder,
            }
            | Self::Search {
                id,
                value,
                placeholder,
            } => id.len().max(value.len()).max(placeholder.len()),
            Self::Editor { id, value, .. } => id.len().max(value.len()),
            Self::Select { id, options, .. } => id.len().max(many(&mut options.iter())),
            Self::Table { id, columns, rows } => id.len().max(many(&mut columns.iter())).max(many(
                &mut rows
                    .iter()
                    .flat_map(|r| std::iter::once(&r.id).chain(&r.cells)),
            )),
            Self::Log { lines } => many(&mut lines.iter()),
            Self::Tabs {
                id,
                items,
                selected,
            } => id
                .len()
                .max(selected.len())
                .max(many(&mut items.iter().flat_map(|i| [&i.id, &i.label]))),
            Self::Grid {
                id, columns, rows, ..
            } => id
                .len()
                .max(many(&mut columns.iter().map(|c| &c.title)))
                .max(many(&mut rows.iter().map(|r| &r.id))),
            _ => 0,
        };
        own.max(inside)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_plain_json() {
        let event = Event::Ui(UiEvent::Click { id: "plus".into() });
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"type":"ui","kind":"click","id":"plus"}"#
        );
        let response: Response = serde_json::from_str(
            r#"{"view":{"type":"column","children":[{"type":"text","text":"Bonjour"},
                {"type":"button","id":"plus","label":"+1"}]},
                "requests":[{"type":"storage_set","key":"n","value":"1"}]}"#,
        )
        .unwrap();
        assert_eq!(response.requests[0].permission(), Some(Permission::Storage));
        assert_eq!(response.view.unwrap().size(), (3, 2));
        assert_eq!(
            serde_json::from_str::<Response>("{}").unwrap(),
            Response::default()
        );
    }

    #[test]
    fn permissions_have_their_manifest_names() {
        for permission in Permission::ALL {
            let json = serde_json::to_string(&permission).unwrap();
            assert_eq!(json, format!("\"{}\"", permission.name()));
        }
        assert!(serde_json::from_str::<Permission>("\"secrets.read\"").is_err());
    }

    #[test]
    fn size_counts_nested_elements() {
        let deep = (0..10).fold(View::Space, |inner, _| View::Column {
            children: vec![inner],
        });
        assert_eq!(deep.size(), (11, 11));
        let table = View::Table {
            id: "t".into(),
            columns: vec!["Nom".into()],
            rows: (0..50)
                .map(|i| TableRow {
                    id: i.to_string(),
                    cells: vec!["x".repeat(i)],
                })
                .collect(),
        };
        assert_eq!(table.size(), (51, 1));
        assert_eq!(table.longest_text(), 49);
    }

    #[test]
    fn new_elements_count_everything_they_hold() {
        let cell = |text: &str| View::Lines {
            children: vec![View::Text {
                text: text.into(),
                style: TextStyle::Strong,
            }],
        };
        let grid = View::Grid {
            id: "g".into(),
            columns: vec![GridColumn {
                title: "Nom".into(),
                width: 1,
            }],
            rows: vec![GridRow {
                id: "a".into(),
                cells: vec![cell("un texte dans une cellule")],
                selected: false,
                checked: Some(true),
            }],
            check_all: None,
        };
        // Grille + colonne + ligne + Lines + Text : une cellule ne peut pas échapper aux limites.
        assert_eq!(grid.size(), (5, 3));
        assert_eq!(grid.longest_text(), 25);
        let bar = View::Bar {
            start: vec![View::Space],
            end: vec![grid],
        };
        assert_eq!(bar.size(), (7, 4));
        let json = serde_json::to_string(&bar).unwrap();
        assert_eq!(serde_json::from_str::<View>(&json).unwrap(), bar);
    }

    #[test]
    fn stack_files_have_their_own_permission_and_count_in_the_limits() {
        let read = Request::StackRead {
            id: "r".into(),
            host: 3,
            project: "web".into(),
            file: "/srv/web/compose.yml".into(),
        };
        assert_eq!(read.permission(), Some(Permission::DockerFiles));
        assert_eq!(read.docker_host(), Some(3));
        // Une demande compose écrite pour l'API 0.3 garde son sens.
        let old: Request = serde_json::from_str(
            r#"{"type":"docker_compose","id":"u","host":3,"action":"up","project":"web"}"#,
        )
        .unwrap();
        assert!(matches!(
            &old,
            Request::DockerCompose { options, live: false, draft: None, .. } if options.is_empty()
        ));
        let split = View::Split {
            main: vec![View::Editor {
                id: "e".into(),
                value: "x".repeat(300),
                revision: 1,
                line: None,
                language: Language::Yaml,
                marks: vec![EditorMark {
                    line: 1,
                    tone: Tone::Error,
                }],
            }],
            side: vec![View::Space],
        };
        assert_eq!(split.size(), (4, 2));
        assert_eq!(split.longest_text(), 300);
    }

    #[test]
    fn a_timer_needs_no_permission() {
        let timer = Request::Timer {
            id: "t".into(),
            seconds: 5,
        };
        assert_eq!(timer.permission(), None);
        assert_eq!(
            serde_json::from_str::<View>(
                r#"{"type":"action","id":"x","icon":"chevron_down","label":"Plus"}"#
            )
            .unwrap(),
            View::Action {
                id: "x".into(),
                icon: Icon::ChevronDown,
                label: "Plus".into(),
                style: ButtonStyle::Secondary,
                compact: false,
                enabled: true,
            }
        );
    }
}
