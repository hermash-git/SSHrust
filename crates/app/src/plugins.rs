//! Plugins dans l'app (étape 27a-2) : plugins trouvés sur le disque, accords, un fil par
//! plugin accordé et activé (abonnement iced), sections dans la barre latérale.
//!
//! Le moteur (`sshrust-plugin`) ne connaît pas l'interface : ici, ses messages deviennent des
//! `Message` et les gestes de l'utilisateur des événements pour le plugin.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use iced::futures::{SinkExt, Stream};
use iced::{Subscription, Task};
use sshrust_core::{Host, Protocol};
use sshrust_plugin::api::{Badge, Event, HostInfo, Permission, Tailnet, UiEvent, View};
use sshrust_plugin::official::{Catalog, Listing, OfficialList};
use sshrust_plugin::package::{self, Repo, Verified};
use sshrust_plugin::runtime::FUEL_PER_EVENT;
use sshrust_plugin::{
    Approvals, Found, Installed, Output, SectionDisplay, SharedHosts, Start, Status, Storage,
    Worker,
};

use crate::app::{App, Message, Page};
use crate::editor::{Edit, Editors};
use crate::plugin_install::{self, Fetched, FetchedList, Trust};
use crate::t;

/// Refus gardés par plugin (les plus récents).
pub const MAX_REFUSALS: usize = 20;

/// Section d'un plugin affichée comme page (indices dans [`PluginsState::entries`] et dans
/// les sections du manifeste ; la liste ne change qu'à une nouvelle recherche, qui quitte la
/// page).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginPage {
    pub entry: u16,
    pub section: u8,
}

/// Plugin trouvé.
pub struct Entry {
    pub found: Found,
    pub status: Status,
    /// Version gardée dans `previous/` (lue au moment de la recherche).
    pub previous: Option<String>,
    /// Fil lancé (accordé et activé).
    pub run: Option<Run>,
}

/// État d'un plugin lancé.
#[derive(Default)]
pub struct Run {
    /// Identifiant de lancement : un nouveau numéro = un nouveau fil.
    pub generation: u64,
    pub worker: Option<Worker>,
    /// Événements en attente du fil (envoyés dès qu'il est prêt).
    pub pending: Vec<Event>,
    pub view: Option<View>,
    /// Texte tapé dans les champs de la page, en attendant la page suivante du plugin.
    pub inputs: HashMap<String, String>,
    /// Éditeurs de texte de la page (API 0.5).
    pub editors: Editors,
    /// Raison de l'arrêt (traduite).
    pub stopped: Option<String>,
    /// Demandes refusées, les plus récentes à la fin (traduites).
    pub refusals: VecDeque<String>,
    /// Pastille des sections (API 0.4).
    pub badge: Option<Badge>,
    /// Lecture de l'état Tailscale en cours.
    pub tailscale_busy: bool,
    /// Minuteries en attente (API 0.5) : identifiant, échéance.
    pub timers: Vec<(String, std::time::Instant)>,
}

/// Accord en cours de saisie (Réglages › Plugins).
#[derive(Debug, Clone)]
pub struct Ask {
    pub entry: usize,
    pub granted: BTreeSet<Permission>,
}

/// Plugin téléchargé et vérifié, montré avant l’installation (rien n’est encore écrit).
#[derive(Debug, Clone)]
pub struct Pending {
    pub verified: Verified,
    pub granted: BTreeSet<Permission>,
    /// Mise à jour : version installée.
    pub update_of: Option<String>,
}

/// Installation depuis GitHub (Réglages › Plugins).
#[derive(Debug, Clone, Default)]
pub enum InstallState {
    #[default]
    Idle,
    /// Recherche dans ce dépôt.
    Fetching(String),
    /// Information (déjà à jour, installé).
    Info(String),
    Failed(String),
    Ready(Box<Pending>),
}

/// Plugin installé dont on cherche une mise à jour (nom, version installée).
#[derive(Debug, Clone)]
pub struct UpdateOf {
    pub name: String,
    pub version: String,
}

pub struct PluginsState {
    pub dir: PathBuf,
    pub data_dir: PathBuf,
    pub approvals_file: PathBuf,
    pub approvals: Result<Approvals, String>,
    pub entries: Vec<Entry>,
    /// Dossiers refusés : nom du dossier et raison traduite.
    pub rejected: Vec<(String, String)>,
    pub ask: Option<Ask>,
    /// Champ « auteur/dépôt ».
    pub repo_input: String,
    pub install: InstallState,
    /// Désinstallation à confirmer (indice de l’entrée).
    pub confirm_uninstall: Option<usize>,
    /// Hôtes vus par les plugins (sans secret), mis à jour à chaque enregistrement.
    pub hosts: SharedHosts,
    /// Clé « plugins » (aucune tant qu’elle n’est pas intégrée : rien n’est officiel).
    pub official_key: Option<String>,
    /// Dernière liste officielle retenue (vérifiée avec `official_key`).
    pub official: Option<OfficialList>,
    /// Noms et descriptions des plugins officiels (catalogue signé), s’il a été lu.
    pub catalog: Option<Catalog>,
    /// Mises à jour connues : identifiant → version publiée plus récente.
    pub updates: BTreeMap<String, String>,
    /// Vérification des plugins en cours (démarrage ou bouton).
    pub checking: bool,
    /// Dernière vérification échouée (raison traduite).
    pub check_error: Option<String>,
    next_generation: u64,
}

#[derive(Debug, Clone)]
pub enum PluginMsg {
    /// Message d'un fil (indice de l'entrée, lancement).
    Event(usize, u64, PluginEvent),
    /// Geste dans la page d'un plugin.
    Ui(usize, UiEvent),
    /// Geste dans un éditeur de la page (entrée, élément).
    Edit(usize, String, Edit),
    Rescan,
    Ask(usize),
    AskPermission(Permission, bool),
    Approve,
    CancelAsk,
    Enable(usize, bool),
    Grant(usize, Permission, bool),
    Forget(usize),
    Restart(usize),
    /// Permettre (ou non) Docker sur un hôte.
    DockerHost(usize, u64, bool),
    RepoInput(String),
    /// « Installer » d’un plugin de la liste officielle : même carte de confirmation.
    InstallOfficial(String),
    /// Installer depuis le dépôt du champ.
    Install,
    /// Rechercher une mise à jour d’un plugin installé depuis GitHub.
    CheckUpdate(usize),
    Fetched(Option<UpdateOf>, Result<Fetched, String>),
    PendingPermission(Permission, bool),
    ConfirmInstall,
    CancelInstall,
    Rollback(usize),
    Uninstall(usize),
    ConfirmUninstall,
    CancelUninstall,
    /// Vérifier maintenant la liste officielle et les mises à jour.
    CheckAll,
    Checked(Box<plugin_install::Checked>),
    /// Affichage choisi par l’utilisateur pour une section (entrée, section).
    Display(usize, u8, SectionDisplay),
    /// Ferme la fenêtre surgissante d’un plugin.
    ClosePopup,
    /// État Tailscale lu (entrée, lancement, identifiant de la demande, résultat).
    Tailscale(usize, u64, String, Result<Tailnet, String>),
}

#[derive(Debug, Clone)]
pub enum PluginEvent {
    Ready(Worker),
    Output(Output),
    /// Lancement impossible (module changé, illisible…), raison traduite.
    Failed(String),
}

impl PluginsState {
    /// Dossiers de l'application : plugins dans `<données>/sshrust/plugins`, leurs données
    /// dans `<données>/sshrust/plugin-data`, accords dans `plugins.toml` à côté de
    /// `hosts.toml`. `SSHRUST_PLUGINS_DIR` et `SSHRUST_PLUGIN_DATA_DIR` permettent d'autres
    /// dossiers pour les essais.
    pub fn detect(paths: Option<&crate::storage::Paths>) -> Self {
        let (Some(paths), Some(dirs)) = (paths, directories::ProjectDirs::from("", "", "sshrust"))
        else {
            return Self::empty();
        };
        let var =
            |name: &str, default: PathBuf| std::env::var_os(name).map_or(default, PathBuf::from);
        let data = dirs.data_dir();
        let approvals = paths
            .hosts_file
            .parent()
            .map_or_else(|| PathBuf::from("plugins.toml"), |d| d.join("plugins.toml"));
        Self::load(
            &var("SSHRUST_PLUGINS_DIR", data.join("plugins")),
            &var("SSHRUST_PLUGIN_DATA_DIR", data.join("plugin-data")),
            &approvals,
        )
    }

    /// Aucun plugin (pas de dossier personnel, mode capture).
    pub fn empty() -> Self {
        Self::load(Path::new(""), Path::new(""), Path::new(""))
    }

    /// Lit les accords et cherche les plugins.
    pub fn load(dir: &Path, data_dir: &Path, approvals_file: &Path) -> Self {
        let mut state = Self {
            dir: dir.to_owned(),
            data_dir: data_dir.to_owned(),
            approvals_file: approvals_file.to_owned(),
            approvals: Err(String::new()),
            entries: Vec::new(),
            rejected: Vec::new(),
            ask: None,
            repo_input: String::new(),
            install: InstallState::Idle,
            confirm_uninstall: None,
            hosts: Arc::new(Mutex::new(Vec::new())),
            official_key: None,
            official: None,
            catalog: None,
            updates: BTreeMap::new(),
            checking: false,
            check_error: None,
            next_generation: 0,
        };
        if !dir.as_os_str().is_empty() {
            state.official_key = plugin_install::plugins_key();
            state.load_official();
        }
        state.rescan();
        state
    }

    /// Relit la liste officielle gardée (revérifiée avec la clé « plugins »).
    pub fn load_official(&mut self) {
        self.official = self
            .official_key
            .as_deref()
            .and_then(|key| sshrust_plugin::official::load_cached(&self.dir, key));
        self.catalog = self
            .official_key
            .as_deref()
            .and_then(|key| sshrust_plugin::official::load_cached_catalog(&self.dir, key));
    }

    /// Retient une liste plus récente (ou la même) : gardée sur le disque, puis les plugins
    /// sont réévalués (versions retirées arrêtées).
    pub fn accept_official(&mut self, fetched: &FetchedList) -> Result<(), String> {
        fetched
            .list
            .not_older_than(self.official.as_ref())
            .map_err(|e| crate::errors::official(&e))?;
        sshrust_plugin::official::save_cached(&self.dir, &fetched.text, &fetched.signature)
            .map_err(|e| t!("plugins-save-failed", error = e.to_string()))?;
        self.official = Some(fetched.list.clone());
        if let Some((catalog, text, signature)) = &fetched.catalog {
            // Le catalogue n’est qu’une présentation : s’il ne s’enregistre pas, il sert quand
            // même pour cette fois.
            let _ = sshrust_plugin::official::save_cached_catalog(&self.dir, text, signature);
            self.catalog = Some(catalog.clone());
        }
        for index in 0..self.entries.len() {
            self.refresh(index);
        }
        Ok(())
    }

    /// Liste et clé pour une recherche.
    pub fn trust(&self) -> Trust {
        Trust {
            list: self.official.clone(),
            key: self.official_key.clone(),
        }
    }

    /// Officiel : installé depuis le dépôt listé ET signé par la clé « plugins ».
    pub fn is_official(&self, index: usize) -> bool {
        let (Some(entry), Some(installed), Some(list), Some(key)) = (
            self.entries.get(index),
            self.installed(index),
            self.official.as_ref(),
            self.official_key.as_deref(),
        ) else {
            return false;
        };
        installed.key.trim() == key.trim()
            && Repo::parse(&installed.repo).is_ok_and(|repo| {
                list.listing(&entry.found.manifest.id, &repo) == Listing::Official
            })
    }

    /// Version retirée par la liste officielle : elle ne se lance pas.
    pub fn is_revoked(&self, index: usize) -> bool {
        let (Some(entry), Some(list)) = (self.entries.get(index), self.official.as_ref()) else {
            return false;
        };
        let manifest = &entry.found.manifest;
        list.is_revoked(&manifest.id, &manifest.version)
    }

    /// Plugins installés depuis GitHub : (identifiant, dépôt).
    pub fn github_plugins(&self) -> Vec<(String, Repo)> {
        (0..self.entries.len())
            .filter_map(|index| {
                let repo = Repo::parse(&self.installed(index)?.repo).ok()?;
                Some((self.entries[index].found.manifest.id.clone(), repo))
            })
            .collect()
    }

    /// Mise à jour connue pour l’entrée `index` (version plus récente que l’installée).
    pub fn update_for(&self, index: usize) -> Option<&str> {
        let entry = self.entries.get(index)?;
        let manifest = &entry.found.manifest;
        let latest = self.updates.get(&manifest.id)?;
        (package::version_key(latest) > package::version_key(&manifest.version))
            .then_some(latest.as_str())
    }

    /// Nombre de mises à jour disponibles (barre latérale).
    pub fn update_count(&self) -> usize {
        (0..self.entries.len())
            .filter(|i| self.update_for(*i).is_some())
            .count()
    }

    /// Relit les accords et les dossiers ; tous les fils sont arrêtés puis relancés.
    pub fn rescan(&mut self) {
        self.ask = None;
        self.confirm_uninstall = None;
        self.entries.clear();
        self.rejected.clear();
        if self.dir.as_os_str().is_empty() {
            return;
        }
        self.approvals = Approvals::load(&self.approvals_file)
            .map_err(|e| t!("plugins-approvals-unreadable", error = e));
        for found in sshrust_plugin::scan(&self.dir) {
            match found {
                Ok(found) => self.entries.push(Entry {
                    previous: package::previous_version(&found.dir),
                    found,
                    status: Status::New,
                    run: None,
                }),
                Err((folder, error)) => self
                    .rejected
                    .push((folder, crate::errors::plugin_find(&error))),
            }
        }
        for index in 0..self.entries.len() {
            self.refresh(index);
        }
    }

    /// Origine d’un plugin installé depuis GitHub (aucune = copié à la main).
    pub fn installed(&self, index: usize) -> Option<&Installed> {
        let entry = self.entries.get(index)?;
        self.approvals
            .as_ref()
            .ok()?
            .installed(&entry.found.manifest.id)
    }

    /// Permissions proposées pour un paquet : toutes pour un nouveau plugin ; pour une mise à
    /// jour, celles déjà accordées plus les nouvelles demandes (une permission que
    /// l’utilisateur avait retirée reste retirée).
    pub fn proposed_permissions(&self, verified: &Verified) -> BTreeSet<Permission> {
        let before = self
            .entries
            .iter()
            .find(|e| e.found.manifest.id == verified.manifest.id)
            .and_then(|e| match &e.status {
                Status::Ready(granted) => Some((granted.clone(), &e.found.manifest.permissions)),
                _ => None,
            });
        verified
            .manifest
            .permissions
            .iter()
            .copied()
            .filter(|p| match &before {
                Some((granted, asked)) => granted.contains(p) || !asked.contains(p),
                None => true,
            })
            .collect()
    }

    /// Recalcule l'état d'une entrée et lance ou arrête son fil.
    fn refresh(&mut self, index: usize) {
        let status = match &self.approvals {
            Ok(approvals) => approvals.status(&self.entries[index].found),
            // Accords illisibles : rien n'est accordé.
            Err(_) => Status::New,
        };
        let generation = self.next_generation + 1;
        // Version retirée par la liste officielle : jamais lancée.
        let revoked = self.is_revoked(index);
        let entry = &mut self.entries[index];
        let ready = matches!(status, Status::Ready(_)) && !revoked;
        let granted_changed = entry.status != status;
        entry.status = status;
        match (&entry.run, ready) {
            (_, false) => entry.run = None,
            (Some(_), true) if !granted_changed => {}
            (_, true) => {
                self.next_generation = generation;
                entry.run = Some(Run {
                    generation,
                    ..Run::default()
                });
            }
        }
    }

    /// Relance le fil d'un plugin (nouveau numéro de lancement).
    fn restart(&mut self, index: usize) {
        if let Some(entry) = self.entries.get_mut(index)
            && entry.run.is_some()
        {
            self.next_generation += 1;
            entry.run = Some(Run {
                generation: self.next_generation,
                ..Run::default()
            });
        }
    }

    /// Hôte supprimé : retiré des accès Docker ; les plugins concernés sont relancés (leurs
    /// hôtes permis sont donnés au démarrage).
    pub(crate) fn forget_docker_host(&mut self, host: u64) -> std::io::Result<()> {
        let Ok(approvals) = &mut self.approvals else {
            return Ok(());
        };
        let changed = approvals.forget_docker_host(host)?;
        for index in 0..self.entries.len() {
            if changed.contains(&self.entries[index].found.manifest.id) {
                self.refresh(index);
                self.restart(index);
            }
        }
        Ok(())
    }

    pub fn page(&self, page: PluginPage) -> Option<(&Entry, &sshrust_plugin::manifest::Section)> {
        let entry = self.entries.get(usize::from(page.entry))?;
        let section = entry
            .found
            .manifest
            .sections
            .get(usize::from(page.section))?;
        Some((entry, section))
    }

    /// Sections affichées dans la barre latérale : plugins lancés seulement.
    pub fn sections(&self) -> Vec<(PluginPage, String)> {
        let lang = crate::i18n::current().code();
        let mut sections = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.run.is_none() {
                continue;
            }
            for (number, section) in entry.found.manifest.sections.iter().enumerate() {
                if let (Ok(entry), Ok(number)) = (u16::try_from(index), u8::try_from(number)) {
                    sections.push((
                        PluginPage {
                            entry,
                            section: number,
                        },
                        section.title.get(lang).to_owned(),
                    ));
                }
            }
        }
        sections
    }

    /// Envoie un événement au fil (ou le garde jusqu'à ce qu'il soit prêt).
    /// Numéro du lancement en cours d'un plugin.
    pub fn generation(&self, index: usize) -> Option<u64> {
        self.entries
            .get(index)?
            .run
            .as_ref()
            .map(|run| run.generation)
    }

    /// Envoie un événement au plugin (réponses Docker).
    pub(crate) fn send_event(&mut self, index: usize, event: Event) {
        self.send(index, event);
    }

    fn send(&mut self, index: usize, event: Event) {
        let Some(run) = self.entries.get_mut(index).and_then(|e| e.run.as_mut()) else {
            return;
        };
        if run.stopped.is_some() {
            return;
        }
        match &run.worker {
            Some(worker) => {
                worker.send(event);
            }
            None => run.pending.push(event),
        }
    }

    /// Hôtes tels que les plugins les voient : jamais de secret ni de méthode
    /// d'authentification.
    pub fn set_hosts(&self, hosts: &[Host]) {
        let infos = hosts.iter().map(host_info).collect();
        match self.hosts.lock() {
            Ok(mut shared) => *shared = infos,
            Err(poisoned) => *poisoned.into_inner() = infos,
        }
    }

    /// Fils à faire tourner.
    pub fn subscriptions(&self) -> Vec<Subscription<Message>> {
        let lang = crate::i18n::current().code().to_owned();
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let run = entry.run.as_ref()?;
                let Status::Ready(granted) = &entry.status else {
                    return None;
                };
                let approval = self
                    .approvals
                    .as_ref()
                    .ok()?
                    .get(&entry.found.manifest.id)?;
                let sha256 = approval.sha256.clone();
                let docker_hosts = approval.docker_hosts.clone();
                let launch = Launch {
                    entry: index,
                    generation: run.generation,
                    lang: lang.clone(),
                    found: entry.found.clone(),
                    sha256,
                    granted: granted.clone(),
                    docker_hosts,
                    storage: self
                        .data_dir
                        .join(&entry.found.manifest.id)
                        .join("storage.json"),
                    hosts: self.hosts.clone(),
                };
                Some(
                    Subscription::run_with(launch, stream).map(|(entry, generation, event)| {
                        Message::Plugin(PluginMsg::Event(entry, generation, event))
                    }),
                )
            })
            .collect()
    }
}

/// Valeur donnée par le plugin au champ `id` de sa page.
fn input_value<'a>(view: &'a View, id: &str) -> Option<&'a str> {
    match view {
        View::Input { id: own, value, .. } | View::Search { id: own, value, .. } if own == id => {
            Some(value)
        }
        _ => view
            .children()
            .into_iter()
            .find_map(|child| input_value(child, id)),
    }
}

pub fn host_info(host: &Host) -> HostInfo {
    HostInfo {
        id: host.id,
        name: host.name.clone(),
        address: host.address.clone(),
        port: host.port,
        user: host.user.clone(),
        folder: host.group.clone(),
        protocol: match host.protocol {
            Protocol::Ssh => "ssh",
            Protocol::Telnet => "telnet",
            Protocol::Serial => "serial",
        }
        .into(),
    }
}

/// Données d'un lancement. Identifié par l'entrée, le numéro de lancement et la langue
/// (changer de langue relance le plugin, qui la reçoit au démarrage).
#[derive(Clone)]
struct Launch {
    entry: usize,
    generation: u64,
    lang: String,
    found: Found,
    sha256: String,
    granted: Vec<Permission>,
    docker_hosts: Vec<u64>,
    storage: PathBuf,
    hosts: SharedHosts,
}

impl Hash for Launch {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.entry, self.generation, &self.lang).hash(state);
    }
}

fn stream(launch: &Launch) -> impl Stream<Item = (usize, u64, PluginEvent)> + use<> {
    let launch = launch.clone();
    iced::stream::channel(64, async move |mut output| {
        let key = (launch.entry, launch.generation);
        let (sender, mut outputs) = tokio::sync::mpsc::unbounded_channel();
        // Lecture du module (revérifié contre l'empreinte accordée) et du stockage : disque.
        let started = tokio::task::spawn_blocking(move || {
            let wasm = launch
                .found
                .module(&launch.sha256)
                .map_err(|e| crate::errors::plugin_find(&e))?;
            let start = Start {
                id: launch.found.manifest.id.clone(),
                wasm,
                lang: launch.lang,
                granted: launch.granted,
                docker_hosts: launch.docker_hosts,
                storage: Storage::open(&launch.storage),
                hosts: launch.hosts,
                fuel: FUEL_PER_EVENT,
            };
            Worker::spawn(start, move |out| {
                let _ = sender.send(out);
            })
            .map_err(|e| e.to_string())
        })
        .await;
        let first = match started {
            Ok(Ok(worker)) => PluginEvent::Ready(worker),
            Ok(Err(message)) => PluginEvent::Failed(message),
            Err(e) => PluginEvent::Failed(e.to_string()),
        };
        let _ = output.send((key.0, key.1, first)).await;
        while let Some(out) = outputs.recv().await {
            let _ = output.send((key.0, key.1, PluginEvent::Output(out))).await;
        }
        // Un abonnement ne doit pas se terminer seul.
        std::future::pending::<()>().await;
    })
}

impl App {
    /// Liste des hôtes donnée aux plugins (après chaque enregistrement et au démarrage).
    pub(crate) fn refresh_plugin_hosts(&self) {
        if let Ok(store) = &self.store {
            self.plugins.set_hosts(store.hosts());
        }
    }

    /// Une section de plugin est affichée : le plugin en est prévenu.
    pub(crate) fn plugin_opened(&mut self, page: PluginPage) {
        if let Some((_, section)) = self.plugins.page(page) {
            let event = Event::Open {
                section: section.id.clone(),
            };
            self.plugins.send(usize::from(page.entry), event);
        }
    }

    pub(crate) fn plugin_update(&mut self, msg: PluginMsg) -> Task<Message> {
        match msg {
            PluginMsg::Event(index, generation, event) => {
                return self.plugin_event(index, generation, event);
            }
            PluginMsg::Tailscale(index, generation, id, result) => {
                self.tailscale_done(index, generation, id, result);
            }
            PluginMsg::Ui(index, event) => {
                if let UiEvent::Input { id, value } = &event
                    && let Some(run) = self
                        .plugins
                        .entries
                        .get_mut(index)
                        .and_then(|e| e.run.as_mut())
                {
                    run.inputs.insert(id.clone(), value.clone());
                }
                // Entrée : le champ montre de nouveau la valeur donnée par le plugin (qui peut
                // ainsi le vider après l’avoir lu).
                if let UiEvent::Submit { id } = &event
                    && let Some(run) = self
                        .plugins
                        .entries
                        .get_mut(index)
                        .and_then(|e| e.run.as_mut())
                {
                    run.inputs.remove(id);
                }
                self.plugins.send(index, Event::Ui(event));
            }
            PluginMsg::Edit(index, id, edit) => {
                let Some(run) = self
                    .plugins
                    .entries
                    .get_mut(index)
                    .and_then(|e| e.run.as_mut())
                else {
                    return Task::none();
                };
                let save = matches!(edit, Edit::Save);
                let (text, task) = run.editors.apply(index, &id, edit);
                if save {
                    self.plugins.send(index, Event::Ui(UiEvent::Submit { id }));
                } else if let Some(value) = text {
                    let input = UiEvent::Input { id, value };
                    self.plugins.send(index, Event::Ui(input));
                }
                return task;
            }
            PluginMsg::Rescan => {
                self.plugins.rescan();
                // Les indices des sections ont pu changer.
                self.plugin_popup = None;
                if matches!(self.page, Page::Plugin(_)) {
                    return self.show_page(Page::Plugins);
                }
            }
            PluginMsg::Ask(index) => {
                if let Some(entry) = self.plugins.entries.get(index) {
                    self.plugins.ask = Some(Ask {
                        entry: index,
                        granted: entry.found.manifest.permissions.iter().copied().collect(),
                    });
                }
            }
            PluginMsg::AskPermission(permission, on) => {
                if let Some(ask) = &mut self.plugins.ask {
                    if on {
                        ask.granted.insert(permission);
                    } else {
                        ask.granted.remove(&permission);
                    }
                }
            }
            PluginMsg::CancelAsk => self.plugins.ask = None,
            PluginMsg::Approve => {
                if let Some(ask) = self.plugins.ask.take() {
                    let granted: Vec<Permission> = ask.granted.into_iter().collect();
                    self.change_approval(ask.entry, |approvals, found| {
                        approvals.approve(found, &granted)
                    });
                }
            }
            PluginMsg::Enable(index, on) => {
                self.change_approval(index, |approvals, found| {
                    approvals.set_enabled(&found.manifest.id, on)
                });
                self.leave_stopped_plugin_page();
            }
            PluginMsg::Grant(index, permission, on) => {
                self.change_approval(index, |approvals, found| {
                    if on {
                        let mut granted = match approvals.status(found) {
                            Status::Ready(granted) => granted,
                            _ => Vec::new(),
                        };
                        granted.push(permission);
                        approvals.approve(found, &granted)
                    } else {
                        approvals.revoke(&found.manifest.id, permission)
                    }
                });
            }
            PluginMsg::Forget(index) => {
                self.change_approval(index, |approvals, found| {
                    approvals.forget(&found.manifest.id)
                });
                self.leave_stopped_plugin_page();
            }
            PluginMsg::Restart(index) => self.plugins.restart(index),
            PluginMsg::DockerHost(index, host, on) => {
                self.change_approval(index, |approvals, found| {
                    approvals.set_docker_host(&found.manifest.id, host, on)
                });
                // Les hôtes permis sont donnés au démarrage : relance.
                self.plugins.restart(index);
            }
            PluginMsg::RepoInput(text) => self.plugins.repo_input = text,
            PluginMsg::InstallOfficial(repo) => match Repo::parse(&repo) {
                Ok(repo) => {
                    self.plugins.repo_input = repo.to_string();
                    return self.fetch_plugin(repo, None, None);
                }
                Err(e) => {
                    self.plugins.install = InstallState::Failed(crate::errors::plugin_package(&e));
                }
            },
            PluginMsg::Install => match Repo::parse(&self.plugins.repo_input) {
                Ok(repo) => return self.fetch_plugin(repo, None, None),
                Err(e) => {
                    self.plugins.install = InstallState::Failed(crate::errors::plugin_package(&e));
                }
            },
            PluginMsg::CheckUpdate(index) => {
                let (Some(entry), Some(installed)) = (
                    self.plugins.entries.get(index),
                    self.plugins.installed(index),
                ) else {
                    return Task::none();
                };
                match Repo::parse(&installed.repo) {
                    Ok(repo) => {
                        let key = installed.key.clone();
                        let of = UpdateOf {
                            name: entry.found.manifest.name.clone(),
                            version: entry.found.manifest.version.clone(),
                        };
                        return self.fetch_plugin(repo, Some(key), Some(of));
                    }
                    Err(e) => {
                        self.plugins.install =
                            InstallState::Failed(crate::errors::plugin_package(&e));
                    }
                }
            }
            PluginMsg::Fetched(of, result) => {
                self.plugins.install = match result {
                    Ok(Fetched::New(verified)) => {
                        let granted = self.plugins.proposed_permissions(&verified);
                        InstallState::Ready(Box::new(Pending {
                            verified: *verified,
                            granted,
                            update_of: of.map(|of| of.version),
                        }))
                    }
                    Ok(Fetched::UpToDate) => match of {
                        Some(of) => InstallState::Info(t!(
                            "plugins-up-to-date",
                            name = of.name,
                            version = of.version
                        )),
                        None => InstallState::Idle,
                    },
                    Err(e) => InstallState::Failed(t!("plugins-install-failed", error = e)),
                };
            }
            PluginMsg::PendingPermission(permission, on) => {
                if let InstallState::Ready(pending) = &mut self.plugins.install {
                    if on {
                        pending.granted.insert(permission);
                    } else {
                        pending.granted.remove(&permission);
                    }
                }
            }
            PluginMsg::CancelInstall => self.plugins.install = InstallState::Idle,
            PluginMsg::ConfirmInstall => {
                if let InstallState::Ready(pending) = std::mem::take(&mut self.plugins.install) {
                    self.install_plugin(*pending);
                    self.leave_stopped_plugin_page();
                }
            }
            PluginMsg::Rollback(index) => self.rollback_plugin(index),
            PluginMsg::Uninstall(index) => self.plugins.confirm_uninstall = Some(index),
            PluginMsg::CancelUninstall => self.plugins.confirm_uninstall = None,
            PluginMsg::ConfirmUninstall => {
                if let Some(index) = self.plugins.confirm_uninstall.take() {
                    self.uninstall_plugin(index);
                }
            }
            PluginMsg::Display(index, section, display) => {
                self.set_section_display(index, section, display);
            }
            PluginMsg::ClosePopup => self.plugin_popup = None,
            PluginMsg::CheckAll => return self.check_plugins(),
            PluginMsg::Checked(checked) => self.plugins_checked(*checked),
        }
        Task::none()
    }

    /// Au démarrage : liste officielle et mises à jour, avec le réglage des mises à jour de
    /// l’application et au plus une fois par jour.
    pub(crate) fn startup_plugin_check(&mut self) -> Task<Message> {
        let now = crate::storage::now_secs();
        let due = now.saturating_sub(self.settings.last_plugin_check)
            >= crate::update::CHECK_EVERY.as_secs();
        if !self.settings.check_updates || !due {
            return Task::none();
        }
        if self.plugins.official_key.is_none() && self.plugins.github_plugins().is_empty() {
            return Task::none();
        }
        self.settings.last_plugin_check = now;
        self.save_settings();
        self.check_plugins()
    }

    /// Lance la vérification (réseau hors du fil de l’interface).
    fn check_plugins(&mut self) -> Task<Message> {
        if self.plugins.checking {
            return Task::none();
        }
        self.plugins.checking = true;
        self.plugins.check_error = None;
        let key = self.plugins.official_key.clone();
        let installed = self.plugins.github_plugins();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || plugin_install::check_all(key, installed))
                    .await
                    .unwrap_or_default()
            },
            |checked| Message::Plugin(PluginMsg::Checked(Box::new(checked))),
        )
    }

    /// Résultat de la vérification : liste retenue si elle n’est pas plus ancienne, versions
    /// publiées notées (rien n’est téléchargé : « Mettre à jour » le fera).
    pub(crate) fn plugins_checked(&mut self, checked: plugin_install::Checked) {
        self.plugins.checking = false;
        let mut errors = Vec::new();
        match checked.official {
            Some(Ok(fetched)) => {
                if let Err(e) = self.plugins.accept_official(&fetched) {
                    errors.push(e);
                }
            }
            Some(Err(e)) => errors.push(e),
            None => {}
        }
        for (id, latest) in checked.latest {
            match latest {
                Ok(version) => {
                    self.plugins.updates.insert(id, version);
                }
                Err(e) => errors.push(format!("{id} : {e}")),
            }
        }
        self.plugins.check_error = (!errors.is_empty()).then(|| errors.join(" · "));
        self.leave_stopped_plugin_page();
    }

    /// Cherche la dernière release d’un dépôt, hors du fil de l’interface.
    fn fetch_plugin(
        &mut self,
        repo: Repo,
        pinned_key: Option<String>,
        of: Option<UpdateOf>,
    ) -> Task<Message> {
        self.plugins.install = InstallState::Fetching(repo.to_string());
        let version = of.as_ref().map(|of| of.version.clone());
        let trust = self.plugins.trust();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    plugin_install::fetch(&repo, pinned_key.as_deref(), version.as_deref(), &trust)
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |result| Message::Plugin(PluginMsg::Fetched(of, result)),
        )
    }

    /// Installe un paquet vérifié que l’utilisateur a accepté, puis l’accorde avec les
    /// permissions choisies.
    pub(crate) fn install_plugin(&mut self, pending: Pending) {
        let verified = &pending.verified;
        let id = verified.manifest.id.clone();
        let repo = verified.repo.to_string();
        // Même id déjà présent (ou dossier refusé du même nom) : seulement une mise à jour
        // depuis le MÊME dépôt.
        let existing = self
            .plugins
            .entries
            .iter()
            .position(|e| e.found.manifest.id == id);
        let same_source = existing
            .and_then(|i| self.plugins.installed(i))
            .is_some_and(|installed| installed.repo.eq_ignore_ascii_case(&repo));
        let occupied = existing.is_some() || self.plugins.dir.join(&id).exists();
        if occupied && !same_source {
            self.plugins.install = InstallState::Failed(t!("plugins-install-conflict", id = id));
            return;
        }
        let result = (|| -> Result<(), String> {
            let approvals = self.plugins.approvals.as_mut().map_err(|e| e.clone())?;
            package::install(&self.plugins.dir, verified).map_err(|e| e.to_string())?;
            approvals
                .set_installed(
                    &id,
                    Installed {
                        repo: repo.clone(),
                        key: verified.key.clone(),
                    },
                )
                .map_err(|e| e.to_string())
        })();
        if let Err(e) = result {
            self.plugins.install = InstallState::Failed(t!("plugins-action-failed", error = e));
            return;
        }
        self.plugins.rescan();
        let granted: Vec<Permission> = pending.granted.iter().copied().collect();
        if let Some(index) = self
            .plugins
            .entries
            .iter()
            .position(|e| e.found.manifest.id == id && e.found.sha256 == verified.sha256)
        {
            self.change_approval(index, |approvals, found| approvals.approve(found, &granted));
        }
        self.plugins.install = InstallState::Info(t!(
            "plugins-install-done",
            name = verified.manifest.name.as_str(),
            version = verified.manifest.version.as_str()
        ));
    }

    /// Revient à la version précédente, réaccordée avec les permissions qu’avait la version
    /// quittée (seulement celles que la version remise demande).
    fn rollback_plugin(&mut self, index: usize) {
        let Some(entry) = self.plugins.entries.get(index) else {
            return;
        };
        let id = entry.found.manifest.id.clone();
        let granted = match &entry.status {
            Status::Ready(granted) => Some(granted.clone()),
            _ => None,
        };
        if let Err(e) = package::rollback(&self.plugins.dir, &id) {
            self.error(t!("plugins-action-failed", error = e.to_string()));
            return;
        }
        self.plugins.rescan();
        if let (Some(granted), Some(index)) = (
            granted,
            self.plugins
                .entries
                .iter()
                .position(|e| e.found.manifest.id == id),
        ) {
            self.change_approval(index, |approvals, found| approvals.approve(found, &granted));
        }
        // Le message d’une installation précédente ne doit pas rester affiché.
        if let Some(entry) = self
            .plugins
            .entries
            .iter()
            .find(|e| e.found.manifest.id == id)
        {
            self.plugins.install = InstallState::Info(t!(
                "plugins-rolled-back",
                name = entry.found.manifest.name.as_str(),
                version = entry.found.manifest.version.as_str()
            ));
        }
        self.leave_stopped_plugin_page();
    }

    /// Désinstalle : dossier du plugin, ses données, son accord et sa clé retenue.
    fn uninstall_plugin(&mut self, index: usize) {
        let Some(entry) = self.plugins.entries.get(index) else {
            return;
        };
        let id = entry.found.manifest.id.clone();
        let name = entry.found.manifest.name.clone();
        let result = (|| -> Result<(), String> {
            package::uninstall(&self.plugins.dir, &id).map_err(|e| e.to_string())?;
            if !self.plugins.data_dir.as_os_str().is_empty() {
                match std::fs::remove_dir_all(self.plugins.data_dir.join(&id)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(e.to_string());
                    }
                    _ => {}
                }
            }
            if let Ok(approvals) = &mut self.plugins.approvals {
                approvals.uninstalled(&id).map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.plugins.install =
                    InstallState::Info(t!("plugins-uninstalled", name = name.as_str()));
                let prefix = format!("{id}/");
                let before = self.settings.plugin_display.len();
                self.settings
                    .plugin_display
                    .retain(|key, _| !key.starts_with(&prefix));
                if self.settings.plugin_display.len() != before {
                    self.save_settings();
                }
            }
            Err(e) => {
                self.plugins.install = InstallState::Idle;
                self.error(t!("plugins-action-failed", error = e));
            }
        }
        self.plugins.rescan();
        self.leave_stopped_plugin_page();
    }

    /// Modifie l'accord d'un plugin, enregistre, puis relance ou arrête son fil.
    fn change_approval(
        &mut self,
        index: usize,
        change: impl FnOnce(&mut Approvals, &Found) -> std::io::Result<()>,
    ) {
        let Some(entry) = self.plugins.entries.get(index) else {
            return;
        };
        let found = entry.found.clone();
        let result = match &mut self.plugins.approvals {
            Ok(approvals) => change(approvals, &found).map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        };
        if let Err(e) = result {
            self.error(t!("plugins-save-failed", error = e));
        }
        self.plugins.refresh(index);
    }

    /// La page (ou la fenêtre) d'un plugin arrêté n'a plus de sens : retour à la page
    /// Plugins, fenêtre fermée.
    fn leave_stopped_plugin_page(&mut self) {
        let stopped = |app: &Self, page: PluginPage| {
            app.plugins
                .entries
                .get(usize::from(page.entry))
                .is_none_or(|e| e.run.is_none())
        };
        if let Some(popup) = self.plugin_popup
            && stopped(self, popup)
        {
            self.plugin_popup = None;
        }
        if let Page::Plugin(page) = self.page
            && stopped(self, page)
        {
            let _ = self.show_page(Page::Plugins);
        }
    }

    /// Affichage d’une section : choix de l’utilisateur, sinon celui du plugin.
    pub(crate) fn section_display(&self, page: PluginPage) -> SectionDisplay {
        let Some((entry, section)) = self.plugins.page(page) else {
            return SectionDisplay::Page;
        };
        let key = format!("{}/{}", entry.found.manifest.id, section.id);
        self.settings
            .plugin_display
            .get(&key)
            .copied()
            .unwrap_or(section.display)
    }

    /// Change l’affichage d’une section ; le choix du plugin n’est pas enregistré (le
    /// fichier ne garde que ce qui diffère).
    fn set_section_display(&mut self, index: usize, number: u8, display: SectionDisplay) {
        let Some(entry) = self.plugins.entries.get(index) else {
            return;
        };
        let Some(section) = entry.found.manifest.sections.get(usize::from(number)) else {
            return;
        };
        let key = format!("{}/{}", entry.found.manifest.id, section.id);
        if display == section.display {
            self.settings.plugin_display.remove(&key);
        } else {
            self.settings.plugin_display.insert(key, display);
        }
        self.save_settings();
        let page = u16::try_from(index).ok().map(|entry| PluginPage {
            entry,
            section: number,
        });
        // Une section affichée change de forme tout de suite.
        if page.is_some() && self.plugin_popup == page && display == SectionDisplay::Page {
            self.plugin_popup = None;
            if let Some(page) = page {
                let _ = self.show_page(Page::Plugin(page));
            }
        } else if let Some(page) = page.filter(|p| self.page == Page::Plugin(*p))
            && display == SectionDisplay::Popup
        {
            let _ = self.show_page(Page::Plugin(page));
        }
    }

    fn plugin_event(&mut self, index: usize, generation: u64, event: PluginEvent) -> Task<Message> {
        if let PluginEvent::Output(Output::Docker(request)) = event {
            if self.plugins.generation(index) != Some(generation) {
                return Task::none();
            }
            return self.plugin_docker_request(index, generation, request);
        }
        if let PluginEvent::Output(Output::App(request)) = event {
            if self.plugins.generation(index) != Some(generation) {
                return Task::none();
            }
            return self.plugin_app_request(index, generation, request);
        }
        let current = match (self.page, self.plugin_popup) {
            (_, Some(page)) | (Page::Plugin(page), None) if usize::from(page.entry) == index => {
                Some(page)
            }
            _ => None,
        };
        // Page du plugin affichée, sans fenêtre de SSHRUST par-dessus.
        let free = current.is_some()
            && self.modal.is_none()
            && self.palette.is_none()
            && self.lock_screen.is_none();
        let Some(run) = self
            .plugins
            .entries
            .get_mut(index)
            .and_then(|e| e.run.as_mut())
            .filter(|run| run.generation == generation)
        else {
            // Ancien lancement : ignoré.
            return Task::none();
        };
        match event {
            PluginEvent::Ready(worker) => {
                for event in run.pending.drain(..) {
                    worker.send(event);
                }
                run.worker = Some(worker);
                run.stopped = None;
                // Section déjà affichée (relance, changement de langue) : prévenue à nouveau.
                if let Some(page) = current {
                    self.plugin_opened(page);
                }
            }
            PluginEvent::Output(Output::View(view)) => {
                // Le texte tapé reste affiché tant que le plugin ne change pas lui-même la
                // valeur du champ (sinon un plugin qui redessine à chaque frappe sans reprendre
                // le texte rendrait la saisie impossible).
                let old = run.view.take();
                run.inputs.retain(|id, _| {
                    let before = old.as_ref().and_then(|v| input_value(v, id));
                    let after = input_value(&view, id);
                    after.is_some() && before == after
                });
                let placed = run.editors.sync(&view);
                run.view = Some(view);
                return Task::batch(placed.iter().map(|id| run.editors.place(index, id, free)));
            }
            PluginEvent::Output(Output::Refused { request, reason }) => {
                run.refusals.push_back(t!(
                    "plugin-refused",
                    request = request,
                    reason = crate::errors::plugin_refusal(&reason)
                ));
                while run.refusals.len() > MAX_REFUSALS {
                    run.refusals.pop_front();
                }
            }
            PluginEvent::Output(Output::Stopped(stop)) => {
                run.worker = None;
                run.stopped = Some(crate::errors::plugin_stop(&stop));
            }
            PluginEvent::Failed(message) => {
                run.worker = None;
                run.stopped = Some(message);
            }
            PluginEvent::Output(Output::Badge(badge)) => {
                run.badge = (!badge.text.is_empty()).then_some(badge);
            }
            PluginEvent::Output(Output::Docker(_) | Output::App(_)) => {}
        }
        Task::none()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sshrust_plugin::discovery::{MANIFEST_FILE, MODULE_FILE};

    pub(crate) fn temp_dir() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("sshrust-app-plugins-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Installe un plugin « hello » (module minimal) dans `root/plugins`.
    pub(crate) fn install(root: &Path, permissions: &str) -> PluginsState {
        let dir = root.join("plugins").join("hello");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!(
                "id = \"hello\"\nname = \"Hello\"\nversion = \"0.1.0\"\napi = \"0.1\"\n\
                 permissions = [{permissions}]\n\
                 [[section]]\nid = \"main\"\ntitle = {{ fr = \"Bonjour\", en = \"Hello\" }}\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join(MODULE_FILE), b"\0asm\x01\0\0\0").unwrap();
        PluginsState::load(
            &root.join("plugins"),
            &root.join("plugin-data"),
            &root.join("plugins.toml"),
        )
    }

    #[test]
    fn a_new_plugin_shows_no_section_until_it_is_approved() {
        let root = temp_dir();
        let mut state = install(&root, "\"storage\"");
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].status, Status::New);
        assert!(state.sections().is_empty());
        assert!(state.subscriptions().is_empty());

        let found = state.entries[0].found.clone();
        state
            .approvals
            .as_mut()
            .unwrap()
            .approve(&found, &[Permission::Storage])
            .unwrap();
        state.refresh(0);
        assert_eq!(
            state.entries[0].status,
            Status::Ready(vec![Permission::Storage])
        );
        let sections = state.sections();
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].1, "Bonjour");
        assert_eq!(state.subscriptions().len(), 1);

        // Fichier remplacé : plus de section, accord redemandé.
        std::fs::write(
            root.join("plugins/hello").join(MODULE_FILE),
            b"\0asm\x01\0\0\0\0",
        )
        .unwrap();
        state.rescan();
        assert_eq!(state.entries[0].status, Status::Changed);
        assert!(state.sections().is_empty());
    }

    #[test]
    fn approving_in_the_settings_adds_the_section_and_its_page() {
        use sshrust_plugin::api::{ButtonStyle, TableRow, TextStyle, Tone};
        let root = temp_dir();
        let mut app = App::with(None, crate::settings::Settings::default(), None);
        app.plugins = install(&root, "\"hosts.read\", \"storage\"");
        assert!(app.plugins.sections().is_empty());

        // Accord avec une permission refusée.
        let _ = app.update(Message::Plugin(PluginMsg::Ask(0)));
        let _ = app.update(Message::Plugin(PluginMsg::AskPermission(
            Permission::HostsRead,
            false,
        )));
        let _ = app.view();
        let _ = app.update(Message::Plugin(PluginMsg::Approve));
        assert_eq!(
            app.plugins.entries[0].status,
            Status::Ready(vec![Permission::Storage])
        );
        let sections = app.plugins.sections();
        assert_eq!(sections.len(), 1);

        // Page affichée : le plugin en sera prévenu dès que son fil sera prêt.
        let page = Page::Plugin(sections[0].0);
        let _ = app.update(Message::ShowPage(page));
        assert_eq!(app.current_page(), page);
        let run = app.plugins.entries[0].run.as_mut().unwrap();
        assert_eq!(
            run.pending,
            vec![Event::Open {
                section: "main".into()
            }]
        );
        // Tous les éléments possibles se dessinent.
        run.view = Some(View::Column {
            children: vec![
                View::Text {
                    text: "Titre".into(),
                    style: TextStyle::Title,
                },
                View::Row {
                    children: vec![
                        View::Button {
                            id: "b".into(),
                            label: "Go".into(),
                            style: ButtonStyle::Danger,
                            enabled: false,
                        },
                        View::Badge {
                            text: "ok".into(),
                            tone: Tone::Success,
                        },
                    ],
                },
                View::Card {
                    children: vec![
                        View::Input {
                            id: "i".into(),
                            value: "v".into(),
                            placeholder: "p".into(),
                        },
                        View::Toggle {
                            id: "t".into(),
                            label: "T".into(),
                            value: true,
                        },
                        View::Select {
                            id: "s".into(),
                            options: vec!["a".into(), "b".into()],
                            selected: Some("a".into()),
                        },
                    ],
                },
                View::Table {
                    id: "tab".into(),
                    columns: vec!["Nom".into()],
                    rows: vec![TableRow {
                        id: "r1".into(),
                        cells: vec!["web".into()],
                    }],
                },
                View::Log {
                    lines: vec!["ligne".into()],
                },
                View::Divider,
                View::Space,
            ],
        });
        let _ = app.view();
        // La saisie reste affichée en attendant la page suivante du plugin.
        let _ = app.update(Message::Plugin(PluginMsg::Ui(
            0,
            UiEvent::Input {
                id: "i".into(),
                value: "abc".into(),
            },
        )));
        let run = app.plugins.entries[0].run.as_ref().unwrap();
        assert_eq!(run.inputs.get("i").map(String::as_str), Some("abc"));
        assert_eq!(run.pending.len(), 2);
        // Le plugin redessine sans reprendre le texte : il reste ; il vide le champ : vidé.
        let field = |value: &str| View::Input {
            id: "i".into(),
            value: value.into(),
            placeholder: String::new(),
        };
        let generation = app.plugins.entries[0].run.as_ref().unwrap().generation;
        app.plugins.entries[0].run.as_mut().unwrap().view = Some(field("v"));
        let view = |value: &str| {
            Message::Plugin(PluginMsg::Event(
                0,
                generation,
                PluginEvent::Output(Output::View(field(value))),
            ))
        };
        let _ = app.update(view("v"));
        let inputs = |app: &App| app.plugins.entries[0].run.as_ref().unwrap().inputs.clone();
        assert_eq!(inputs(&app).get("i").map(String::as_str), Some("abc"));
        let _ = app.update(view(""));
        assert!(inputs(&app).is_empty());

        // Désactivé : plus de section, retour aux réglages.
        let _ = app.update(Message::Plugin(PluginMsg::Enable(0, false)));
        assert!(app.plugins.sections().is_empty());
        assert_eq!(app.current_page(), Page::Plugins);
        let _ = app.view();
    }

    #[test]
    fn a_popup_section_opens_over_the_page_and_the_user_can_make_it_a_page() {
        use iced::keyboard::{Key, Location, Modifiers, key::Named};
        let root = temp_dir();
        let dir = root.join("plugins/hello");
        let mut settings = crate::settings::Settings::default();
        let settings_file = root.join("settings.toml");
        let mut app = App::with(None, settings.clone(), None);
        app.settings_path = Some(settings_file.clone());
        app.plugins = install(&root, "");
        // Le plugin demande une fenêtre pour sa section.
        let manifest = std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            format!("{manifest}display = \"popup\"\n"),
        )
        .unwrap();
        let _ = app.update(Message::Plugin(PluginMsg::Rescan));
        let _ = app.update(Message::Plugin(PluginMsg::Ask(0)));
        let _ = app.update(Message::Plugin(PluginMsg::Approve));
        let section = app.plugins.sections()[0].0;

        // Ouverte depuis la page Hôtes : la page reste, la fenêtre s'ouvre par-dessus.
        let _ = app.update(Message::ShowPage(Page::Hosts));
        let _ = app.update(Message::ShowPage(Page::Plugin(section)));
        assert_eq!(app.current_page(), Page::Hosts);
        assert_eq!(app.plugin_popup, Some(section));
        assert_eq!(
            app.plugins.entries[0].run.as_ref().unwrap().pending,
            vec![Event::Open {
                section: "main".into()
            }]
        );
        let _ = app.view();
        // Échap la ferme.
        let escape = Key::Named(Named::Escape);
        let _ = app.key(
            &escape,
            &escape,
            Location::Standard,
            Modifiers::empty(),
            None,
        );
        assert_eq!(app.plugin_popup, None);

        // L'utilisateur choisit « Page » : enregistré, et la section prend tout l'écran.
        let _ = app.update(Message::ShowPage(Page::Plugin(section)));
        let _ = app.update(Message::Plugin(PluginMsg::Display(
            0,
            0,
            SectionDisplay::Page,
        )));
        assert_eq!(app.plugin_popup, None);
        assert_eq!(app.current_page(), Page::Plugin(section));
        settings.plugin_display = [("hello/main".into(), SectionDisplay::Page)].into();
        assert_eq!(crate::settings::Settings::load(&settings_file), settings);
        // Revenir au choix du plugin n'enregistre rien de plus.
        let _ = app.update(Message::Plugin(PluginMsg::Display(
            0,
            0,
            SectionDisplay::Popup,
        )));
        assert!(app.settings.plugin_display.is_empty());
        assert_eq!(app.plugin_popup, Some(section));
        let _ = app.view();

        // Plugin arrêté : la fenêtre se ferme.
        let _ = app.update(Message::Plugin(PluginMsg::Enable(0, false)));
        assert_eq!(app.plugin_popup, None);
    }

    #[test]
    fn plugins_see_hosts_without_any_secret() {
        let host = Host {
            passwords: Vec::new(),
            id: 3,
            name: "web".into(),
            address: "10.0.0.3".into(),
            port: 2222,
            user: "admin".into(),
            auth: sshrust_core::HostAuth::Key {
                path: "/home/me/.ssh/id_ed25519".into(),
            },
            group: Some("Prod/Paris".into()),
            tags: Vec::new(),
            fingerprint: Some("SHA256:abc".into()),
            last_connected: None,
            tunnels: Vec::new(),
            jump: None,
            import_jump: None,
            highlights: Vec::new(),
            buttons: Vec::new(),
            log: false,
            color: None,
            actions: Vec::new(),
            protocol: Default::default(),
            serial: None,
        };
        let info = host_info(&host);
        let json = serde_json::to_string(&info).unwrap();
        assert!(!json.contains("id_ed25519") && !json.contains("SHA256"));
        assert_eq!(info.folder.as_deref(), Some("Prod/Paris"));
        assert_eq!(info.protocol, "ssh");
    }

    /// Fichiers servis par le faux GitHub, modifiables pendant le test.
    type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    /// Faux GitHub local : sert les chemins de `files` (une requête par connexion). Le
    /// contenu peut changer pendant le test (nouvelle release).
    fn fake_github() -> (String, Files) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let files: Files = Arc::default();
        let served = files.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let files = served.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let path = line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .trim_start_matches('/')
                        .to_owned();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" {
                            break;
                        }
                    }
                    let body = files.lock().unwrap().get(&path).cloned();
                    let (status, body) = match body {
                        Some(body) => ("200 OK", body),
                        None => ("404 Not Found", Vec::new()),
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                });
            }
        });
        (base, files)
    }

    /// Publie une release de « hello » signée par `key`, comme le ferait son workflow.
    fn publish(
        files: &Mutex<HashMap<String, Vec<u8>>>,
        base: &str,
        version: &str,
        key: &sshrust_plugin::test_sign::TestKey,
        wasm: &[u8],
    ) {
        let manifest = format!(
            "id = \"hello\"\nname = \"Hello\"\nversion = \"{version}\"\napi = \"0.1\"\n\
             permissions = [\"hosts.read\", \"storage\"]\npublic_key = \"{}\"\n\n\
             [[section]]\nid = \"main\"\ntitle = {{ fr = \"Bonjour\" }}\n",
            key.public()
        );
        let toml = format!("hello-{version}.toml");
        let module = format!("hello-{version}.wasm");
        let mut files = files.lock().unwrap();
        let mut assets = Vec::new();
        for (name, bytes) in [
            (toml.clone(), manifest.clone().into_bytes()),
            (
                format!("{toml}.minisig"),
                key.sign(manifest.as_bytes(), &toml).into_bytes(),
            ),
            (module.clone(), wasm.to_vec()),
            (
                format!("{module}.minisig"),
                key.sign(wasm, &module).into_bytes(),
            ),
        ] {
            assets.push(format!(
                "{{\"name\":\"{name}\",\"browser_download_url\":\"{base}dl/{name}\",\"size\":{}}}",
                bytes.len()
            ));
            files.insert(format!("dl/{name}"), bytes);
        }
        files.insert(
            "repos/me/hello/releases/latest".into(),
            format!(
                "{{\"tag_name\":\"v{version}\",\"html_url\":\"\",\"assets\":[{}]}}",
                assets.join(",")
            )
            .into_bytes(),
        );
    }

    fn fetched(base: &str, key: Option<&str>, installed: Option<&str>) -> Result<Fetched, String> {
        let repo = Repo::parse("me/hello").unwrap();
        crate::plugin_install::fetch_from(base, true, &repo, key, installed, &Trust::default())
    }

    /// Publie la liste officielle signée par la clé « plugins » `key`.
    fn publish_list(
        files: &Mutex<HashMap<String, Vec<u8>>>,
        base: &str,
        list: &str,
        key: &sshrust_plugin::test_sign::TestKey,
    ) {
        let mut files = files.lock().unwrap();
        files.insert("dl/official.toml".into(), list.as_bytes().to_vec());
        files.insert(
            "dl/official.toml.minisig".into(),
            key.sign(list.as_bytes(), "official.toml").into_bytes(),
        );
        files.insert(
            format!("repos/{}/releases/latest", crate::plugin_install::OFFICIAL_REPO),
            format!(
                "{{\"tag_name\":\"v1\",\"assets\":[\
                 {{\"name\":\"official.toml\",\"browser_download_url\":\"{base}dl/official.toml\"}},\
                 {{\"name\":\"official.toml.minisig\",\"browser_download_url\":\"{base}dl/official.toml.minisig\"}}]}}"
            )
            .into_bytes(),
        );
    }

    /// Ajoute le catalogue (signé sous le nom `signed_as`) à la release de la liste.
    fn publish_catalog(
        files: &Mutex<HashMap<String, Vec<u8>>>,
        base: &str,
        catalog: &str,
        key: &sshrust_plugin::test_sign::TestKey,
        signed_as: &str,
    ) {
        let mut files = files.lock().unwrap();
        files.insert("dl/catalog.toml".into(), catalog.as_bytes().to_vec());
        files.insert(
            "dl/catalog.toml.minisig".into(),
            key.sign(catalog.as_bytes(), signed_as).into_bytes(),
        );
        let latest = format!(
            "repos/{}/releases/latest",
            crate::plugin_install::OFFICIAL_REPO
        );
        let json = String::from_utf8(files[&latest].clone()).unwrap().replace(
            "]}",
            &format!(
                ",{{\"name\":\"catalog.toml\",\"browser_download_url\":\"{base}dl/catalog.toml\"}},\
                 {{\"name\":\"catalog.toml.minisig\",\"browser_download_url\":\"{base}dl/catalog.toml.minisig\"}}]}}"
            ),
        );
        files.insert(latest, json.into_bytes());
    }

    #[test]
    fn official_plugins_are_offered_with_their_catalog_and_install_in_one_click() {
        use crate::plugin_install::check_all_from;
        use sshrust_plugin::test_sign::TestKey;
        let root = temp_dir();
        let mut app = App::with(None, crate::settings::Settings::default(), None);
        let plugins_dir = root.join("plugins");
        app.plugins =
            PluginsState::load(&plugins_dir, &root.join("data"), &root.join("plugins.toml"));
        let plugins_key = TestKey::new(30);
        app.plugins.official_key = Some(plugins_key.public());
        let (base, files) = fake_github();
        let msg = |m: PluginMsg| Message::Plugin(m);
        let _ = app.view();

        let list = "serial = 2\n\n[[plugin]]\nid = \"hello\"\nrepo = \"me/hello\"\n";
        let catalog = "[[plugin]]\nid = \"hello\"\nname = { fr = \"Bonjour\", en = \"Hello\" }\ndescription = { fr = \"Un exemple\", en = \"An example\" }\n";
        // Catalogue signé sous un autre nom : liste acceptée, catalogue écarté.
        publish_list(&files, &base, list, &plugins_key);
        publish_catalog(&files, &base, catalog, &plugins_key, "official.toml");
        let checked = check_all_from(&base, true, Some(&plugins_key.public()), &[]);
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        assert_eq!(app.plugins.official.as_ref().map(|l| l.serial), Some(2));
        assert!(app.plugins.catalog.is_none());
        let _ = app.view();

        // Bien signé : retenu, gardé sur le disque et relu au démarrage suivant.
        publish_catalog(&files, &base, catalog, &plugins_key, "catalog.toml");
        let checked = check_all_from(&base, true, Some(&plugins_key.public()), &[]);
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        let entry = app
            .plugins
            .catalog
            .as_ref()
            .and_then(|c| c.entry("hello"))
            .cloned();
        assert_eq!(
            entry.map(|e| e.name.get("en").to_owned()).as_deref(),
            Some("Hello")
        );
        let mut again =
            PluginsState::load(&plugins_dir, &root.join("data"), &root.join("plugins.toml"));
        again.official_key = Some(plugins_key.public());
        again.load_official();
        assert!(again.catalog.is_some_and(|c| c.entry("hello").is_some()));
        let _ = app.view();

        // Un clic : recherche dans le dépôt listé, puis la carte de confirmation habituelle.
        let _ = app.update(msg(PluginMsg::InstallOfficial("me/hello".into())));
        assert!(matches!(&app.plugins.install, InstallState::Fetching(repo) if repo == "me/hello"));
        assert_eq!(app.plugins.repo_input, "me/hello");
        let _ = app.view();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn official_plugins_are_listed_signed_reserved_revoked_and_updated() {
        use crate::plugin_install::{check_all_from, fetch_from};
        use sshrust_plugin::test_sign::TestKey;
        let root = temp_dir();
        let plugins_dir = root.join("plugins");
        let mut app = App::with(None, crate::settings::Settings::default(), None);
        app.plugins =
            PluginsState::load(&plugins_dir, &root.join("data"), &root.join("plugins.toml"));
        let plugins_key = TestKey::new(20);
        let author = TestKey::new(21);
        app.plugins.official_key = Some(plugins_key.public());
        let (base, files) = fake_github();
        let msg = |m: PluginMsg| Message::Plugin(m);
        let hello = Repo::parse("me/hello").unwrap();

        // Liste n° 2 : « hello » est le plugin officiel publié par me/hello.
        let list = "serial = 2\n\n[[plugin]]\nid = \"hello\"\nrepo = \"me/hello\"\n";
        publish_list(&files, &base, list, &plugins_key);
        let checked = check_all_from(&base, true, Some(&plugins_key.public()), &[]);
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        assert_eq!(app.plugins.official.as_ref().map(|l| l.serial), Some(2));
        assert!(app.plugins.check_error.is_none());
        // Gardée sur le disque et relue (revérifiée) au prochain lancement.
        let again = PluginsState {
            official_key: Some(plugins_key.public()),
            ..PluginsState::load(&plugins_dir, &root.join("data"), &root.join("plugins.toml"))
        };
        let mut again = again;
        again.load_official();
        assert_eq!(again.official.map(|l| l.serial), Some(2));

        // Release signée par l'auteur pour un dépôt officiel : refusée (clé « plugins » exigée).
        publish(&files, &base, "1.0.0", &author, b"\0asm-v1");
        let trust = app.plugins.trust();
        assert!(fetch_from(&base, true, &hello, None, None, &trust).is_err());
        // Signée par la clé « plugins » : officielle, pastille verte une fois installée.
        publish(&files, &base, "1.0.0", &plugins_key, b"\0asm-v1");
        let Ok(Fetched::New(verified)) = fetch_from(&base, true, &hello, None, None, &trust) else {
            panic!("official release refused");
        };
        assert!(verified.official);
        let _ = app.update(msg(PluginMsg::Fetched(None, Ok(Fetched::New(verified)))));
        let _ = app.view();
        let _ = app.update(msg(PluginMsg::ConfirmInstall));
        assert!(app.plugins.is_official(0));
        let _ = app.view();

        // Un autre dépôt ne peut pas prendre l'identifiant réservé.
        let other = Repo::parse("someone/hello").unwrap();
        let latest = files.lock().unwrap()["repos/me/hello/releases/latest"].clone();
        files
            .lock()
            .unwrap()
            .insert("repos/someone/hello/releases/latest".into(), latest);
        let reserved = fetch_from(&base, true, &other, None, None, &trust).unwrap_err();
        assert!(reserved.contains("réservé"), "{reserved}");

        // Nouvelle version publiée : notée au démarrage (rien de téléchargé), comptée.
        publish(&files, &base, "1.1.0", &plugins_key, b"\0asm-v2");
        let checked = check_all_from(
            &base,
            true,
            Some(&plugins_key.public()),
            &app.plugins.github_plugins(),
        );
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        assert_eq!(app.plugins.update_for(0), Some("1.1.0"));
        assert_eq!(app.plugins.update_count(), 1);
        let _ = app.view();

        // Liste n° 3 : la version 1.0.0 installée est retirée → arrêtée, plus de section.
        let revoking = format!(
            "{}\n[[revoked]]\nid = \"hello\"\nversion = \"1.0.0\"\n",
            list
        )
        .replace("serial = 2", "serial = 3");
        publish_list(&files, &base, &revoking, &plugins_key);
        let checked = check_all_from(&base, true, Some(&plugins_key.public()), &[]);
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        assert!(app.plugins.is_revoked(0));
        assert!(app.plugins.entries[0].run.is_none());
        assert!(app.plugins.sections().is_empty());
        let _ = app.view();
        // Et elle ne s'installe plus.
        publish(&files, &base, "1.0.0", &plugins_key, b"\0asm-v1");
        assert!(fetch_from(&base, true, &hello, None, None, &app.plugins.trust()).is_err());

        // Une liste plus ancienne (rejouée) est refusée : la n° 3 reste.
        publish_list(&files, &base, list, &plugins_key);
        let checked = check_all_from(&base, true, Some(&plugins_key.public()), &[]);
        let _ = app.update(msg(PluginMsg::Checked(Box::new(checked))));
        assert_eq!(app.plugins.official.as_ref().map(|l| l.serial), Some(3));
        assert!(app.plugins.check_error.is_some());
    }

    #[test]
    fn a_plugin_from_github_is_installed_updated_rolled_back_and_uninstalled() {
        use sshrust_plugin::test_sign::TestKey;
        let root = temp_dir();
        let plugins_dir = root.join("plugins");
        let mut app = App::with(None, crate::settings::Settings::default(), None);
        app.plugins =
            PluginsState::load(&plugins_dir, &root.join("data"), &root.join("plugins.toml"));
        let (base, files) = fake_github();
        let key = TestKey::new(3);
        let msg = |m: PluginMsg| Message::Plugin(m);

        // Aucune release : message clair.
        assert!(fetched(&base, None, None).is_err());

        publish(&files, &base, "1.0.0", &key, b"\0asm-v1");
        let first = fetched(&base, None, None).unwrap();
        let _ = app.update(msg(PluginMsg::Fetched(None, Ok(first))));
        assert!(matches!(app.plugins.install, InstallState::Ready(_)));
        let _ = app.view();
        // Rien d'écrit avant l'accord.
        assert!(!plugins_dir.join("hello").exists());
        let _ = app.update(msg(PluginMsg::PendingPermission(
            Permission::HostsRead,
            false,
        )));
        let _ = app.update(msg(PluginMsg::ConfirmInstall));
        assert_eq!(app.plugins.entries.len(), 1);
        assert_eq!(
            app.plugins.entries[0].status,
            Status::Ready(vec![Permission::Storage])
        );
        let installed = app.plugins.installed(0).unwrap().clone();
        assert_eq!(installed.repo, "me/hello");
        assert_eq!(installed.key, key.public());
        assert_eq!(app.plugins.sections().len(), 1);

        // Mise à jour signée par la même clé : la permission refusée reste refusée.
        publish(&files, &base, "1.1.0", &key, b"\0asm-v2");
        let update = fetched(&base, Some(&installed.key), Some("1.0.0")).unwrap();
        let of = UpdateOf {
            name: "Hello".into(),
            version: "1.0.0".into(),
        };
        let _ = app.update(msg(PluginMsg::Fetched(Some(of), Ok(update))));
        let InstallState::Ready(pending) = &app.plugins.install else {
            panic!("no pending update");
        };
        assert_eq!(
            pending.granted.iter().copied().collect::<Vec<_>>(),
            vec![Permission::Storage]
        );
        let _ = app.view();
        let _ = app.update(msg(PluginMsg::ConfirmInstall));
        let entry = &app.plugins.entries[0];
        assert_eq!(entry.found.manifest.version, "1.1.0");
        assert_eq!(entry.previous.as_deref(), Some("1.0.0"));
        assert_eq!(entry.status, Status::Ready(vec![Permission::Storage]));

        // Rien de plus récent : « à jour ».
        assert!(matches!(
            fetched(&base, Some(&installed.key), Some("1.1.0")),
            Ok(Fetched::UpToDate)
        ));
        // Version suivante signée par une autre clé : refusée.
        publish(&files, &base, "1.2.0", &TestKey::new(4), b"\0asm-v3");
        let refused = fetched(&base, Some(&installed.key), Some("1.1.0"));
        assert!(refused.is_err(), "{refused:?}");

        // Retour à la version précédente, accordée comme avant.
        let _ = app.update(msg(PluginMsg::Rollback(0)));
        let entry = &app.plugins.entries[0];
        assert_eq!(entry.found.manifest.version, "1.0.0");
        assert_eq!(entry.previous.as_deref(), Some("1.1.0"));
        assert_eq!(entry.status, Status::Ready(vec![Permission::Storage]));
        assert!(matches!(&app.plugins.install, InstallState::Info(m) if m.contains("1.0.0")));

        // Désinstallation confirmée : dossier, données, accord et clé oubliés.
        std::fs::create_dir_all(root.join("data/hello")).unwrap();
        let _ = app.update(msg(PluginMsg::Uninstall(0)));
        let _ = app.view();
        let _ = app.update(msg(PluginMsg::ConfirmUninstall));
        assert!(app.plugins.entries.is_empty());
        assert!(matches!(&app.plugins.install, InstallState::Info(m) if m.contains("désinstallé")));
        assert!(!plugins_dir.join("hello").exists());
        assert!(!root.join("data/hello").exists());
        let approvals = Approvals::load(&root.join("plugins.toml")).unwrap();
        assert!(approvals.get("hello").is_none() && approvals.installed("hello").is_none());

        // Même id déjà copié à la main : installation depuis GitHub refusée.
        install(&root, "\"storage\"");
        app.plugins.rescan();
        publish(&files, &base, "2.0.0", &key, b"\0asm-v4");
        let again = fetched(&base, None, None).unwrap();
        let _ = app.update(msg(PluginMsg::Fetched(None, Ok(again))));
        let _ = app.update(msg(PluginMsg::ConfirmInstall));
        assert!(matches!(app.plugins.install, InstallState::Failed(_)));
        assert_eq!(app.plugins.entries[0].found.manifest.version, "0.1.0");
    }

    #[test]
    fn enter_in_a_plugin_field_shows_the_plugin_value_again() {
        let root = temp_dir();
        let mut app = App::with(None, crate::settings::Settings::default(), None);
        app.plugins = install(&root, "\"storage\"");
        let found = app.plugins.entries[0].found.clone();
        app.plugins
            .approvals
            .as_mut()
            .unwrap()
            .approve(&found, &[])
            .unwrap();
        app.plugins.refresh(0);
        let field = |value: &str| View::Input {
            id: "note".into(),
            value: value.into(),
            placeholder: String::new(),
        };
        let run = app.plugins.entries[0].run.as_mut().unwrap();
        run.view = Some(field(""));
        let _ = app.update(Message::Plugin(PluginMsg::Ui(
            0,
            UiEvent::Input {
                id: "note".into(),
                value: "check backups".into(),
            },
        )));
        let run = app.plugins.entries[0].run.as_ref().unwrap();
        assert_eq!(
            run.inputs.get("note").map(String::as_str),
            Some("check backups")
        );
        let _ = app.update(Message::Plugin(PluginMsg::Ui(
            0,
            UiEvent::Submit { id: "note".into() },
        )));
        let run = app.plugins.entries[0].run.as_ref().unwrap();
        assert!(!run.inputs.contains_key("note"));
    }
}
