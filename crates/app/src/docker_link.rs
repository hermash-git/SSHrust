//! Connexion Docker d'un hôte (étape 28) : UNE connexion SSH propre aux plugins Docker de cet
//! hôte (séparée des onglets), ouverte par le parcours de connexion habituel (clé d'hôte,
//! secret, rebonds). Chaque requête ouvre un canal vers le socket Docker du serveur ; les flux
//! (journaux, statistiques) sont regroupés avant d'être envoyés au plugin.
//!
//! Chemin vers le démon (étape 28c), choisi une fois par connexion avant toute demande : le
//! socket, sinon `docker system dial-stdio` (même API), sinon `sudo -n`, sinon SSHRUST
//! demande à l'utilisateur s'il veut `sudo` (mot de passe gardé pour cette connexion
//! seulement, jamais vu par le plugin).
//!
//! Abandonner l'abonnement arrête tout : la session et les requêtes en cours sont libérées
//! avec la tâche.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use iced::Subscription;
use iced::futures::channel::mpsc::Sender;
use iced::futures::{SinkExt, Stream};
use sshrust_core::docker::{DEFAULT_SOCKET, DockerError, DockerRoute, Sudo};
use sshrust_core::docker_cli::{self, ComposeAction, UpOption};
use sshrust_core::stack_file::Written;
use sshrust_core::{Session, Zeroizing};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

use crate::session::{self, Connection, SecretSlot};
use crate::stacks::{self, Place, Stacks};

/// Lancement de plugin qui a fait la demande : (entrée, numéro de lancement).
pub type Owner = (usize, u64);

/// Corps de réponse le plus grand donné à un plugin (le message vers le plugin reste sous
/// ses 4 Mio même si tout le texte doit être échappé en JSON).
pub const MAX_REPLY: usize = 512 * 1024;
/// Un flux envoie au plus ce volume par envoi, au plus tous les [`STREAM_EVERY`].
pub const STREAM_CHUNK: usize = 64 * 1024;
pub const STREAM_EVERY: Duration = Duration::from_millis(250);
/// Requêtes simples en cours et flux ouverts au plus, par lancement de plugin.
pub const MAX_CALLS: usize = 16;
pub const MAX_STREAMS: usize = 4;

/// Mots de passe sudo essayés au plus par connexion.
pub const MAX_SUDO_TRIES: usize = 3;
/// Sans réponse à la question sudo (fenêtre fermée par le verrouillage…), Docker est utilisé
/// sans sudo.
pub const SUDO_WAIT: Duration = Duration::from_secs(5 * 60);

/// Réponse de l'utilisateur à la question sudo : `None` = sans sudo.
#[derive(Clone, PartialEq, Eq)]
pub struct SudoAnswer(pub Option<Zeroizing<String>>);

impl std::fmt::Debug for SudoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Jamais le mot de passe.
        f.write_str(if self.0.is_some() {
            "SudoAnswer(yes)"
        } else {
            "SudoAnswer(no)"
        })
    }
}

/// Socket Docker du serveur. `SSHRUST_DOCKER_SOCKET` le remplace (essais : faux démon).
pub fn socket() -> String {
    std::env::var("SSHRUST_DOCKER_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_SOCKET.to_owned())
}

/// Ordres de l'interface vers la tâche.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerCommand {
    Call {
        owner: Owner,
        id: String,
        method: String,
        path: String,
        body: Option<String>,
    },
    Stream {
        owner: Owner,
        id: String,
        path: String,
        /// POST sans corps (téléchargement d'une image) au lieu d'un GET.
        post: bool,
    },
    Cancel {
        owner: Owner,
        id: String,
    },
    /// `docker compose` (arguments vérifiés et protégés par le cœur).
    Compose {
        owner: Owner,
        id: String,
        action: ComposeAction,
        project: Option<String>,
        files: Vec<String>,
        options: Vec<UpOption>,
        /// Sortie envoyée au fur et à mesure.
        live: bool,
        /// Texte vérifié à la place d'un fichier (fichier, contenu).
        draft: Option<(String, String)>,
    },
    /// Lecture d'un fichier de stack.
    StackRead {
        owner: Owner,
        id: String,
        project: String,
        file: String,
    },
    /// Écriture d'un fichier de stack resté à `version` (`None` : fichier à créer).
    StackWrite {
        owner: Owner,
        id: String,
        project: String,
        file: String,
        content: String,
        version: Option<String>,
    },
    /// Réponse à [`DockerEvent::NeedSudo`].
    Sudo(SudoAnswer),
}

impl DockerCommand {
    pub fn owner(&self) -> Owner {
        match self {
            Self::Call { owner, .. }
            | Self::Stream { owner, .. }
            | Self::Cancel { owner, .. }
            | Self::Compose { owner, .. }
            | Self::StackRead { owner, .. }
            | Self::StackWrite { owner, .. } => *owner,
            Self::Sudo(_) => (usize::MAX, 0),
        }
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Call { id, .. }
            | Self::Stream { id, .. }
            | Self::Cancel { id, .. }
            | Self::Compose { id, .. }
            | Self::StackRead { id, .. }
            | Self::StackWrite { id, .. } => id,
            Self::Sudo(_) => "",
        }
    }
}

/// Événements de la tâche vers l'interface (tous portent l'identifiant de l'hôte).
#[derive(Debug, Clone)]
pub enum DockerEvent {
    Ready(UnboundedSender<DockerCommand>),
    /// Le démon refuse l'utilisateur et sudo demande un mot de passe : SSHRUST pose la
    /// question (`retry` = le mot de passe précédent a été refusé). `files` : c'est un fichier
    /// de stack qui est refusé, pas Docker.
    NeedSudo {
        retry: bool,
        files: bool,
    },
    /// Chemin choisi (affiché à l'utilisateur) : `true` = par sudo.
    Route {
        sudo: bool,
    },
    Reply {
        owner: Owner,
        id: String,
        status: u16,
        body: String,
    },
    Data {
        owner: Owner,
        id: String,
        data: String,
    },
    /// Résultat d'un `docker compose`.
    Output {
        owner: Owner,
        id: String,
        status: Option<u32>,
        stdout: String,
        stderr: String,
        truncated: bool,
    },
    /// Fichier de stack lu (`None` : il n'existe pas) : contenu et empreinte.
    StackFile {
        owner: Owner,
        id: String,
        file: String,
        found: Option<(String, String)>,
        place: Place,
    },
    /// Fichier de stack écrit (nouvelle empreinte), ou changé entre-temps (`None` : rien
    /// n'a été écrit).
    StackSaved {
        owner: Owner,
        id: String,
        file: String,
        version: Option<String>,
    },
    /// Fin d'une requête : `None` = fin normale d'un flux.
    End {
        owner: Owner,
        id: String,
        error: Option<String>,
    },
    /// La connexion a échoué ou s'est perdue (message traduit) : toutes les requêtes de
    /// l'hôte sont terminées.
    Failed(String),
}

pub fn subscription(
    host_id: u64,
    connection: Connection,
    secret: SecretSlot,
) -> Subscription<(u64, DockerEvent)> {
    Subscription::run_with((host_id, connection, secret, socket()), stream)
}

/// Tâche de la connexion (publique pour les essais : `socket` = chemin du socket Docker).
pub fn stream(
    data: &(u64, Connection, SecretSlot, String),
) -> impl Stream<Item = (u64, DockerEvent)> + use<> {
    let (host_id, connection, secret, socket) = data.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run(host_id, &connection, &secret, socket, &mut output).await {
            let failed = DockerEvent::Failed(crate::errors::core(&error));
            let _ = output.send((host_id, failed)).await;
        }
        std::future::pending::<()>().await;
    })
}

/// Le plugin reçoit les erreurs en anglais (protocole), comme les refus.
fn describe(error: &DockerError) -> String {
    error.to_string()
}

// Même raison que pour les autres tâches : une seule erreur par connexion.
#[allow(clippy::result_large_err)]
async fn run(
    host_id: u64,
    connection: &Connection,
    secret: &SecretSlot,
    socket: String,
    output: &mut Sender<(u64, DockerEvent)>,
) -> sshrust_core::Result<()> {
    let session = Arc::new(session::open(connection, secret).await?);
    let (commands, mut orders) = unbounded_channel();
    let _ = output.send((host_id, DockerEvent::Ready(commands))).await;
    // Résultats des tâches de requête, renvoyés à l'interface dans l'ordre d'arrivée.
    let mut backlog = VecDeque::new();
    let Some(route) =
        resolve_route(host_id, &session, socket, &mut orders, &mut backlog, output).await
    else {
        return Ok(());
    };
    let sudo = matches!(route, DockerRoute::Command(Some(_)));
    let _ = output.send((host_id, DockerEvent::Route { sudo })).await;
    let route = Arc::new(route);
    // Fichiers des stacks déjà données par `compose ls` pendant cette connexion.
    let (answers, asked) = unbounded_channel();
    let stacks = Arc::new(Stacks::new(asked));
    let (results, mut done) = unbounded_channel::<DockerEvent>();
    let mut running: HashMap<(Owner, String), (bool, JoinHandle<()>)> = HashMap::new();
    let mut probe = tokio::time::interval(Duration::from_secs(15));
    probe.tick().await;
    loop {
        tokio::select! {
            order = async {
                match backlog.pop_front() {
                    Some(order) => Some(order),
                    None => orders.recv().await,
                }
            } => {
                let Some(order) = order else { break };
                let key = (order.owner(), order.id().to_owned());
                match order {
                    // Après le choix du chemin, la question vient d'un fichier de stack.
                    DockerCommand::Sudo(answer) => {
                        let _ = answers.send(answer);
                    }
                    DockerCommand::Cancel { owner, id } => {
                        if let Some((_, task)) = running.remove(&key) {
                            task.abort();
                            let end = DockerEvent::End { owner, id, error: None };
                            let _ = output.send((host_id, end)).await;
                        }
                    }
                    command => {
                        let stream = matches!(command, DockerCommand::Stream { .. });
                        let busy = running
                            .iter()
                            .filter(|((owner, _), (s, _))| *owner == key.0 && *s == stream)
                            .count();
                        let limit = if stream { MAX_STREAMS } else { MAX_CALLS };
                        let error = if running.contains_key(&key) {
                            Some("a Docker request with this id is already running".to_owned())
                        } else if busy >= limit {
                            Some(format!("too many Docker requests at once ({limit} at most)"))
                        } else {
                            None
                        };
                        if let Some(error) = error {
                            let end = DockerEvent::End { owner: key.0, id: key.1, error: Some(error) };
                            let _ = output.send((host_id, end)).await;
                            continue;
                        }
                        let task = tokio::spawn(execute(
                            session.clone(),
                            route.clone(),
                            stacks.clone(),
                            command,
                            results.clone(),
                        ));
                        running.insert(key, (stream, task));
                    }
                }
            }
            Some(event) = done.recv() => {
                if let DockerEvent::Reply { owner, id, .. }
                | DockerEvent::Output { owner, id, .. }
                | DockerEvent::StackFile { owner, id, .. }
                | DockerEvent::StackSaved { owner, id, .. }
                | DockerEvent::End { owner, id, .. } = &event
                {
                    // Annulé entre-temps : déjà terminé pour l'interface.
                    if running.remove(&(*owner, id.clone())).is_none() {
                        continue;
                    }
                }
                let _ = output.send((host_id, event)).await;
            }
            _ = probe.tick() => {
                if session.is_closed() {
                    for ((owner, id), (_, task)) in running.drain() {
                        task.abort();
                        let end = DockerEvent::End {
                            owner,
                            id,
                            error: Some("the SSH connection was lost".into()),
                        };
                        let _ = output.send((host_id, end)).await;
                    }
                    let failed = DockerEvent::Failed(crate::t!("docker-link-lost"));
                    let _ = output.send((host_id, failed)).await;
                    return Ok(());
                }
            }
        }
    }
    for (_, (_, task)) in running.drain() {
        task.abort();
    }
    if let Ok(session) = Arc::try_unwrap(session) {
        let _ = session.disconnect().await;
    }
    Ok(())
}

/// Essai du chemin : `/_ping` répond même sans droits sur les conteneurs.
async fn ping(session: &Session, route: &DockerRoute) -> Result<(), DockerError> {
    session
        .docker_request(route, "GET", "/_ping", None, 4096)
        .await
        .map(drop)
}

/// Choisit le chemin vers le démon. Les demandes arrivées pendant ce temps attendent dans
/// `backlog` (une annulation retire la demande). `None` : l'interface a quitté.
async fn resolve_route(
    host_id: u64,
    session: &Session,
    socket: String,
    orders: &mut UnboundedReceiver<DockerCommand>,
    backlog: &mut VecDeque<DockerCommand>,
    output: &mut Sender<(u64, DockerEvent)>,
) -> Option<DockerRoute> {
    let direct = DockerRoute::Socket(socket);
    match ping(session, &direct).await {
        Err(DockerError::SocketRefused { .. }) => {}
        _ => return Some(direct),
    }
    let command = DockerRoute::Command(None);
    match ping(session, &command).await {
        Ok(()) => return Some(command),
        Err(e) if e.wants_sudo() => {}
        // Pas de `docker` utilisable : l'erreur du socket est la plus parlante.
        Err(DockerError::NoDialStdio(_) | DockerError::CommandRefused) => return Some(direct),
        Err(_) => return Some(command),
    }
    let quiet = DockerRoute::Command(Some(Sudo::NoPassword));
    match ping(session, &quiet).await {
        Ok(()) => return Some(quiet),
        Err(DockerError::SudoPasswordNeeded) => {}
        // sudo interdit à cet utilisateur : les demandes diront « permission denied ».
        Err(_) => return Some(command),
    }
    for attempt in 0..MAX_SUDO_TRIES {
        let ask = DockerEvent::NeedSudo {
            retry: attempt > 0,
            files: false,
        };
        let _ = output.send((host_id, ask)).await;
        let answer = loop {
            let order = match tokio::time::timeout(SUDO_WAIT, orders.recv()).await {
                Ok(Some(order)) => order,
                Ok(None) => return None,
                Err(_) => break None,
            };
            match order {
                DockerCommand::Sudo(SudoAnswer(answer)) => break answer,
                DockerCommand::Cancel { owner, id } => {
                    let before = backlog.len();
                    backlog.retain(|c| !(c.owner() == owner && c.id() == id));
                    if backlog.len() != before {
                        let end = DockerEvent::End {
                            owner,
                            id,
                            error: None,
                        };
                        let _ = output.send((host_id, end)).await;
                    }
                }
                other => backlog.push_back(other),
            }
        };
        let Some(password) = answer else {
            return Some(command);
        };
        let sudo = DockerRoute::Command(Some(Sudo::Password(password)));
        match ping(session, &sudo).await {
            Err(DockerError::SudoRefused(_)) => {}
            _ => return Some(sudo),
        }
    }
    Some(command)
}

/// Exécute une requête (ou suit un flux) et envoie son résultat.
async fn execute(
    session: Arc<Session>,
    route: Arc<DockerRoute>,
    stacks: Arc<Stacks>,
    command: DockerCommand,
    results: UnboundedSender<DockerEvent>,
) {
    match command {
        DockerCommand::Call {
            owner,
            id,
            method,
            path,
            body,
        } => {
            let reply = session
                .docker_request(
                    &route,
                    &method,
                    &path,
                    body.as_deref().map(str::as_bytes),
                    MAX_REPLY,
                )
                .await;
            let event = match reply {
                Ok(reply) => DockerEvent::Reply {
                    owner,
                    id,
                    status: reply.status,
                    body: String::from_utf8_lossy(&reply.body).into_owned(),
                },
                Err(e) => DockerEvent::End {
                    owner,
                    id,
                    error: Some(describe(&e)),
                },
            };
            let _ = results.send(event);
        }
        DockerCommand::Stream {
            owner,
            id,
            path,
            post,
        } => {
            let method = if post { "POST" } else { "GET" };
            let batch = Batch::new(owner, &id, &results);
            let error = follow(&session, &route, method, &path, batch)
                .await
                .err()
                .map(|e| describe(&e));
            let _ = results.send(DockerEvent::End { owner, id, error });
        }
        DockerCommand::Compose {
            owner,
            id,
            action,
            project,
            files,
            options,
            live,
            draft,
        } => {
            // Les arguments sont vérifiés d'abord tels que le plugin les donne.
            let args = async {
                let file = draft.as_ref().map(|(file, _)| file.as_str());
                let project = project.as_deref();
                let args = docker_cli::compose_args(action, project, &files, &options, file)?;
                let Some(name) = project else {
                    return Ok((args, DockerRoute::clone(&route)));
                };
                let (real, route) = stacks::compose_files(
                    &session, &route, &stacks, action, name, &files, &results,
                )
                .await?;
                let file = files.iter().position(|f| Some(f.as_str()) == file);
                let file = file.and_then(|i| real.get(i)).map(String::as_str);
                let args = docker_cli::compose_args(action, project, &real, &options, file)?;
                Ok((args, route))
            };
            let input = draft.as_ref().map_or("", |(_, text)| text.as_str());
            let result = match args.await {
                Ok((args, route)) if live => {
                    let batch = Batch::new(owner, &id, &results);
                    compose_live(&session, &route, &args, input, batch).await
                }
                Ok((args, route)) => {
                    session
                        .docker_cli_with(&route, &args, input.as_bytes(), MAX_REPLY, &mut |_| {})
                        .await
                }
                Err(e) => Err(e),
            };
            if let Ok(out) = &result
                && action == ComposeAction::Ls
            {
                stacks.learn(&out.stdout);
            }
            let event = match result {
                Ok(out) => DockerEvent::Output {
                    owner,
                    id,
                    status: out.status,
                    stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
                    truncated: out.truncated,
                },
                Err(e) => DockerEvent::End {
                    owner,
                    id,
                    error: Some(describe(&e)),
                },
            };
            let _ = results.send(event);
        }
        DockerCommand::StackRead {
            owner,
            id,
            project,
            file,
        } => {
            let read = async {
                stacks::allow(&session, &route, &stacks, &project, &file).await?;
                let ask = Some(&results);
                let place = stacks.place(&session, &route, &project, &file, ask).await?;
                let files = stacks.route(&route).await;
                let found = session.read_stack_file(&files, &place.path).await?;
                Ok::<_, DockerError>((found, place))
            };
            let read = read.await;
            if read.is_err() {
                stacks.forget(&project, &file);
            }
            let event = match read {
                Ok((found, place)) => DockerEvent::StackFile {
                    owner,
                    id,
                    file,
                    found: found.map(|f| (f.content, f.version)),
                    place,
                },
                Err(e) => failed(owner, id, &e),
            };
            let _ = results.send(event);
        }
        DockerCommand::StackWrite {
            owner,
            id,
            project,
            file,
            content,
            version,
        } => {
            let write = async {
                stacks::allow(&session, &route, &stacks, &project, &file).await?;
                let ask = Some(&results);
                let place = stacks.place(&session, &route, &project, &file, ask).await?;
                let files = stacks.route(&route).await;
                session
                    .write_stack_file(&files, &place.path, &content, version.as_deref())
                    .await
            };
            let event = match write.await {
                Ok(written) => DockerEvent::StackSaved {
                    owner,
                    id,
                    file,
                    version: match written {
                        Written::Saved(version) => Some(version),
                        Written::Changed => None,
                    },
                },
                Err(e) => failed(owner, id, &e),
            };
            let _ = results.send(event);
        }
        DockerCommand::Cancel { .. } | DockerCommand::Sudo(_) => {}
    }
}

fn failed(owner: Owner, id: String, error: &DockerError) -> DockerEvent {
    DockerEvent::End {
        owner,
        id,
        error: Some(describe(error)),
    }
}

/// Morceaux regroupés d'une sortie : [`STREAM_CHUNK`] au plus par envoi ; au-delà, le surplus
/// est remplacé par une ligne qui dit combien d'octets ont été sautés.
struct Batch {
    owner: Owner,
    id: String,
    results: UnboundedSender<DockerEvent>,
    buffer: Vec<u8>,
    skipped: usize,
}

impl Batch {
    fn new(owner: Owner, id: &str, results: &UnboundedSender<DockerEvent>) -> Self {
        Self {
            owner,
            id: id.to_owned(),
            results: results.clone(),
            buffer: Vec::new(),
            skipped: 0,
        }
    }

    fn push(&mut self, piece: &[u8]) {
        let room = STREAM_CHUNK.saturating_sub(self.buffer.len());
        let take = room.min(piece.len());
        self.buffer.extend_from_slice(&piece[..take]);
        self.skipped += piece.len() - take;
    }

    /// `last` : fin de la sortie, tout part (même un caractère UTF-8 incomplet).
    fn send(&mut self, last: bool) {
        // Un caractère coupé entre deux morceaux attend la suite au lieu d'être abîmé.
        let keep = match std::str::from_utf8(&self.buffer) {
            Err(e) if !last && e.error_len().is_none() => self.buffer.len() - e.valid_up_to(),
            _ => 0,
        };
        if self.buffer.len() == keep && self.skipped == 0 {
            return;
        }
        let tail = self.buffer.split_off(self.buffer.len() - keep);
        let mut data = String::from_utf8_lossy(&self.buffer).into_owned();
        if self.skipped > 0 {
            data.push_str(&format!("\n[… {} bytes skipped …]\n", self.skipped));
            self.skipped = 0;
        }
        self.buffer = tail;
        let _ = self.results.send(DockerEvent::Data {
            owner: self.owner,
            id: self.id.clone(),
            data,
        });
    }
}

/// `docker compose` dont la sortie part au fur et à mesure (déploiement) ; le résultat ne
/// garde que le code de sortie.
async fn compose_live(
    session: &Session,
    route: &DockerRoute,
    args: &[String],
    input: &str,
    mut batch: Batch,
) -> Result<docker_cli::CliOutput, DockerError> {
    let (pieces, mut arrived) = unbounded_channel::<Vec<u8>>();
    let mut live = move |piece: &[u8]| {
        let _ = pieces.send(piece.to_vec());
    };
    let command = session.docker_cli_with(route, args, input.as_bytes(), MAX_REPLY, &mut live);
    tokio::pin!(command);
    let mut tick = tokio::time::interval(STREAM_EVERY);
    let result = loop {
        tokio::select! {
            result = &mut command => break result,
            Some(piece) = arrived.recv() => batch.push(&piece),
            _ = tick.tick() => batch.send(false),
        }
    };
    while let Ok(piece) = arrived.try_recv() {
        batch.push(&piece);
    }
    batch.send(true);
    result.map(|out| docker_cli::CliOutput {
        status: out.status,
        ..docker_cli::CliOutput::default()
    })
}

/// Suit un flux : les morceaux sont regroupés et envoyés au plus tous les [`STREAM_EVERY`],
/// [`STREAM_CHUNK`] au plus à chaque fois ; au-delà, le surplus est remplacé par une ligne qui
/// dit combien d'octets ont été sautés (le plugin ne peut pas être noyé).
async fn follow(
    session: &Session,
    route: &DockerRoute,
    method: &str,
    path: &str,
    mut batch: Batch,
) -> Result<(), DockerError> {
    let mut stream = session.docker_stream(route, method, path).await?;
    if !(200..300).contains(&stream.status) {
        // Message d'erreur du démon (JSON court) donné tel quel.
        let mut body = Vec::new();
        while let Some(piece) = stream.next().await? {
            body.extend_from_slice(&piece);
            if body.len() > 4096 {
                break;
            }
        }
        return Err(DockerError::Io(format!(
            "HTTP {}: {}",
            stream.status,
            String::from_utf8_lossy(&body).trim()
        )));
    }
    let mut tick = tokio::time::interval(STREAM_EVERY);
    loop {
        // Le même `next()` est gardé d'un tic à l'autre : un morceau à moitié lu n'est
        // jamais abandonné par la minuterie.
        let next = stream.next();
        tokio::pin!(next);
        let piece = loop {
            tokio::select! {
                piece = &mut next => break piece?,
                _ = tick.tick() => batch.send(false),
            }
        };
        match piece {
            Some(piece) => batch.push(&piece),
            None => {
                batch.send(true);
                return Ok(());
            }
        }
    }
}
