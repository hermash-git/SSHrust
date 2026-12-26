//! Un fil par plugin : charge le module, lui envoie les événements dans l'ordre, vérifie
//! chaque demande contre les permissions accordées et l'exécute (le plugin ne touche jamais
//! lui-même aux hôtes ni au disque). L'interface n'attend jamais ce fil.

use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use sshrust_plugin_api::{API, Badge, Event, HostInfo, Permission, Request, View};

use crate::{LoadError, Plugin, RunError, Storage, StorageError};

/// Liste des hôtes telle que les plugins la voient (sans secret), tenue à jour par l'app.
pub type SharedHosts = Arc<Mutex<Vec<HostInfo>>>;

/// Événements traités au plus pour un seul événement de SSHRUST (réponses aux demandes
/// comprises) : au-delà, le plugin tourne en rond et il est arrêté.
pub const MAX_CHAIN: usize = 32;

/// Pourquoi un plugin s'est arrêté.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Stop {
    #[error(transparent)]
    Load(#[from] LoadError),
    #[error(transparent)]
    Run(#[from] RunError),
    #[error("the plugin sent requests in an endless chain")]
    RequestLoop,
}

/// Message du fil vers l'interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Nouvelle page à afficher.
    View(View),
    /// Demande Docker permise (permission et hôte vérifiés) : SSHRUST l'exécute hors de ce
    /// fil et renvoie la réponse au plugin par [`Worker::send`].
    Docker(Request),
    /// Autre demande permise exécutée par l'interface (état Tailscale, hôtes proposés,
    /// minuterie) ; réponse renvoyée par [`Worker::send`].
    App(Request),
    /// Nouvelle pastille des sections du plugin (API 0.4).
    Badge(Badge),
    /// Demande refusée (affichée sur la page du plugin).
    Refused {
        request: &'static str,
        reason: Refusal,
    },
    /// Le plugin est arrêté ; plus aucun message ne suivra.
    Stopped(Stop),
}

/// Pourquoi une demande a été refusée.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("permission {:?} not granted", .0.name())]
    NotGranted(Permission),
    #[error("Docker is not allowed on host {0}")]
    DockerHost(u64),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

/// Ce qu'il faut pour lancer un plugin.
pub struct Start {
    pub id: String,
    /// Module déjà vérifié (empreinte accordée).
    pub wasm: Vec<u8>,
    /// Langue de l'interface (`fr`, `en`).
    pub lang: String,
    pub granted: Vec<Permission>,
    /// Hôtes où Docker est permis (avec [`Permission::Docker`]).
    pub docker_hosts: Vec<u64>,
    pub storage: Storage,
    pub hosts: SharedHosts,
    /// Calcul permis par événement ([`crate::runtime::FUEL_PER_EVENT`] en temps normal).
    pub fuel: u64,
}

/// Fil d'un plugin. Le lâcher arrête le plugin après l'événement en cours (au plus le temps
/// de calcul permis), sans attendre.
#[derive(Debug, Clone)]
pub struct Worker {
    events: mpsc::Sender<Event>,
}

impl Worker {
    /// Lance le fil ; `out` reçoit les messages (depuis ce fil).
    pub fn spawn(
        start: Start,
        mut out: impl FnMut(Output) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (events, inbox) = mpsc::channel::<Event>();
        std::thread::Builder::new()
            .name(format!("sshrust-plugin-{}", start.id))
            .spawn(move || run(start, &inbox, &mut out))?;
        Ok(Self { events })
    }

    /// Envoie un événement ; `false` si le plugin est arrêté.
    pub fn send(&self, event: Event) -> bool {
        self.events.send(event).is_ok()
    }
}

fn run(start: Start, inbox: &mpsc::Receiver<Event>, out: &mut dyn FnMut(Output)) {
    let Start {
        wasm,
        lang,
        granted,
        docker_hosts,
        mut storage,
        hosts,
        fuel,
        ..
    } = start;
    let mut plugin = match Plugin::load_with_fuel(&wasm, fuel) {
        Ok(plugin) => plugin,
        Err(e) => return out(Output::Stopped(e.into())),
    };
    drop(wasm);
    let mut host = Host {
        granted: &granted,
        docker_hosts: &docker_hosts,
        storage: &mut storage,
        hosts: &hosts,
    };
    let init = Event::Init {
        api: API.into(),
        lang,
        granted: granted.clone(),
        docker_hosts: if granted.contains(&Permission::Docker) {
            docker_hosts.clone()
        } else {
            Vec::new()
        },
    };
    let mut next = Some(init);
    while let Some(event) = next.take().or_else(|| inbox.recv().ok()) {
        if let Err(stop) = chain(&mut plugin, &mut host, event, out) {
            return out(Output::Stopped(stop));
        }
    }
}

/// Envoie un événement puis les réponses à ses demandes, dans l'ordre.
fn chain(
    plugin: &mut Plugin,
    host: &mut Host<'_>,
    first: Event,
    out: &mut dyn FnMut(Output),
) -> Result<(), Stop> {
    let mut queue = VecDeque::from([first]);
    let mut handled = 0;
    while let Some(event) = queue.pop_front() {
        handled += 1;
        if handled > MAX_CHAIN {
            return Err(Stop::RequestLoop);
        }
        let response = plugin.handle(&event)?;
        if let Some(view) = response.view {
            out(Output::View(view));
        }
        if let Some(badge) = response.badge {
            out(Output::Badge(badge));
        }
        for request in response.requests {
            if let Some(reply) = host.execute(request, out) {
                queue.push_back(reply);
            }
        }
    }
    Ok(())
}

/// Côté SSHRUST des demandes d'un plugin.
struct Host<'a> {
    granted: &'a [Permission],
    docker_hosts: &'a [u64],
    storage: &'a mut Storage,
    hosts: &'a SharedHosts,
}

impl Host<'_> {
    /// Exécute une demande permise ; renvoie l'événement de réponse s'il y en a un.
    fn execute(&mut self, request: Request, out: &mut dyn FnMut(Output)) -> Option<Event> {
        let name = request.name();
        if let Some(permission) = request.permission()
            && !self.granted.contains(&permission)
        {
            return Some(refuse(name, Refusal::NotGranted(permission), out));
        }
        if let Some(host) = request.docker_host()
            && !self.docker_hosts.contains(&host)
        {
            return Some(refuse(name, Refusal::DockerHost(host), out));
        }
        match request {
            Request::Hosts => {
                let hosts = match self.hosts.lock() {
                    Ok(hosts) => hosts.clone(),
                    Err(poisoned) => poisoned.into_inner().clone(),
                };
                Some(Event::Hosts { hosts })
            }
            Request::StorageGet { key } => {
                let value = self.storage.get(&key).map(str::to_owned);
                Some(Event::Stored { key, value })
            }
            Request::StorageSet { key, value } => self
                .storage
                .set(&key, value.as_deref())
                .err()
                .map(|e| refuse(name, e.into(), out)),
            Request::Docker { .. }
            | Request::DockerStream { .. }
            | Request::DockerCancel { .. }
            | Request::DockerCompose { .. }
            | Request::StackRead { .. }
            | Request::StackWrite { .. }
            | Request::DockerShell { .. } => {
                out(Output::Docker(request));
                None
            }
            // La minuterie est tenue par l'interface : elle sait si la page est affichée.
            Request::TailscaleStatus { .. }
            | Request::ProposeHosts { .. }
            | Request::Timer { .. } => {
                out(Output::App(request));
                None
            }
        }
    }
}

/// Le plugin reçoit la raison en anglais (protocole) ; l'interface la traduit.
fn refuse(request: &'static str, reason: Refusal, out: &mut dyn FnMut(Output)) -> Event {
    let text = reason.to_string();
    out(Output::Refused { request, reason });
    Event::Refused {
        request: request.into(),
        reason: text,
    }
}
