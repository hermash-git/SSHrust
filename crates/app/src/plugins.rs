//! Plugins dans l'app (étape 27a-2) : plugins trouvés sur le disque, accords, un fil par
//! plugin accordé et activé (abonnement iced), sections dans la barre latérale.
//!
//! Le moteur (`sshrust-plugin`) ne connaît pas l'interface : ici, ses messages deviennent des
//! `Message` et les gestes de l'utilisateur des événements pour le plugin.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use iced::futures::{SinkExt, Stream};
use iced::{Subscription, Task};
use sshrust_core::{Host, Protocol};
use sshrust_plugin::api::{Event, HostInfo, Permission, UiEvent, View};
use sshrust_plugin::runtime::FUEL_PER_EVENT;
use sshrust_plugin::{Approvals, Found, Output, SharedHosts, Start, Status, Storage, Worker};

use crate::app::{App, Message, Page};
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
    /// Raison de l'arrêt (traduite).
    pub stopped: Option<String>,
    /// Demandes refusées, les plus récentes à la fin (traduites).
    pub refusals: VecDeque<String>,
}

/// Accord en cours de saisie (Réglages › Plugins).
#[derive(Debug, Clone)]
pub struct Ask {
    pub entry: usize,
    pub granted: BTreeSet<Permission>,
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
    /// Hôtes vus par les plugins (sans secret), mis à jour à chaque enregistrement.
    pub hosts: SharedHosts,
    next_generation: u64,
}

#[derive(Debug, Clone)]
pub enum PluginMsg {
    /// Message d'un fil (indice de l'entrée, lancement).
    Event(usize, u64, PluginEvent),
    /// Geste dans la page d'un plugin.
    Ui(usize, UiEvent),
    Rescan,
    Ask(usize),
    AskPermission(Permission, bool),
    Approve,
    CancelAsk,
    Enable(usize, bool),
    Grant(usize, Permission, bool),
    Forget(usize),
    Restart(usize),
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
            hosts: Arc::new(Mutex::new(Vec::new())),
            next_generation: 0,
        };
        state.rescan();
        state
    }

    /// Relit les accords et les dossiers ; tous les fils sont arrêtés puis relancés.
    pub fn rescan(&mut self) {
        self.ask = None;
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

    /// Recalcule l'état d'une entrée et lance ou arrête son fil.
    fn refresh(&mut self, index: usize) {
        let status = match &self.approvals {
            Ok(approvals) => approvals.status(&self.entries[index].found),
            // Accords illisibles : rien n'est accordé.
            Err(_) => Status::New,
        };
        let generation = self.next_generation + 1;
        let entry = &mut self.entries[index];
        let ready = matches!(status, Status::Ready(_));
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
                let sha256 = self
                    .approvals
                    .as_ref()
                    .ok()?
                    .get(&entry.found.manifest.id)?
                    .sha256
                    .clone();
                let launch = Launch {
                    entry: index,
                    generation: run.generation,
                    lang: lang.clone(),
                    found: entry.found.clone(),
                    sha256,
                    granted: granted.clone(),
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
        View::Column { children } | View::Row { children } | View::Card { children } => {
            children.iter().find_map(|child| input_value(child, id))
        }
        View::Input { id: own, value, .. } if own == id => Some(value),
        _ => None,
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
                self.plugin_event(index, generation, event)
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
                self.plugins.send(index, Event::Ui(event));
            }
            PluginMsg::Rescan => {
                self.plugins.rescan();
                if matches!(self.page, Page::Plugin(_)) {
                    return self.show_page(Page::Settings);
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
        }
        Task::none()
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

    /// La page d'un plugin arrêté n'a plus de sens : retour aux réglages.
    fn leave_stopped_plugin_page(&mut self) {
        if let Page::Plugin(page) = self.page
            && self
                .plugins
                .entries
                .get(usize::from(page.entry))
                .is_none_or(|e| e.run.is_none())
        {
            let _ = self.show_page(Page::Settings);
        }
    }

    fn plugin_event(&mut self, index: usize, generation: u64, event: PluginEvent) {
        let current = match self.page {
            Page::Plugin(page) if usize::from(page.entry) == index => Some(page),
            _ => None,
        };
        let Some(run) = self
            .plugins
            .entries
            .get_mut(index)
            .and_then(|e| e.run.as_mut())
            .filter(|run| run.generation == generation)
        else {
            // Ancien lancement : ignoré.
            return;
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
                run.view = Some(view);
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
        }
    }
}

#[cfg(test)]
mod tests {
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
        assert_eq!(app.current_page(), Page::Settings);
        let _ = app.view();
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
}
