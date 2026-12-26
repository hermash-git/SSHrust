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
use sshrust_core::docker_cli::{self, UpOption};
use sshrust_plugin::api::{ComposeAction, ComposeOption, Event, Request, StackPlace};
use tokio::sync::mpsc::UnboundedSender;

use sshrust_core::Zeroizing;

use crate::app::{App, Message, Modal, SecretKind, SecretPrompt};
use crate::docker_link::{DockerCommand, DockerEvent, Owner, SudoAnswer};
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
    /// Chemin choisi : par sudo (`None` tant qu'il n'est pas choisi).
    pub sudo: Option<bool>,
}

impl Link {
    fn new() -> Self {
        Self {
            session: None,
            commands: None,
            pending: Vec::new(),
            active: HashSet::new(),
            last_used: Instant::now(),
            sudo: None,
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
            Request::DockerStream { id, path, post, .. } => DockerCommand::Stream {
                owner,
                id,
                path,
                post,
            },
            Request::DockerCompose {
                id,
                action,
                project,
                files,
                options,
                live,
                draft,
                ..
            } => DockerCommand::Compose {
                owner,
                id,
                action: compose_action(action),
                project,
                files,
                options: options.into_iter().map(up_option).collect(),
                live,
                draft: draft.map(|d| (d.file, d.content)),
            },
            Request::StackRead {
                id, project, file, ..
            } => DockerCommand::StackRead {
                owner,
                id,
                project,
                file,
            },
            Request::StackWrite {
                id,
                project,
                file,
                content,
                version,
                ..
            } => DockerCommand::StackWrite {
                owner,
                id,
                project,
                file,
                content,
                version,
            },
            Request::DockerShell { host, container } => {
                self.ask_docker_shell(index, host, container);
                return Task::none();
            }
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
    pub(crate) fn plugin_shown(&self, index: usize) -> bool {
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
            DockerEvent::NeedSudo { retry, files } => {
                self.docker_need_sudo(host_id, retry, files);
            }
            DockerEvent::Route { sudo } => {
                if let Some(link) = self.docker.links.get_mut(&host_id) {
                    link.sudo = Some(sudo);
                }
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
            DockerEvent::Output {
                owner,
                id,
                status,
                stdout,
                stderr,
                truncated,
            } => {
                self.docker_done(host_id, owner, &id);
                let event = Event::DockerOutput {
                    id,
                    status,
                    stdout,
                    stderr,
                    truncated,
                };
                self.docker_to_plugin(owner, event);
            }
            DockerEvent::StackFile {
                owner,
                id,
                file,
                found,
                place,
            } => {
                self.docker_done(host_id, owner, &id);
                let (content, version) = found.unzip();
                let event = Event::StackFile {
                    id,
                    file,
                    content,
                    version,
                    place: place.container.map(|container| StackPlace {
                        path: place.path,
                        container,
                    }),
                };
                self.docker_to_plugin(owner, event);
            }
            DockerEvent::StackSaved {
                owner,
                id,
                file,
                version,
            } => {
                self.docker_done(host_id, owner, &id);
                let event = match version {
                    Some(version) => Event::StackSaved { id, file, version },
                    None => Event::StackConflict { id, file },
                };
                self.docker_to_plugin(owner, event);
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

    /// Docker (ou un fichier de stack : `files`) refuse l'utilisateur : SSHRUST demande s'il faut sudo (mot de passe mémorisé
    /// pour cette session de SSHRUST : réutilisé sans question, sauf s'il vient d'être refusé).
    fn docker_need_sudo(&mut self, host_id: u64, retry: bool, files: bool) {
        if retry {
            self.remembered_sudo.remove(&host_id);
        } else if let Some(secret) = self.remembered_sudo.get(&host_id).cloned() {
            self.docker_sudo_answer(host_id, Some(secret));
            return;
        }
        // Une autre fenêtre est ouverte : pas de sudo (les demandes diront « permission
        // denied » ; une nouvelle connexion reposera la question).
        if self.modal.is_some() || self.lock_screen.is_some() {
            self.docker_sudo_answer(host_id, None);
            return;
        }
        self.modal = Some(Modal::Secret(SecretPrompt {
            host_id,
            kind: SecretKind::DockerSudo { retry, files },
            value: Zeroizing::new(String::new()),
            remember: false,
            save_to_vault: false,
            reconnect_tab: None,
        }));
    }

    /// Réponse à la question sudo, envoyée à la connexion Docker de l'hôte.
    pub(crate) fn docker_sudo_answer(&mut self, host_id: u64, answer: Option<Zeroizing<String>>) {
        if let Some(commands) = self
            .docker
            .links
            .get(&host_id)
            .and_then(|l| l.commands.as_ref())
        {
            let _ = commands.send(DockerCommand::Sudo(SudoAnswer(answer)));
        }
    }

    /// Mots de passe enregistrés de l'hôte (étape 25) dont le secret est connu sans invite
    /// (mémorisé ou dans le trousseau ouvert) : (identifiant, nom).
    pub(crate) fn docker_sudo_saved(&self, host_id: u64) -> Vec<(u64, String)> {
        self.host(host_id)
            .map(|h| h.passwords.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| self.known_password(p.id).is_some())
            .map(|p| (p.id, p.name))
            .collect()
    }

    /// Secret d'un mot de passe enregistré, s'il est connu sans invite.
    pub(crate) fn known_password(&self, id: u64) -> Option<Zeroizing<String>> {
        self.remembered_actions
            .get(&id)
            .cloned()
            .or_else(|| self.vault.vault().and_then(|v| v.action(id)))
    }

    fn docker_done(&mut self, host_id: u64, owner: Owner, id: &str) {
        if let Some(link) = self.docker.links.get_mut(&host_id) {
            link.active.remove(&(owner, id.to_owned()));
            link.last_used = Instant::now();
        }
    }

    /// Réponse au plugin, seulement s'il s'agit toujours du même lancement.
    /// `docker_shell` d'un plugin : rien ne s'ouvre sans la confirmation de l'utilisateur.
    fn ask_docker_shell(&mut self, index: usize, host_id: u64, container: String) {
        let refuse = |app: &mut Self, reason: &str| {
            app.plugins.send_event(
                index,
                Event::Refused {
                    request: "docker_shell".into(),
                    reason: reason.into(),
                },
            );
        };
        if !docker_cli::is_container_name(&container) {
            return refuse(self, "invalid container name");
        }
        if !self.host(host_id).is_some_and(|h| h.protocol.is_ssh()) {
            return refuse(self, "Docker needs an SSH host");
        }
        if !self.plugin_shown(index) {
            return refuse(self, "the plugin page is not shown");
        }
        if self.modal.is_some() || self.lock_screen.is_some() {
            return refuse(self, "another window is open");
        }
        let plugin = self
            .plugins
            .entries
            .get(index)
            .map(|e| e.found.manifest.name.clone())
            .unwrap_or_default();
        self.modal = Some(Modal::ConfirmDockerShell {
            host_id,
            container,
            plugin,
        });
    }

    /// L'utilisateur a confirmé : onglet terminal ouvert par le parcours habituel (clé
    /// d'hôte, secret), qui lance `docker exec` au lieu du shell. Avec sudo, c'est `sudo`
    /// lui-même qui demande son mot de passe dans le terminal.
    pub(crate) fn confirm_docker_shell(&mut self) -> Task<Message> {
        let Some(Modal::ConfirmDockerShell {
            host_id, container, ..
        }) = self.modal.take()
        else {
            return Task::none();
        };
        let Some(name) = self.host(host_id).map(|h| h.name.clone()) else {
            return Task::none();
        };
        // Un parcours déjà en cours vers cet hôte ignorerait celui-ci : la demande resterait
        // en attente et détournerait la connexion suivante.
        if self.probing.contains(&host_id)
            || self.docker.opening.contains(&host_id)
            || self.chain_pending(host_id)
        {
            self.error(crate::t!("docker-shell-busy", name = name.as_str()));
            return Task::none();
        }
        let sudo = self
            .docker
            .links
            .get(&host_id)
            .and_then(|l| l.sudo)
            .unwrap_or(false);
        let Ok(command) = docker_cli::shell_command(sudo, &container) else {
            return Task::none();
        };
        self.opening.remove(&host_id);
        self.tunnel_opening.remove(&host_id);
        self.exec_opening.insert(
            host_id,
            crate::app::ExecTab {
                command,
                title: format!("{name} · {}", docker_cli::short_container(&container)),
            },
        );
        self.connect(host_id)
    }

    fn docker_to_plugin(&mut self, (index, generation): Owner, event: Event) {
        if self.plugins.generation(index) == Some(generation) {
            self.plugins.send_event(index, event);
        }
    }
}

fn compose_action(action: ComposeAction) -> docker_cli::ComposeAction {
    match action {
        ComposeAction::Ls => docker_cli::ComposeAction::Ls,
        ComposeAction::Up => docker_cli::ComposeAction::Up,
        ComposeAction::Down => docker_cli::ComposeAction::Down,
        ComposeAction::Restart => docker_cli::ComposeAction::Restart,
        ComposeAction::Pull => docker_cli::ComposeAction::Pull,
        ComposeAction::Config => docker_cli::ComposeAction::Config,
    }
}

fn up_option(option: ComposeOption) -> UpOption {
    match option {
        ComposeOption::PullAlways => UpOption::PullAlways,
        ComposeOption::Build => UpOption::Build,
        ComposeOption::ForceRecreate => UpOption::ForceRecreate,
        ComposeOption::RemoveOrphans => UpOption::RemoveOrphans,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use tokio::sync::mpsc::unbounded_channel;

    fn answer(rx: &mut tokio::sync::mpsc::UnboundedReceiver<DockerCommand>) -> Option<String> {
        match rx.try_recv() {
            Ok(DockerCommand::Sudo(SudoAnswer(answer))) => answer
                .map(|a| a.as_str().to_owned())
                .or(Some(String::new())),
            other => panic!("réponse sudo attendue : {other:?}"),
        }
    }

    #[test]
    fn sudo_is_asked_by_sshrust_and_kept_only_when_remembered() {
        let mut app = App::with(None, Settings::default(), None);
        let (tx, mut rx) = unbounded_channel();
        let mut link = Link::new();
        link.commands = Some(tx);
        app.docker.links.insert(7, link);

        // Fenêtre de SSHRUST : Annuler = sans sudo.
        app.on_docker_event(
            7,
            DockerEvent::NeedSudo {
                retry: false,
                files: false,
            },
        );
        assert!(matches!(
            &app.modal,
            Some(Modal::Secret(SecretPrompt {
                host_id: 7,
                kind: SecretKind::DockerSudo {
                    retry: false,
                    files: false
                },
                save_to_vault: false,
                ..
            }))
        ));
        let _ = app.update(Message::CancelModal);
        assert!(app.modal.is_none());
        assert_eq!(answer(&mut rx), Some(String::new()));

        // Mot de passe tapé et mémorisé : envoyé à la connexion, réutilisé sans question.
        app.on_docker_event(
            7,
            DockerEvent::NeedSudo {
                retry: false,
                files: false,
            },
        );
        let _ = app.update(Message::SecretInput("pw".into()));
        let _ = app.update(Message::SecretRemember(true));
        let _ = app.update(Message::SecretSubmit);
        assert_eq!(answer(&mut rx), Some("pw".into()));
        app.on_docker_event(
            7,
            DockerEvent::NeedSudo {
                retry: false,
                files: false,
            },
        );
        assert!(app.modal.is_none(), "mémorisé : pas de question");
        assert_eq!(answer(&mut rx), Some("pw".into()));
        // Refusé par sudo : oublié et redemandé.
        app.on_docker_event(
            7,
            DockerEvent::NeedSudo {
                retry: true,
                files: false,
            },
        );
        assert!(matches!(
            &app.modal,
            Some(Modal::Secret(SecretPrompt {
                kind: SecretKind::DockerSudo {
                    retry: true,
                    files: false
                },
                ..
            }))
        ));
        assert!(!app.remembered_sudo.contains_key(&7));

        // Le chemin choisi est retenu pour la connexion.
        app.modal = None;
        app.on_docker_event(7, DockerEvent::Route { sudo: true });
        assert_eq!(app.docker.links[&7].sudo, Some(true));
    }

    #[test]
    fn a_container_shell_opens_only_after_sshrust_asks_and_uses_sudo_when_needed() {
        let mut app = crate::chain::tests::app();
        let request = || Request::DockerShell {
            host: 4,
            container: "web".into(),
        };
        // Page du plugin non affichée : rien.
        let _ = app.plugin_docker_request(0, 0, request());
        assert!(app.modal.is_none());

        app.page = crate::app::Page::Plugin(crate::plugins::PluginPage {
            entry: 0,
            section: 0,
        });
        // Nom piégé : refusé, aucune fenêtre.
        let _ = app.plugin_docker_request(
            0,
            0,
            Request::DockerShell {
                host: 4,
                container: "web; id".into(),
            },
        );
        assert!(app.modal.is_none());

        // Fenêtre de SSHRUST ; Annuler = rien n'est ouvert.
        let _ = app.plugin_docker_request(0, 0, request());
        assert!(matches!(
            &app.modal,
            Some(Modal::ConfirmDockerShell { host_id: 4, container, .. }) if container == "web"
        ));
        let _ = app.update(Message::CancelModal);
        assert!(app.exec_opening.is_empty());
        assert!(app.probing.is_empty());

        // Confirmé, hôte joint par sudo : parcours de connexion habituel, onglet attendu
        // avec `sudo docker exec`.
        let mut link = Link::new();
        link.sudo = Some(true);
        app.docker.links.insert(4, link);
        let _ = app.plugin_docker_request(0, 0, request());
        let _ = app.update(Message::ConfirmDockerShell);
        assert!(app.modal.is_none());
        let exec = &app.exec_opening[&4];
        assert!(
            exec.command.starts_with("sudo docker exec -it 'web' "),
            "{}",
            exec.command
        );
        assert_eq!(exec.title, "direct · web");
        assert!(
            app.probing.contains(&4),
            "clé d'hôte lue d'abord, comme un terminal"
        );
    }
}
