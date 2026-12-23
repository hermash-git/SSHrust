//! Demandes Docker des plugins (étape 28) : vérifiées par le fil du plugin (permission,
//! hôte permis), puis exécutées ici par la connexion Docker de l'hôte (`docker_link`).
//!
//! La connexion d'un hôte n'est ouverte (parcours habituel : clé d'hôte, secret) que si la
//! page du plugin est affichée : un plugin en arrière-plan ne fait jamais surgir d'invite.
//! Elle se ferme après [`IDLE`] sans demande.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use iced::Task;
use sshrust_core::Host;
use sshrust_plugin::api::{Event, Request};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::{App, Message};
use crate::docker_link::{DockerCommand, DockerEvent, Owner};
use crate::session::{Connection, SecretSlot};

/// Connexion fermée après ce délai sans demande ni flux.
pub const IDLE: Duration = Duration::from_secs(10 * 60);

/// Connexion Docker d'un hôte.
#[derive(Debug)]
pub struct Link {
    /// Fin du parcours de connexion : l'abonnement tourne.
    pub session: Option<(Connection, SecretSlot)>,
    pub commands: Option<UnboundedSender<DockerCommand>>,
    /// Demandes arrivées pendant la connexion.
    pub pending: Vec<DockerCommand>,
    /// Demandes en cours (pour les terminer si la connexion tombe).
    pub active: HashSet<(Owner, String)>,
    pub last_used: Instant,
}

impl Link {
    fn new() -> Self {
        Self {
            session: None,
            commands: None,
            pending: Vec::new(),
            active: HashSet::new(),
            last_used: Instant::now(),
        }
    }
}

#[derive(Debug, Default)]
pub struct DockerLinks {
    pub links: HashMap<u64, Link>,
    /// Hôtes dont le parcours de connexion a été lancé pour Docker.
    pub opening: HashSet<u64>,
}

impl DockerLinks {
    /// Une connexion attend son parcours ou a des demandes : la minuterie tourne.
    pub fn needs_tick(&self) -> bool {
        !self.links.is_empty()
    }
}

impl App {
    /// Demande Docker permise par le fil du plugin `index` (lancement `generation`).
    pub(crate) fn plugin_docker_request(
        &mut self,
        index: usize,
        generation: u64,
        request: Request,
    ) -> Task<Message> {
        let owner = (index, generation);
        let host = request.docker_host();
        let command = match request {
            Request::Docker {
                id,
                method,
                path,
                body,
                ..
            } => DockerCommand::Call {
                owner,
                id,
                method,
                path,
                body,
            },
            Request::DockerStream { id, path, .. } => DockerCommand::Stream { owner, id, path },
            Request::DockerCancel { id } => {
                // Le plugin ne dit pas l'hôte : l'ordre va à la connexion qui porte ce flux.
                let key = (owner, id.clone());
                if let Some(link) = self
                    .docker
                    .links
                    .values_mut()
                    .find(|l| l.active.contains(&key))
                {
                    if let Some(commands) = &link.commands {
                        let _ = commands.send(DockerCommand::Cancel { owner, id });
                    }
                } else {
                    let host = self
                        .docker
                        .links
                        .values_mut()
                        .find(|l| l.pending.iter().any(|c| c.owner() == owner && c.id() == id));
                    if let Some(link) = host {
                        link.pending
                            .retain(|c| !(c.owner() == owner && c.id() == id));
                        self.docker_to_plugin(owner, Event::DockerEnd { id, error: None });
                    }
                }
                return Task::none();
            }
            _ => return Task::none(),
        };
        let Some(host_id) = host else {
            return Task::none();
        };
        let fail = |app: &mut Self, error: &str| {
            let id = command.id().to_owned();
            app.docker_to_plugin(
                owner,
                Event::DockerEnd {
                    id,
                    error: Some(error.to_owned()),
                },
            );
            Task::none()
        };
        match self.host(host_id).map(|h| h.protocol.is_ssh()) {
            None => return fail(self, "unknown host"),
            Some(false) => return fail(self, "Docker needs an SSH host"),
            Some(true) => {}
        }
        // Parcours précédent abandonné : on repart de zéro.
        if self.docker_link_stalled(host_id) {
            self.fail_docker_link(host_id, "the connection was cancelled");
        }
        if let Some(link) = self.docker.links.get_mut(&host_id) {
            link.last_used = Instant::now();
            link.active.insert((owner, command.id().to_owned()));
            match &link.commands {
                Some(commands) => {
                    let _ = commands.send(command);
                }
                None => link.pending.push(command),
            }
            return Task::none();
        }
        // Pas de connexion : ouverte seulement si l'utilisateur regarde ce plugin.
        if !self.plugin_shown(index) {
            return fail(
                self,
                "not connected: Docker connects only while the plugin page is open",
            );
        }
        let mut link = Link::new();
        link.active.insert((owner, command.id().to_owned()));
        link.pending.push(command);
        self.docker.links.insert(host_id, link);
        self.opening.remove(&host_id);
        self.docker.opening.insert(host_id);
        self.connect(host_id)
    }

    /// La page ou la fenêtre du plugin est affichée.
    fn plugin_shown(&self, index: usize) -> bool {
        let shown = |page: crate::plugins::PluginPage| usize::from(page.entry) == index;
        self.plugin_popup.is_some_and(shown)
            || matches!(self.page, crate::app::Page::Plugin(page) if shown(page))
    }

    /// Fin du parcours de connexion pour Docker : la connexion dédiée démarre.
    pub(crate) fn open_docker_link(
        &mut self,
        host: &Host,
        connection: Connection,
        secret: SecretSlot,
    ) {
        let link = self.docker.links.entry(host.id).or_insert_with(Link::new);
        link.session = Some((connection, secret));
    }

    /// Le parcours de connexion s'est arrêté sans aboutir (clé refusée, invite annulée).
    fn docker_link_stalled(&self, host_id: u64) -> bool {
        self.docker
            .links
            .get(&host_id)
            .is_some_and(|link| link.session.is_none())
            && !self.probing.contains(&host_id)
            && !self.chain_pending(host_id)
            && self.modal.is_none()
    }

    /// Termine toutes les demandes d'une connexion et la ferme.
    fn fail_docker_link(&mut self, host_id: u64, error: &str) {
        let Some(link) = self.docker.links.remove(&host_id) else {
            return;
        };
        self.docker.opening.remove(&host_id);
        for (owner, id) in link.active {
            self.docker_to_plugin(
                owner,
                Event::DockerEnd {
                    id,
                    error: Some(error.to_owned()),
                },
            );
        }
    }

    /// Chaque seconde tant qu'une connexion existe : parcours abandonné, connexion inutilisée.
    pub(crate) fn docker_tick(&mut self) {
        let stalled: Vec<u64> = self
            .docker
            .links
            .keys()
            .copied()
            .filter(|id| self.docker_link_stalled(*id))
            .collect();
        for host_id in stalled {
            self.fail_docker_link(host_id, "the connection was cancelled");
        }
        self.docker.links.retain(|_, link| {
            !(link.session.is_some() && link.active.is_empty() && link.last_used.elapsed() > IDLE)
        });
    }

    pub(crate) fn on_docker_event(&mut self, host_id: u64, event: DockerEvent) {
        match event {
            DockerEvent::Ready(commands) => {
                let Some(link) = self.docker.links.get_mut(&host_id) else {
                    return;
                };
                self.docker.opening.remove(&host_id);
                for command in link.pending.drain(..) {
                    let _ = commands.send(command);
                }
                link.commands = Some(commands);
            }
            DockerEvent::Reply {
                owner,
                id,
                status,
                body,
            } => {
                self.docker_done(host_id, owner, &id);
                self.docker_to_plugin(owner, Event::DockerReply { id, status, body });
            }
            DockerEvent::Data { owner, id, data } => {
                if let Some(link) = self.docker.links.get_mut(&host_id) {
                    link.last_used = Instant::now();
                }
                self.docker_to_plugin(owner, Event::DockerData { id, data });
            }
            DockerEvent::End { owner, id, error } => {
                self.docker_done(host_id, owner, &id);
                self.docker_to_plugin(owner, Event::DockerEnd { id, error });
            }
            DockerEvent::Failed(message) => {
                let name = self
                    .host(host_id)
                    .map(|h| h.name.clone())
                    .unwrap_or_default();
                self.fail_docker_link(host_id, "the SSH connection failed");
                self.error(crate::t!(
                    "docker-link-failed",
                    name = name,
                    error = message
                ));
            }
        }
    }

    fn docker_done(&mut self, host_id: u64, owner: Owner, id: &str) {
        if let Some(link) = self.docker.links.get_mut(&host_id) {
            link.active.remove(&(owner, id.to_owned()));
            link.last_used = Instant::now();
        }
    }

    /// Réponse au plugin, seulement s'il s'agit toujours du même lancement.
    fn docker_to_plugin(&mut self, (index, generation): Owner, event: Event) {
        if self.plugins.generation(index) == Some(generation) {
            self.plugins.send_event(index, event);
        }
    }
}
