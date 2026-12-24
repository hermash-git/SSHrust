//! Protocole des plugins SSHRUST, version 0.3 (INSTABLE : peut changer jusqu'à la 1.0). Un
//! plugin écrit pour la 0.1 ou la 0.2 est toujours accepté (la 0.2 ajoute Docker, la 0.3
//! `docker compose` et « Shell dans le conteneur »).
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
pub const API: &str = "0.4";
/// Versions acceptées dans un manifeste.
pub const SUPPORTED_APIS: [&str; 4] = ["0.1", "0.2", "0.3", "0.4"];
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
    pub const ALL: [Permission; 5] = [
        Self::HostsRead,
        Self::Storage,
        Self::Docker,
        Self::TailscaleRead,
        Self::HostsPropose,
    ];

    /// Nom écrit dans le manifeste.
    pub fn name(self) -> &'static str {
        match self {
            Self::HostsRead => "hosts.read",
            Self::Storage => "storage",
            Self::Docker => "docker",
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
    /// Morceau d'un flux [`Request::DockerStream`] (journaux, statistiques).
    DockerData { id: String, data: String },
    /// Fin d'une demande Docker : `error` absent = fin normale d'un flux ; présent = échec
    /// (connexion, socket refusé, réponse trop grande…), pour une demande simple aussi.
    DockerEnd {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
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
    /// [`Event::DockerEnd`]) : journaux avec `follow=1`, statistiques.
    DockerStream { id: String, host: u64, path: String },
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
}

impl Request {
    /// Permission nécessaire.
    pub fn permission(&self) -> Permission {
        match self {
            Self::Hosts => Permission::HostsRead,
            Self::StorageGet { .. } | Self::StorageSet { .. } => Permission::Storage,
            Self::Docker { .. }
            | Self::DockerStream { .. }
            | Self::DockerCancel { .. }
            | Self::DockerCompose { .. }
            | Self::DockerShell { .. } => Permission::Docker,
            Self::TailscaleStatus { .. } => Permission::TailscaleRead,
            Self::ProposeHosts { .. } => Permission::HostsPropose,
        }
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
            Self::TailscaleStatus { .. } => "tailscale_status",
            Self::ProposeHosts { .. } => "propose_hosts",
        }
    }

    /// Hôte visé par une demande Docker.
    pub fn docker_host(&self) -> Option<u64> {
        match self {
            Self::Docker { host, .. }
            | Self::DockerStream { host, .. }
            | Self::DockerCompose { host, .. }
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
}

/// Style d'un bouton.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    Primary,
    #[default]
    Secondary,
    Danger,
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
}

impl View {
    /// Nombre d'éléments et profondeur (limites vérifiées par SSHRUST).
    pub fn size(&self) -> (usize, usize) {
        match self {
            Self::Column { children } | Self::Row { children } | Self::Card { children } => {
                children.iter().fold((1, 1), |(count, depth), child| {
                    let (c, d) = child.size();
                    (count + c, depth.max(d + 1))
                })
            }
            Self::Table { rows, .. } => (1 + rows.len(), 1),
            Self::Log { lines } => (1 + lines.len(), 1),
            _ => (1, 1),
        }
    }

    /// Plus long texte porté par la page (limite par texte).
    pub fn longest_text(&self) -> usize {
        let many =
            |texts: &mut dyn Iterator<Item = &String>| texts.map(String::len).max().unwrap_or(0);
        match self {
            Self::Column { children } | Self::Row { children } | Self::Card { children } => {
                children.iter().map(View::longest_text).max().unwrap_or(0)
            }
            Self::Text { text, .. } | Self::Badge { text, .. } => text.len(),
            Self::Button { id, label, .. } | Self::Toggle { id, label, .. } => {
                id.len().max(label.len())
            }
            Self::Input {
                id,
                value,
                placeholder,
            } => id.len().max(value.len()).max(placeholder.len()),
            Self::Select { id, options, .. } => id.len().max(many(&mut options.iter())),
            Self::Table { id, columns, rows } => id.len().max(many(&mut columns.iter())).max(many(
                &mut rows
                    .iter()
                    .flat_map(|r| std::iter::once(&r.id).chain(&r.cells)),
            )),
            Self::Log { lines } => many(&mut lines.iter()),
            Self::Divider | Self::Space => 0,
        }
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
        assert_eq!(response.requests[0].permission(), Permission::Storage);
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
}
