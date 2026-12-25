//! Plugin Docker de SSHRUST (étapes 28b et 28c) : conteneurs, images, volumes, réseaux et
//! projets compose des hôtes où l'utilisateur a permis Docker, shell dans un conteneur.
//!
//! Le plugin ne voit ni adresse ni secret : il envoie des requêtes de l'API Docker Engine
//! (méthode, chemin, corps) que SSHRUST vérifie puis fait passer par SA connexion SSH. Tout ce
//! qui vient du serveur (noms, identifiants) est revérifié avant d'entrer dans un chemin.

mod containers;

use std::collections::BTreeMap;

use serde_json::Value;
use sshrust_plugin_sdk::Plugin;
use sshrust_plugin_sdk::api::{
    ButtonStyle, ComposeAction, Event, Icon, Permission, Request, Response, TabItem, TableRow,
    TextStyle, Tone, UiEvent, View,
};
use sshrust_plugin_sdk::view::{button, card, column, muted, row, table, text};

/// Lignes de journal gardées à l'écran.
pub const MAX_LOG_LINES: usize = 500;
/// Lignes demandées au démarrage d'un suivi de journal.
pub const LOG_TAIL: u32 = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Containers,
    Images,
    Volumes,
    Networks,
    Compose,
}

impl Tab {
    const ALL: [Tab; 5] = [
        Self::Containers,
        Self::Images,
        Self::Volumes,
        Self::Networks,
        Self::Compose,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Containers => "tab-containers",
            Self::Images => "tab-images",
            Self::Volumes => "tab-volumes",
            Self::Networks => "tab-networks",
            Self::Compose => "tab-compose",
        }
    }
}

/// Conteneur tel que listé par `GET /containers/json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
    /// Projet compose (étiquette `com.docker.compose.project`), vide sans projet.
    pub project: String,
}

/// Projet listé par `docker compose ls --all --format json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub status: String,
    /// Fichiers compose (chemins absolus seulement).
    pub files: Vec<String>,
}

/// Ce qui est affiché à droite du tableau des conteneurs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    pub id: String,
    /// Suppression demandée : le bouton devient « Confirmer ».
    pub confirm_remove: bool,
    pub logs: Vec<String>,
    /// Suivi de journal en cours (identifiant de la demande).
    pub following: Option<String>,
    /// Fin de ligne reçue sans saut de ligne (attend la suite).
    pub partial: String,
    pub stats: Option<String>,
    /// Dernier état connu (la liste peut ne plus le montrer).
    pub known: Option<Container>,
}

#[derive(Debug, Default)]
pub struct DockerPlugin {
    english: bool,
    granted: Vec<Permission>,
    /// Hôtes où Docker est permis (ordre de SSHRUST) et leurs noms quand on les connaît.
    hosts: Vec<u64>,
    names: BTreeMap<u64, String>,
    host: Option<u64>,
    tab: Tab,
    version: Option<String>,
    containers: Vec<Container>,
    /// Recherche, filtres, cases, relevés et actions de la liste des conteneurs.
    list: containers::List,
    images: Vec<TableRow>,
    volumes: Vec<TableRow>,
    networks: Vec<TableRow>,
    projects: Vec<Project>,
    /// Sortie de la dernière commande compose (affichée sous le projet).
    compose_log: Vec<String>,
    /// Ligne choisie dans les tableaux images, volumes, réseaux (suppression confirmée).
    selected: Option<String>,
    confirm_remove: bool,
    detail: Option<Detail>,
    /// Requête en cours par usage : une réponse plus ancienne est ignorée.
    waiting: BTreeMap<&'static str, String>,
    seq: u64,
    error: Option<String>,
    /// La prochaine lecture de la liste n'efface pas l'erreur affichée.
    keep_error: bool,
    notice: Option<String>,
}

impl DockerPlugin {
    fn tr<'a>(&self, fr: &'a str, en: &'a str) -> &'a str {
        if self.english { en } else { fr }
    }

    fn can(&self, permission: Permission) -> bool {
        self.granted.contains(&permission)
    }

    fn host_name(&self, id: u64) -> String {
        self.names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("#{id}"))
    }

    /// Nouvelle requête : son identifiant remplace la précédente du même usage.
    fn call(&mut self, purpose: &'static str, method: &str, path: String) -> Option<Request> {
        self.call_with(purpose, method, path, None)
    }

    fn call_with(
        &mut self,
        purpose: &'static str,
        method: &str,
        path: String,
        body: Option<String>,
    ) -> Option<Request> {
        let host = self.host?;
        self.seq += 1;
        let id = format!("{purpose}-{}", self.seq);
        self.waiting.insert(purpose, id.clone());
        Some(Request::Docker {
            id,
            host,
            method: method.into(),
            path,
            body,
        })
    }

    /// `docker compose` : SSHRUST vérifie le projet et les fichiers et protège les arguments.
    fn compose(
        &mut self,
        purpose: &'static str,
        action: ComposeAction,
        project: Option<&Project>,
    ) -> Option<Request> {
        let host = self.host?;
        self.seq += 1;
        let id = format!("{purpose}-{}", self.seq);
        self.waiting.insert(purpose, id.clone());
        Some(Request::DockerCompose {
            id,
            host,
            action,
            project: project.map(|p| p.name.clone()),
            files: project.map(|p| p.files.clone()).unwrap_or_default(),
        })
    }

    /// Action sur le projet choisi (`down` en deux clics : il supprime les conteneurs).
    fn compose_action(&mut self, action: &str) -> Vec<Request> {
        let Some(project) = self
            .selected
            .as_ref()
            .and_then(|name| self.projects.iter().find(|p| &p.name == name))
            .cloned()
        else {
            return Vec::new();
        };
        let action = match action {
            "compose-up" => ComposeAction::Up,
            "compose-restart" => ComposeAction::Restart,
            "compose-pull" => ComposeAction::Pull,
            "compose-down" => {
                if !self.confirm_remove {
                    self.confirm_remove = true;
                    return Vec::new();
                }
                ComposeAction::Down
            }
            _ => return Vec::new(),
        };
        self.confirm_remove = false;
        self.compose_log.clear();
        self.notice = Some(self.tr("En cours…", "Running…").into());
        self.compose("compose", action, Some(&project))
            .into_iter()
            .collect()
    }

    /// Fin d'une commande compose.
    fn on_output(
        &mut self,
        id: &str,
        status: Option<u32>,
        stdout: &str,
        stderr: &str,
    ) -> Vec<Request> {
        let Some(purpose) = self.purpose_of(id) else {
            return Vec::new();
        };
        if status != Some(0) {
            self.notice = None;
            self.error = Some(format!(
                "docker compose : {} {}",
                self.tr("code", "exit code"),
                status.map_or_else(|| "?".to_owned(), |s| s.to_string())
            ));
            self.compose_log = lines_of(stderr, stdout);
            return Vec::new();
        }
        self.error = None;
        match purpose {
            "list" => {
                let json: Value = serde_json::from_str(stdout).unwrap_or(Value::Null);
                self.projects = projects(&json);
                Vec::new()
            }
            "compose" => {
                self.notice = Some(self.tr("Fait.", "Done.").into());
                // compose écrit sa progression sur la sortie d'erreur.
                self.compose_log = lines_of(stderr, stdout);
                self.refresh()
            }
            _ => Vec::new(),
        }
    }

    /// Usage d'une réponse, seulement si c'est la dernière demandée pour cet usage.
    fn purpose_of(&mut self, id: &str) -> Option<&'static str> {
        let purpose = self
            .waiting
            .iter()
            .find(|(_, waited)| waited.as_str() == id)
            .map(|(purpose, _)| *purpose)?;
        self.waiting.remove(purpose);
        Some(purpose)
    }

    fn refresh(&mut self) -> Vec<Request> {
        let path = match self.tab {
            Tab::Containers => "/containers/json?all=1".into(),
            Tab::Images => "/images/json".into(),
            Tab::Volumes => "/volumes".into(),
            Tab::Networks => "/networks".into(),
            Tab::Compose => {
                let mut requests: Vec<Request> = self
                    .compose("list", ComposeAction::Ls, None)
                    .into_iter()
                    .collect();
                if self.version.is_none() {
                    requests.extend(self.call("version", "GET", "/version".into()));
                }
                return requests;
            }
        };
        let mut requests: Vec<Request> = self.call("list", "GET", path).into_iter().collect();
        if self.version.is_none() {
            requests.extend(self.call("version", "GET", "/version".into()));
        }
        requests
    }

    fn stop_following(&mut self) -> Vec<Request> {
        let Some(detail) = &mut self.detail else {
            return Vec::new();
        };
        match detail.following.take() {
            Some(id) => vec![Request::DockerCancel { id }],
            None => Vec::new(),
        }
    }

    /// Choix d'un hôte : tout ce qui concernait le précédent est oublié.
    fn choose_host(&mut self, host: Option<u64>) -> Vec<Request> {
        let mut requests = self.stop_following();
        self.host = host;
        self.version = None;
        self.containers.clear();
        self.list.reset();
        self.images.clear();
        self.volumes.clear();
        self.networks.clear();
        self.projects.clear();
        self.compose_log.clear();
        self.detail = None;
        self.selected = None;
        self.confirm_remove = false;
        self.waiting.clear();
        self.error = None;
        self.notice = None;
        if let Some(host) = host {
            if self.can(Permission::Storage) {
                requests.push(Request::StorageSet {
                    key: "host".into(),
                    value: Some(host.to_string()),
                });
            }
            requests.extend(self.refresh());
        }
        requests
    }

    fn open_container(&mut self, id: String) -> Vec<Request> {
        self.list.hide();
        let mut requests = self.stop_following();
        let known = self.containers.iter().find(|c| c.id == id).cloned();
        self.detail = Some(Detail {
            id: id.clone(),
            known,
            ..Detail::default()
        });
        requests.extend(self.follow_logs(&id));
        requests
    }

    fn follow_logs(&mut self, id: &str) -> Option<Request> {
        let host = self.host?;
        self.seq += 1;
        let stream = format!("logs-{}", self.seq);
        let detail = self.detail.as_mut()?;
        detail.logs.clear();
        detail.partial.clear();
        detail.following = Some(stream.clone());
        Some(Request::DockerStream {
            id: stream,
            host,
            path: format!(
                "/containers/{id}/logs?follow=1&stdout=1&stderr=1&tail={LOG_TAIL}&timestamps=0"
            ),
        })
    }

    fn container_action(&mut self, action: &str) -> Vec<Request> {
        let Some(id) = self.detail.as_ref().map(|d| d.id.clone()) else {
            return Vec::new();
        };
        match action {
            "start" | "stop" | "restart" => {
                if let Some(detail) = &mut self.detail {
                    detail.stats = None;
                    detail.confirm_remove = false;
                }
                self.call("action", "POST", format!("/containers/{id}/{action}"))
                    .into_iter()
                    .collect()
            }
            "remove" => {
                let detail = self.detail.as_mut().expect("detail");
                if !detail.confirm_remove {
                    detail.confirm_remove = true;
                    return Vec::new();
                }
                self.call("remove", "DELETE", format!("/containers/{id}"))
                    .into_iter()
                    .collect()
            }
            "stats" => self
                .call(
                    "stats",
                    "GET",
                    format!("/containers/{id}/stats?stream=false"),
                )
                .into_iter()
                .collect(),
            "logs" => self.follow_logs(&id).into_iter().collect(),
            "shell" => self
                .containers
                .iter()
                .find(|c| c.id == id)
                .or(self.detail.as_ref().and_then(|d| d.known.as_ref()))
                .map(|c| self.shell(c))
                .unwrap_or_default(),
            "logs-stop" => self.stop_following(),
            _ => Vec::new(),
        }
    }

    /// Suppression d'une image, d'un volume ou d'un réseau (deux clics).
    fn remove_selected(&mut self) -> Vec<Request> {
        let Some(name) = self.selected.clone() else {
            return Vec::new();
        };
        if !self.confirm_remove {
            self.confirm_remove = true;
            return Vec::new();
        }
        self.confirm_remove = false;
        let path = match self.tab {
            Tab::Images => format!("/images/{name}"),
            Tab::Volumes => format!("/volumes/{name}"),
            Tab::Networks => format!("/networks/{name}"),
            Tab::Containers | Tab::Compose => return Vec::new(),
        };
        self.call("remove", "DELETE", path).into_iter().collect()
    }

    fn on_ui(&mut self, event: UiEvent) -> Vec<Request> {
        if let Some(requests) = self.list_ui(&event) {
            return requests;
        }
        match event {
            UiEvent::Select { id, value } if id == "tab" => {
                let Some(tab) = Tab::ALL.into_iter().find(|t| t.id() == value) else {
                    return Vec::new();
                };
                let mut requests = self.stop_following();
                self.list.hide();
                self.tab = tab;
                self.detail = None;
                self.selected = None;
                self.confirm_remove = false;
                self.compose_log.clear();
                self.notice = None;
                requests.extend(self.refresh());
                requests
            }
            UiEvent::Select { id, value } if id == "host" => {
                let host = self
                    .hosts
                    .iter()
                    .copied()
                    .find(|h| self.host_name(*h) == value);
                self.choose_host(host)
            }
            UiEvent::Click { id } => {
                self.notice = None;
                match id.as_str() {
                    "refresh" => {
                        self.error = None;
                        self.list.stop_round();
                        self.refresh()
                    }
                    "close" => {
                        let mut requests = self.stop_following();
                        self.detail = None;
                        requests.extend(self.refresh());
                        requests
                    }
                    "remove-selected" => self.remove_selected(),
                    action if action.starts_with("compose-") => self.compose_action(action),
                    "cancel-remove" => {
                        self.confirm_remove = false;
                        if let Some(detail) = &mut self.detail {
                            detail.confirm_remove = false;
                        }
                        Vec::new()
                    }
                    action => self.container_action(action),
                }
            }
            UiEvent::Row { id, row } => {
                // Un identifiant venu du serveur n'entre dans un chemin que s'il est sûr.
                if !is_safe_name(&row) {
                    return Vec::new();
                }
                self.confirm_remove = false;
                if id.starts_with("group:") {
                    self.open_container(row)
                } else {
                    if id == "projects" {
                        self.compose_log.clear();
                    }
                    self.selected = Some(row);
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    }

    fn on_reply(&mut self, id: String, status: u16, body: String) -> Vec<Request> {
        let Some(purpose) = self.purpose_of(&id) else {
            return Vec::new();
        };
        if !(200..300).contains(&status) && status != 304 {
            self.error = Some(format!("HTTP {status} : {}", daemon_message(&body)));
            self.notice = None;
            self.confirm_remove = false;
            if let Some(detail) = &mut self.detail {
                detail.confirm_remove = false;
            }
            return Vec::new();
        }
        let json: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        match purpose {
            "version" => {
                self.version = Some(format!(
                    "Docker {} · API {}",
                    json["Version"].as_str().unwrap_or("?"),
                    json["ApiVersion"].as_str().unwrap_or("?")
                ));
                Vec::new()
            }
            "list" => {
                if !std::mem::take(&mut self.keep_error) {
                    self.error = None;
                }
                match self.tab {
                    Tab::Containers => {
                        self.containers = containers(&json);
                        if let Some(detail) = &mut self.detail
                            && let Some(found) = self.containers.iter().find(|c| c.id == detail.id)
                        {
                            detail.known = Some(found.clone());
                        }
                        return self.list_read();
                    }
                    Tab::Images => self.images = images(&json),
                    Tab::Volumes => self.volumes = volumes(&json),
                    Tab::Networks => self.networks = networks(&json),
                    Tab::Compose => {}
                }
                Vec::new()
            }
            "stats" => {
                if let Some(detail) = &mut self.detail {
                    detail.stats = Some(stats_line(&json));
                }
                Vec::new()
            }
            "action" => {
                self.error = None;
                self.notice = Some(self.tr("Fait.", "Done.").into());
                self.refresh()
            }
            "remove" => {
                self.error = None;
                let mut requests = self.stop_following();
                self.notice = Some(self.tr("Supprimé.", "Removed.").into());
                self.detail = None;
                self.selected = None;
                requests.extend(self.refresh());
                requests
            }
            _ => Vec::new(),
        }
    }

    fn on_data(&mut self, id: &str, data: &str) {
        let Some(detail) = &mut self.detail else {
            return;
        };
        if detail.following.as_deref() != Some(id) {
            return;
        }
        let mut text = std::mem::take(&mut detail.partial);
        text.push_str(data);
        let mut lines: Vec<&str> = text.split('\n').collect();
        detail.partial = lines.pop().unwrap_or_default().to_owned();
        detail.logs.extend(
            lines
                .into_iter()
                .map(|l| l.trim_end_matches('\r').to_owned()),
        );
        let extra = detail.logs.len().saturating_sub(MAX_LOG_LINES);
        detail.logs.drain(..extra);
    }

    fn on_end(&mut self, id: &str, error: Option<String>) {
        if let Some(detail) = &mut self.detail
            && detail.following.as_deref() == Some(id)
        {
            detail.following = None;
            if !detail.partial.is_empty() {
                let last = std::mem::take(&mut detail.partial);
                detail.logs.push(last);
            }
            if let Some(error) = &error {
                detail.logs.push(format!("[{error}]"));
            }
            return;
        }
        // Demande simple qui a échoué (connexion, socket refusé…).
        if self.purpose_of(id).is_some()
            && let Some(error) = error
        {
            self.error = Some(error);
        }
    }

    fn view(&self) -> View {
        // Pas de titre : l’en-tête de SSHRUST porte déjà le nom du plugin.
        let mut page = Vec::new();
        if !self.can(Permission::Docker) || self.hosts.is_empty() {
            page.push(text(
                self.tr(
                    "Aucun hôte où Docker est permis. Dans la page Plugins, carte « Docker » : activez la permission Docker puis cochez les hôtes voulus.",
                    "No host where Docker is allowed. In the Plugins page, \u{201c}Docker\u{201d} card: turn the Docker permission on, then tick the hosts you want.",
                ),
                TextStyle::Warning,
            ));
            return column(page);
        }
        let names: Vec<String> = self.hosts.iter().map(|h| self.host_name(*h)).collect();
        let mut top = vec![
            muted(self.tr("Hôte", "Host")),
            View::Select {
                id: "host".into(),
                options: names,
                selected: self.host.map(|h| self.host_name(h)),
            },
        ];
        if let Some(version) = &self.version {
            top.push(View::Badge {
                text: version.clone(),
                tone: Tone::Success,
            });
        }
        if self.host.is_some() {
            top.push(View::Action {
                id: "refresh".into(),
                icon: Icon::Refresh,
                label: self.tr("Actualiser", "Refresh").into(),
                style: ButtonStyle::Secondary,
                compact: true,
                enabled: true,
            });
        }
        // À côté de l'hôte : le message ne décale pas la page quand il apparaît.
        if let Some(notice) = &self.notice {
            top.push(text(notice.clone(), TextStyle::Success));
        }
        page.push(row(top));
        let Some(_) = self.host else {
            page.push(muted(self.tr(
                "Choisissez un hôte : SSHRUST s'y connecte (clé d'hôte et mot de passe comme pour un terminal).",
                "Choose a host: SSHRUST connects to it (host key and password as for a terminal).",
            )));
            return column(page);
        };
        let tabs = Tab::ALL.into_iter().map(|tab| {
            let (label, icon) = match tab {
                Tab::Containers => (self.tr("Conteneurs", "Containers"), Icon::Container),
                Tab::Images => ("Images", Icon::Layers),
                Tab::Volumes => ("Volumes", Icon::Disk),
                Tab::Networks => (self.tr("Réseaux", "Networks"), Icon::Network),
                Tab::Compose => ("Compose", Icon::Folder),
            };
            TabItem {
                id: tab.id().into(),
                label: label.into(),
                icon: Some(icon),
                count: None,
            }
        });
        page.push(View::Tabs {
            id: "tab".into(),
            items: tabs.collect(),
            selected: self.tab.id().into(),
        });
        if let Some(error) = &self.error {
            page.push(text(error.clone(), TextStyle::Error));
        }
        match self.tab {
            Tab::Containers => page.extend(self.containers_view()),
            Tab::Compose => page.extend(self.compose_view()),
            tab => page.extend(self.other_view(tab)),
        }
        column(page)
    }

    /// La fiche remplace la liste (« Retour » pour revenir).
    fn containers_view(&self) -> Vec<View> {
        match &self.detail {
            Some(detail) => vec![self.detail_view(detail)],
            None => self.list_view(),
        }
    }

    fn detail_view(&self, detail: &Detail) -> View {
        let container = self
            .containers
            .iter()
            .find(|c| c.id == detail.id)
            .or(detail.known.as_ref());
        let name = container.map_or_else(|| short(&detail.id).to_owned(), |c| c.name.clone());
        let running = container.is_some_and(|c| c.state == "running");
        let (state, tone) = container.map_or(("?".into(), Tone::Neutral), |c| self.state_of(c));
        let head = vec![
            View::Action {
                id: "close".into(),
                icon: Icon::Back,
                label: self.tr("Retour à la liste", "Back to the list").into(),
                style: ButtonStyle::Secondary,
                compact: true,
                enabled: true,
            },
            text(name, TextStyle::Title),
            View::Status { text: state, tone },
            text(short(&detail.id), TextStyle::MonoCaption),
        ];
        let mut actions = Vec::new();
        if running {
            actions.push(button(
                "shell",
                self.tr("Shell", "Shell"),
                ButtonStyle::Primary,
            ));
            actions.push(button(
                "stop",
                self.tr("Arrêter", "Stop"),
                ButtonStyle::Secondary,
            ));
            actions.push(button(
                "restart",
                self.tr("Redémarrer", "Restart"),
                ButtonStyle::Secondary,
            ));
            actions.push(button(
                "stats",
                self.tr("Statistiques", "Statistics"),
                ButtonStyle::Secondary,
            ));
        } else {
            actions.push(button(
                "start",
                self.tr("Démarrer", "Start"),
                ButtonStyle::Primary,
            ));
        }
        if detail.confirm_remove {
            actions.push(button(
                "remove",
                self.tr("Confirmer la suppression", "Confirm removal"),
                ButtonStyle::Danger,
            ));
            actions.push(button(
                "cancel-remove",
                self.tr("Annuler", "Cancel"),
                ButtonStyle::Secondary,
            ));
        } else {
            actions.push(button(
                "remove",
                self.tr("Supprimer", "Remove"),
                ButtonStyle::Danger,
            ));
        }
        let mut children = vec![row(head), row(actions)];
        if detail.confirm_remove {
            children.push(text(
                if running {
                    self.tr(
                        "Le conteneur est en marche : arrêtez-le d'abord (Docker refuse de supprimer un conteneur en marche).",
                        "The container is running: stop it first (Docker refuses to remove a running container).",
                    )
                } else {
                    self.tr(
                        "Le conteneur et ses données hors volumes seront supprimés.",
                        "The container and its data outside volumes will be removed.",
                    )
                },
                TextStyle::Warning,
            ));
        }
        if let Some(stats) = &detail.stats {
            children.push(text(stats.clone(), TextStyle::Mono));
        }
        let follow = if detail.following.is_some() {
            button(
                "logs-stop",
                self.tr("Arrêter le suivi", "Stop following"),
                ButtonStyle::Secondary,
            )
        } else {
            button(
                "logs",
                self.tr("Suivre le journal", "Follow the log"),
                ButtonStyle::Secondary,
            )
        };
        children.push(row(vec![
            muted(format!(
                "{} ({} {})",
                self.tr("Journal", "Log"),
                detail.logs.len(),
                self.tr("lignes", "lines")
            )),
            follow,
        ]));
        children.push(View::Log {
            lines: detail.logs.clone(),
        });
        card(children)
    }

    fn compose_view(&self) -> Vec<View> {
        let mut out = Vec::new();
        if self.projects.is_empty() {
            out.push(muted(if self.waiting.contains_key("list") {
                self.tr("Chargement…", "Loading…")
            } else {
                self.tr(
                    "Aucun projet compose (ou `docker compose` absent du serveur).",
                    "No compose project (or `docker compose` missing on the server).",
                )
            }));
            if !self.compose_log.is_empty() {
                out.push(View::Log {
                    lines: self.compose_log.clone(),
                });
            }
            return out;
        }
        let rows = self
            .projects
            .iter()
            .map(|p| TableRow {
                id: p.name.clone(),
                cells: vec![p.name.clone(), p.status.clone(), p.files.join(", ")],
            })
            .collect();
        let columns = [
            self.tr("Projet", "Project"),
            self.tr("État", "Status"),
            self.tr("Fichiers", "Files"),
        ];
        out.push(table("projects", &columns, rows));
        let Some(project) = self
            .selected
            .as_ref()
            .and_then(|name| self.projects.iter().find(|p| &p.name == name))
        else {
            return out;
        };
        let busy = self.waiting.contains_key("compose");
        let mut actions = vec![text(project.name.clone(), TextStyle::Title)];
        if busy {
            actions.push(muted(self.tr("Commande en cours…", "Command running…")));
        } else if self.confirm_remove {
            actions.push(button(
                "compose-down",
                self.tr("Confirmer l'arrêt (down)", "Confirm down"),
                ButtonStyle::Danger,
            ));
            actions.push(button(
                "cancel-remove",
                self.tr("Annuler", "Cancel"),
                ButtonStyle::Secondary,
            ));
        } else {
            actions.push(button(
                "compose-up",
                self.tr("Démarrer (up -d)", "Start (up -d)"),
                ButtonStyle::Primary,
            ));
            actions.push(button(
                "compose-restart",
                self.tr("Redémarrer", "Restart"),
                ButtonStyle::Secondary,
            ));
            actions.push(button(
                "compose-pull",
                self.tr("Mettre à jour les images", "Pull images"),
                ButtonStyle::Secondary,
            ));
            actions.push(button(
                "compose-down",
                self.tr("Arrêter et supprimer (down)", "Stop and remove (down)"),
                ButtonStyle::Danger,
            ));
        }
        let mut children = vec![row(actions)];
        if self.confirm_remove {
            children.push(text(
                self.tr(
                    "Les conteneurs et réseaux du projet seront supprimés (les volumes sont gardés).",
                    "The containers and networks of the project will be removed (volumes are kept).",
                ),
                TextStyle::Warning,
            ));
        }
        if !project.files.is_empty() {
            children.push(muted(project.files.join("\n")));
        }
        if !self.compose_log.is_empty() {
            children.push(View::Log {
                lines: self.compose_log.clone(),
            });
        }
        out.push(card(children));
        out
    }

    fn other_view(&self, tab: Tab) -> Vec<View> {
        let (rows, columns, id) = match tab {
            Tab::Images => (
                &self.images,
                vec![
                    self.tr("Dépôt:étiquette", "Repository:tag"),
                    "ID",
                    self.tr("Taille", "Size"),
                ],
                "images",
            ),
            Tab::Volumes => (
                &self.volumes,
                vec![
                    self.tr("Nom", "Name"),
                    "Driver",
                    self.tr("Emplacement", "Mount point"),
                ],
                "volumes",
            ),
            _ => (
                &self.networks,
                vec![self.tr("Nom", "Name"), "Driver", self.tr("Portée", "Scope")],
                "networks",
            ),
        };
        let mut out = Vec::new();
        if rows.is_empty() {
            out.push(muted(if self.waiting.contains_key("list") {
                self.tr("Chargement…", "Loading…")
            } else {
                self.tr("Rien ici.", "Nothing here.")
            }));
            return out;
        }
        out.push(table(id, &columns, rows.clone()));
        if let Some(selected) = &self.selected {
            let label = rows
                .iter()
                .find(|r| &r.id == selected)
                .and_then(|r| r.cells.first().cloned())
                .unwrap_or_else(|| short(selected).to_owned());
            let mut actions = vec![text(label, TextStyle::Body)];
            if self.confirm_remove {
                actions.push(button(
                    "remove-selected",
                    self.tr("Confirmer la suppression", "Confirm removal"),
                    ButtonStyle::Danger,
                ));
                actions.push(button(
                    "cancel-remove",
                    self.tr("Annuler", "Cancel"),
                    ButtonStyle::Secondary,
                ));
            } else {
                actions.push(button(
                    "remove-selected",
                    self.tr("Supprimer", "Remove"),
                    ButtonStyle::Danger,
                ));
            }
            out.push(card(vec![row(actions)]));
        }
        out
    }
}

impl Plugin for DockerPlugin {
    fn handle(&mut self, event: Event) -> Response {
        let requests = match event {
            Event::Init {
                lang,
                granted,
                docker_hosts,
                ..
            } => {
                self.english = lang != "fr";
                self.granted = granted;
                self.hosts = docker_hosts;
                let mut requests = Vec::new();
                if self.can(Permission::HostsRead) {
                    requests.push(Request::Hosts);
                }
                if self.can(Permission::Storage) {
                    requests.push(Request::StorageGet { key: "host".into() });
                }
                // Un seul hôte : choisi d'office (la connexion attend l'ouverture de la page).
                if self.hosts.len() == 1 {
                    self.host = self.hosts.first().copied();
                }
                requests
            }
            Event::Open { .. } => {
                if self.host.is_some() && self.waiting.is_empty() {
                    self.refresh()
                } else {
                    Vec::new()
                }
            }
            Event::Hosts { hosts } => {
                self.names = hosts
                    .into_iter()
                    .filter(|h| self.hosts.contains(&h.id))
                    .map(|h| (h.id, h.name))
                    .collect();
                Vec::new()
            }
            Event::Stored { key, value } if key == "host" => {
                let remembered = value.and_then(|v| v.parse().ok());
                if self.host.is_none()
                    && let Some(host) = remembered.filter(|h| self.hosts.contains(h))
                {
                    self.host = Some(host);
                }
                Vec::new()
            }
            Event::Ui(ui) => self.on_ui(ui),
            Event::DockerReply { id, status, body } => {
                match self.list_reply(&id, Ok((status, &body))) {
                    Some((requests, false)) => return quiet(requests),
                    Some((requests, true)) => requests,
                    None => self.on_reply(id, status, body),
                }
            }
            Event::DockerOutput {
                id,
                status,
                stdout,
                stderr,
                ..
            } => self.on_output(&id, status, &stdout, &stderr),
            Event::DockerData { id, data } => {
                self.on_data(&id, &data);
                Vec::new()
            }
            Event::DockerEnd { id, error } => {
                match self.list_reply(&id, Err(error.as_deref().unwrap_or("?"))) {
                    Some((requests, false)) => return quiet(requests),
                    Some((requests, true)) => requests,
                    None => {
                        self.on_end(&id, error);
                        Vec::new()
                    }
                }
            }
            Event::Timer { id } => self.on_timer(&id),
            Event::Refused { request, reason } => {
                self.error = Some(format!("{request}: {reason}"));
                Vec::new()
            }
            _ => Vec::new(),
        };
        Response {
            view: Some(self.view()),
            requests,
            ..Default::default()
        }
    }
}

sshrust_plugin_sdk::plugin!(DockerPlugin);

/// Réponse qui laisse la page telle quelle.
fn quiet(requests: Vec<Request>) -> Response {
    Response {
        requests,
        ..Default::default()
    }
}

/// Nom de projet compose tel que Docker l'accepte (`[a-z0-9][a-z0-9_-]*`, 128 au plus) :
/// SSHRUST refuserait les autres.
pub fn is_project_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 128
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Nom ou id de conteneur accepté par SSHRUST pour `docker_shell`.
pub fn is_container_ref(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 128
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Projets de `docker compose ls --format json` (`Name`, `Status`, `ConfigFiles` séparés
/// par des virgules) ; noms invalides et chemins non absolus écartés.
pub fn projects(json: &Value) -> Vec<Project> {
    json.as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let name = p["Name"].as_str()?.to_owned();
            if !is_project_name(&name) {
                return None;
            }
            let files = p["ConfigFiles"]
                .as_str()
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|f| f.starts_with('/') && !f.chars().any(char::is_control))
                .map(str::to_owned)
                .take(8)
                .collect();
            Some(Project {
                name,
                status: p["Status"].as_str().unwrap_or_default().to_owned(),
                files,
            })
        })
        .collect()
}

/// Lignes d'une sortie de commande (erreur d'abord), 200 au plus.
fn lines_of(stderr: &str, stdout: &str) -> Vec<String> {
    let mut lines: Vec<String> = stderr
        .lines()
        .chain(stdout.lines())
        .map(|l| l.trim_end_matches('\r').to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let extra = lines.len().saturating_sub(200);
    lines.drain(..extra);
    lines
}

/// Nom ou identifiant venu du serveur, utilisable dans un chemin : lettres, chiffres, `_.-:`,
/// 1 à 128 caractères, sans `..`.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | ':'))
}

/// Identifiant court (12 caractères, comme `docker ps`).
pub fn short(id: &str) -> &str {
    let id = id.strip_prefix("sha256:").unwrap_or(id);
    id.get(..12).unwrap_or(id)
}

/// Message d'erreur du démon (`{"message": …}`), sinon le corps tel quel (court).
pub fn daemon_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned))
        .unwrap_or_else(|| body.chars().take(300).collect())
}

pub fn containers(json: &Value) -> Vec<Container> {
    let Some(list) = json.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|c| {
            let id = c["Id"].as_str()?;
            if !is_safe_name(id) {
                return None;
            }
            let name = c["Names"]
                .as_array()
                .and_then(|n| n.first())
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim_start_matches('/')
                .to_owned();
            let mut ports: Vec<String> = c["Ports"]
                .as_array()
                .map(|ports| {
                    ports
                        .iter()
                        .filter_map(|p| {
                            let private = p["PrivatePort"].as_u64()?;
                            let kind = p["Type"].as_str().unwrap_or("tcp");
                            Some(match p["PublicPort"].as_u64() {
                                Some(public) => format!("{public}→{private}/{kind}"),
                                None => format!("{private}/{kind}"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            ports.sort();
            ports.dedup();
            Some(Container {
                id: id.to_owned(),
                name: if name.is_empty() {
                    short(id).to_owned()
                } else {
                    name
                },
                image: c["Image"].as_str().unwrap_or_default().to_owned(),
                state: c["State"].as_str().unwrap_or_default().to_owned(),
                status: c["Status"].as_str().unwrap_or_default().to_owned(),
                ports: ports.join(", "),
                project: c["Labels"]["com.docker.compose.project"]
                    .as_str()
                    .filter(|p| is_project_name(p))
                    .unwrap_or_default()
                    .to_owned(),
            })
        })
        .collect()
}

pub fn images(json: &Value) -> Vec<TableRow> {
    let Some(list) = json.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|i| {
            let id = i["Id"].as_str()?;
            if !is_safe_name(id) {
                return None;
            }
            let tags = i["RepoTags"]
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(Value::as_str)
                        .filter(|t| *t != "<none>:<none>")
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "<none>".into());
            Some(TableRow {
                id: id.to_owned(),
                cells: vec![
                    tags,
                    short(id).to_owned(),
                    size(i["Size"].as_u64().unwrap_or(0)),
                ],
            })
        })
        .collect()
}

pub fn volumes(json: &Value) -> Vec<TableRow> {
    let Some(list) = json["Volumes"].as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| {
            let name = v["Name"].as_str()?;
            if !is_safe_name(name) {
                return None;
            }
            Some(TableRow {
                id: name.to_owned(),
                cells: vec![
                    name.to_owned(),
                    v["Driver"].as_str().unwrap_or_default().to_owned(),
                    v["Mountpoint"].as_str().unwrap_or_default().to_owned(),
                ],
            })
        })
        .collect()
}

pub fn networks(json: &Value) -> Vec<TableRow> {
    let Some(list) = json.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|n| {
            let id = n["Id"].as_str()?;
            if !is_safe_name(id) {
                return None;
            }
            Some(TableRow {
                id: id.to_owned(),
                cells: vec![
                    n["Name"].as_str().unwrap_or_default().to_owned(),
                    n["Driver"].as_str().unwrap_or_default().to_owned(),
                    n["Scope"].as_str().unwrap_or_default().to_owned(),
                ],
            })
        })
        .collect()
}

/// Taille lisible (unités décimales, comme `docker images`).
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Résumé de `GET /containers/{id}/stats?stream=false`, calculé comme `docker stats`.
pub fn stats_line(json: &Value) -> String {
    let total = |s: &Value| s["cpu_usage"]["total_usage"].as_f64().unwrap_or(0.0);
    let system = |s: &Value| s["system_cpu_usage"].as_f64().unwrap_or(0.0);
    let cpu = &json["cpu_stats"];
    let pre = &json["precpu_stats"];
    let cpus = cpu["online_cpus"]
        .as_f64()
        .filter(|n| *n > 0.0)
        .unwrap_or(1.0);
    let delta_cpu = total(cpu) - total(pre);
    let delta_system = system(cpu) - system(pre);
    let cpu_percent = if delta_cpu > 0.0 && delta_system > 0.0 {
        delta_cpu / delta_system * cpus * 100.0
    } else {
        0.0
    };
    let memory = &json["memory_stats"];
    // Comme `docker stats` : le cache de fichiers inactif n'est pas compté.
    let cache = memory["stats"]["inactive_file"].as_u64().unwrap_or(0);
    let used = memory["usage"].as_u64().unwrap_or(0).saturating_sub(cache);
    let limit = memory["limit"].as_u64().unwrap_or(0);
    let (mut rx, mut tx) = (0u64, 0u64);
    if let Some(networks) = json["networks"].as_object() {
        for network in networks.values() {
            rx += network["rx_bytes"].as_u64().unwrap_or(0);
            tx += network["tx_bytes"].as_u64().unwrap_or(0);
        }
    }
    format!(
        "CPU {cpu_percent:.1} %  ·  RAM {} / {}  ·  NET ↓ {} ↑ {}",
        size(used),
        size(limit),
        size(rx),
        size(tx)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use sshrust_plugin_sdk::api::HostInfo;

    fn init(plugin: &mut DockerPlugin, hosts: Vec<u64>) -> Response {
        plugin.handle(Event::Init {
            api: "0.2".into(),
            lang: "fr".into(),
            granted: vec![
                Permission::Docker,
                Permission::HostsRead,
                Permission::Storage,
            ],
            docker_hosts: hosts,
        })
    }

    fn texts(view: &View, out: &mut Vec<String>) {
        match view {
            View::Text { text, .. } | View::Badge { text, .. } | View::Status { text, .. } => {
                out.push(text.clone());
            }
            View::Button { label, .. } | View::Action { label, .. } => out.push(label.clone()),
            View::Log { lines } => out.extend(lines.iter().cloned()),
            View::Table { rows, .. } => out.extend(rows.iter().flat_map(|r| r.cells.clone())),
            View::Select { options, .. } => out.extend(options.iter().cloned()),
            _ => view.children().into_iter().for_each(|c| texts(c, out)),
        }
    }

    fn shown(response: &Response) -> String {
        let mut out = Vec::new();
        texts(response.view.as_ref().unwrap(), &mut out);
        out.join(" | ")
    }

    fn docker_ids(response: &Response) -> Vec<(String, String, String)> {
        response
            .requests
            .iter()
            .filter_map(|r| match r {
                Request::Docker {
                    id, method, path, ..
                } => Some((id.clone(), method.clone(), path.clone())),
                Request::DockerStream { id, path, .. } => {
                    Some((id.clone(), "STREAM".into(), path.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn click(plugin: &mut DockerPlugin, id: &str) -> Response {
        plugin.handle(Event::Ui(UiEvent::Click { id: id.into() }))
    }

    fn tab(plugin: &mut DockerPlugin, value: &str) -> Response {
        plugin.handle(Event::Ui(UiEvent::Select {
            id: "tab".into(),
            value: value.into(),
        }))
    }

    fn reply(plugin: &mut DockerPlugin, id: &str, status: u16, body: &str) -> Response {
        plugin.handle(Event::DockerReply {
            id: id.into(),
            status,
            body: body.into(),
        })
    }

    const CONTAINERS: &str = r#"[
        {"Id":"aaaaaaaaaaaa1111","Names":["/web"],"Image":"nginx:1.27","State":"running",
         "Status":"Up 2 hours","Ports":[{"PrivatePort":80,"PublicPort":8080,"Type":"tcp"},
         {"PrivatePort":80,"PublicPort":8080,"Type":"tcp"}]},
        {"Id":"bbbbbbbbbbbb2222","Names":["/db"],"Image":"postgres:16","State":"exited",
         "Status":"Exited (0) 3 days ago","Ports":[]},
        {"Id":"../../etc","Names":["/evil"],"Image":"x","State":"running","Status":"","Ports":[]}
    ]"#;

    #[test]
    fn without_a_ticked_host_the_page_says_how_to_allow_one() {
        let mut plugin = DockerPlugin::default();
        let response = init(&mut plugin, vec![]);
        assert!(
            shown(&response).contains("cochez les hôtes"),
            "{}",
            shown(&response)
        );
        assert!(docker_ids(&response).is_empty());
    }

    #[test]
    fn containers_are_listed_and_unsafe_ids_are_dropped() {
        let mut plugin = DockerPlugin::default();
        let response = init(&mut plugin, vec![4]);
        assert!(
            docker_ids(&response).is_empty(),
            "rien avant l'ouverture de la page"
        );
        plugin.handle(Event::Hosts {
            hosts: vec![HostInfo {
                id: 4,
                name: "prod".into(),
                address: "10.0.0.4".into(),
                port: 22,
                user: "admin".into(),
                folder: None,
                protocol: "ssh".into(),
            }],
        });
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        let calls = docker_ids(&opened);
        assert_eq!(calls[0].2, "/containers/json?all=1");
        assert_eq!(calls[1].2, "/version");
        reply(
            &mut plugin,
            &calls[1].0,
            200,
            r#"{"Version":"27.3.1","ApiVersion":"1.47"}"#,
        );
        let listed = reply(&mut plugin, &calls[0].0, 200, CONTAINERS);
        let page = shown(&listed);
        assert!(
            page.contains("prod") && page.contains("Docker 27.3.1 · API 1.47"),
            "{page}"
        );
        assert!(page.contains("web") && page.contains("8080→80/tcp") && page.contains("db"));
        assert!(
            !page.contains("evil"),
            "identifiant dangereux écarté : {page}"
        );
        assert!(
            !page.contains("8080→80/tcp, 8080→80/tcp"),
            "ports en double : {page}"
        );
        // Une vieille réponse (autre id) ne remplace rien.
        let stale = reply(&mut plugin, "list-0", 200, "[]");
        assert!(shown(&stale).contains("web"));
    }

    #[test]
    fn a_container_opens_with_its_followed_log_and_actions() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        let list = docker_ids(&opened)[0].0.clone();
        reply(&mut plugin, &list, 200, CONTAINERS);

        // Une ligne au nom dangereux n'ouvre rien.
        let evil = plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "../../etc".into(),
        }));
        assert!(evil.requests.is_empty());

        let chosen = plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "aaaaaaaaaaaa1111".into(),
        }));
        let stream = docker_ids(&chosen);
        assert_eq!(stream[0].1, "STREAM");
        assert!(
            stream[0]
                .2
                .starts_with("/containers/aaaaaaaaaaaa1111/logs?follow=1")
        );
        let logs = stream[0].0.clone();
        plugin.handle(Event::DockerData {
            id: logs.clone(),
            data: "GET / 200\nGET /fav".into(),
        });
        let page = plugin.handle(Event::DockerData {
            id: logs.clone(),
            data: "icon.ico 404\r\n".into(),
        });
        let text = shown(&page);
        assert!(
            text.contains("GET / 200") && text.contains("GET /favicon.ico 404"),
            "{text}"
        );
        assert!(
            text.contains("Arrêter") && text.contains("Redémarrer") && !text.contains("Démarrer |")
        );

        // Changer d'onglet arrête le suivi.
        let images = tab(&mut plugin, "tab-images");
        assert!(
            images
                .requests
                .contains(&Request::DockerCancel { id: logs })
        );
    }

    #[test]
    fn actions_and_removal_need_the_right_clicks() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        reply(&mut plugin, &docker_ids(&opened)[0].0, 200, CONTAINERS);
        plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "bbbbbbbbbbbb2222".into(),
        }));
        let start = click(&mut plugin, "start");
        let call = &docker_ids(&start)[0];
        assert_eq!(
            (call.1.as_str(), call.2.as_str()),
            ("POST", "/containers/bbbbbbbbbbbb2222/start")
        );
        // Réussite : la liste est redemandée.
        let done = reply(&mut plugin, &call.0, 204, "");
        assert_eq!(docker_ids(&done)[0].2, "/containers/json?all=1");

        // Supprimer : premier clic = confirmation seulement.
        let first = click(&mut plugin, "remove");
        assert!(docker_ids(&first).is_empty());
        assert!(shown(&first).contains("Confirmer la suppression"));
        let second = click(&mut plugin, "remove");
        let delete = docker_ids(&second);
        assert_eq!(delete.last().unwrap().1, "DELETE");
        // Refus du démon : son message est affiché.
        let refused = reply(
            &mut plugin,
            &delete.last().unwrap().0,
            409,
            r#"{"message":"cannot remove container: container is running"}"#,
        );
        assert!(shown(&refused).contains("HTTP 409 : cannot remove container"));
        assert!(
            !shown(&refused).contains("Confirmer la suppression"),
            "confirmation retombée"
        );
    }

    #[test]
    fn a_stopped_container_stays_shown_and_its_log_follows_until_removed() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        reply(&mut plugin, &docker_ids(&opened)[0].0, 200, CONTAINERS);
        let chosen = plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "aaaaaaaaaaaa1111".into(),
        }));
        let logs = docker_ids(&chosen)[0].0.clone();
        let stop = click(&mut plugin, "stop");
        let done = reply(&mut plugin, &docker_ids(&stop)[0].0, 204, "");
        // Les conteneurs arrêtés sont maintenant demandés aussi.
        let list = docker_ids(&done)[0].clone();
        assert_eq!(list.2, "/containers/json?all=1");
        // Même si la liste ne le montre pas encore, la fiche garde son nom.
        let page = reply(&mut plugin, &list.0, 200, "[]");
        assert!(shown(&page).contains("web"), "{}", shown(&page));

        // Supprimer : le suivi n'est arrêté qu'après l'accord de Docker.
        click(&mut plugin, "remove");
        let asked = click(&mut plugin, "remove");
        assert!(
            !asked
                .requests
                .contains(&Request::DockerCancel { id: logs.clone() })
        );
        let delete = docker_ids(&asked).last().unwrap().0.clone();
        let removed = reply(&mut plugin, &delete, 204, "");
        assert!(
            removed
                .requests
                .contains(&Request::DockerCancel { id: logs })
        );
        assert!(shown(&removed).contains("Supprimé."));
    }

    #[test]
    fn a_failed_connection_is_shown() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        let failed = plugin.handle(Event::DockerEnd {
            id: docker_ids(&opened)[0].0.clone(),
            error: Some("the server refused to open the Docker socket".into()),
        });
        assert!(shown(&failed).contains("refused to open the Docker socket"));
    }

    #[test]
    fn images_volumes_networks_and_stats_are_read() {
        let images = images(&serde_json::json!([
            {"Id":"sha256:0123456789abcdef","RepoTags":["nginx:1.27"],"Size":192_000_000u64},
            {"Id":"sha256:fedcba9876543210","RepoTags":["<none>:<none>"],"Size":512}
        ]));
        assert_eq!(
            images[0].cells,
            vec!["nginx:1.27", "0123456789ab", "192.0 MB"]
        );
        assert_eq!(images[1].cells[0], "<none>");
        let volumes = volumes(&serde_json::json!({"Volumes":[
            {"Name":"pgdata","Driver":"local","Mountpoint":"/var/lib/docker/volumes/pgdata/_data"},
            {"Name":"a/../b","Driver":"local","Mountpoint":""}
        ]}));
        assert_eq!(volumes.len(), 1);
        let networks = networks(
            &serde_json::json!([{"Id":"abc123","Name":"bridge","Driver":"bridge","Scope":"local"}]),
        );
        assert_eq!(networks[0].cells, vec!["bridge", "bridge", "local"]);
        let stats = stats_line(&serde_json::json!({
            "cpu_stats":{"cpu_usage":{"total_usage":2_000_000u64},"system_cpu_usage":110_000_000u64,"online_cpus":4},
            "precpu_stats":{"cpu_usage":{"total_usage":1_000_000u64},"system_cpu_usage":100_000_000u64},
            "memory_stats":{"usage":60_000_000u64,"limit":1_000_000_000u64,"stats":{"inactive_file":10_000_000u64}},
            "networks":{"eth0":{"rx_bytes":1500,"tx_bytes":800}}
        }));
        assert_eq!(
            stats,
            "CPU 40.0 %  ·  RAM 50.0 MB / 1.0 GB  ·  NET ↓ 1.5 kB ↑ 800 B"
        );
    }

    #[test]
    fn names_from_the_server_are_checked_before_a_path() {
        for good in ["web", "sha256:0123abc", "my_vol.1-a"] {
            assert!(is_safe_name(good), "{good}");
        }
        for bad in [
            "",
            "../etc",
            "a/b",
            "a b",
            "x?y=1",
            "a#b",
            "a..b",
            &"x".repeat(129),
        ] {
            assert!(!is_safe_name(bad), "{bad}");
        }
    }

    #[test]
    fn compose_projects_are_listed_checked_and_driven() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let tab = tab(&mut plugin, "tab-compose");
        let ls = tab
            .requests
            .iter()
            .find_map(|r| match r {
                Request::DockerCompose {
                    id,
                    action: ComposeAction::Ls,
                    project: None,
                    files,
                    ..
                } if files.is_empty() => Some(id.clone()),
                _ => None,
            })
            .expect("compose ls");
        let listed = plugin.handle(Event::DockerOutput {
            id: ls,
            status: Some(0),
            stdout: r#"[{"Name":"web","Status":"running(2)","ConfigFiles":"/srv/web/compose.yml,relative.yml"},
                {"Name":"; rm -rf /","Status":"running(1)","ConfigFiles":"/x.yml"}]"#
                .into(),
            stderr: String::new(),
            truncated: false,
        });
        let text = shown(&listed);
        assert!(
            text.contains("running(2)") && !text.contains("rm -rf"),
            "{text}"
        );
        assert_eq!(
            plugin.projects[0].files,
            vec!["/srv/web/compose.yml".to_owned()]
        );
        // Un projet piégé ne peut même pas être choisi : il n'est pas dans la liste.
        plugin.handle(Event::Ui(UiEvent::Row {
            id: "projects".into(),
            row: "; rm -rf /".into(),
        }));
        assert!(click(&mut plugin, "compose-up").requests.is_empty());

        plugin.handle(Event::Ui(UiEvent::Row {
            id: "projects".into(),
            row: "web".into(),
        }));
        let up = click(&mut plugin, "compose-up");
        let Some(Request::DockerCompose {
            id,
            action: ComposeAction::Up,
            project: Some(project),
            files,
            ..
        }) = up.requests.first()
        else {
            panic!("compose up attendu : {:?}", up.requests);
        };
        assert_eq!(project, "web");
        assert_eq!(files, &vec!["/srv/web/compose.yml".to_owned()]);
        let done = plugin.handle(Event::DockerOutput {
            id: id.clone(),
            status: Some(0),
            stdout: String::new(),
            stderr: " Container web-1  Started\n".into(),
            truncated: false,
        });
        let text = shown(&done);
        assert!(
            text.contains("Fait.") && text.contains("web-1  Started"),
            "{text}"
        );
        // La liste est relue après l'action.
        assert!(done.requests.iter().any(|r| matches!(
            r,
            Request::DockerCompose {
                action: ComposeAction::Ls,
                ..
            }
        )));

        // down : deux clics ; un échec montre le code et la sortie d'erreur.
        assert!(click(&mut plugin, "compose-down").requests.is_empty());
        let down = click(&mut plugin, "compose-down");
        let Some(Request::DockerCompose {
            id,
            action: ComposeAction::Down,
            ..
        }) = down.requests.first()
        else {
            panic!("compose down attendu");
        };
        let failed = plugin.handle(Event::DockerOutput {
            id: id.clone(),
            status: Some(1),
            stdout: String::new(),
            stderr: "no such service".into(),
            truncated: false,
        });
        let text = shown(&failed);
        assert!(
            text.contains("code 1") && text.contains("no such service"),
            "{text}"
        );
    }

    #[test]
    fn the_shell_button_asks_sshrust_for_a_shell_in_a_running_container() {
        let mut plugin = DockerPlugin::default();
        init(&mut plugin, vec![4]);
        let opened = plugin.handle(Event::Open {
            section: "main".into(),
        });
        let list = docker_ids(&opened)[0].0.clone();
        reply(&mut plugin, &list, 200, CONTAINERS);
        let chosen = plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "aaaaaaaaaaaa1111".into(),
        }));
        assert!(shown(&chosen).contains("Shell"));
        let shell = click(&mut plugin, "shell");
        assert!(
            shell.requests.contains(&Request::DockerShell {
                host: 4,
                container: "web".into()
            }),
            "{:?}",
            shell.requests
        );
        // Conteneur arrêté : pas de bouton Shell.
        let stopped = plugin.handle(Event::Ui(UiEvent::Row {
            id: "group:".into(),
            row: "bbbbbbbbbbbb2222".into(),
        }));
        assert!(!shown(&stopped).contains("Shell"), "{}", shown(&stopped));
    }
}
