//! Fichiers qu'un plugin peut ouvrir (permission `docker.files`) : SSHRUST demande lui-même
//! `docker compose ls` et n'accepte que les fichiers compose de la stack et le `.env` de leur
//! dossier. Une stack arrêtée par `down` quitte cette liste : ses fichiers restent permis
//! jusqu'à la fin de la connexion, pour pouvoir la corriger et la relancer.
//!
//! Une stack créée par un outil qui tourne dans un conteneur (Dockhand, Portainer…) porte un
//! chemin vu DANS ce conteneur, absent du serveur. SSHRUST demande alors à Docker quel dossier
//! du serveur y est monté et utilise le vrai fichier. Un dossier réservé à root (volume Docker)
//! passe par sudo ; SSHRUST demande le mot de passe s'il en faut un.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sshrust_core::Session;
use sshrust_core::docker::{DockerError, DockerRoute, Sudo};
use sshrust_core::docker_cli::{self, ComposeAction};
use sshrust_core::stack_file::{FileProblem, Probe};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::docker_link::{DockerEvent, MAX_REPLY, MAX_SUDO_TRIES, SUDO_WAIT, SudoAnswer};

/// Fichiers retenus au plus par projet.
const MAX_FILES: usize = 32;
/// Conteneurs essayés au plus pour retrouver un fichier.
const MAX_MOUNTS: usize = 8;
/// Liste des conteneurs lue par SSHRUST lui-même (jamais donnée au plugin ici).
const MAX_LIST: usize = 4 * 1024 * 1024;
/// Après « Annuler », les demandes déjà parties ne reposent pas la question.
const DECLINED: Duration = Duration::from_secs(5);

/// Emplacement réel d'un fichier de stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// Conteneur dont le chemin a été traduit (`None` : le chemin est celui du serveur).
    pub container: Option<String>,
    /// Lisible par sudo seulement.
    pub sudo: bool,
}

/// Fichiers compose par projet et emplacements trouvés, vus pendant la connexion.
#[derive(Debug)]
pub struct Stacks {
    files: Mutex<HashMap<String, Vec<String>>>,
    /// Emplacement de chaque fichier compose déjà cherché.
    places: Mutex<HashMap<String, Place>>,
    question: tokio::sync::Mutex<Question>,
}

/// Mot de passe sudo pour les fichiers : une seule question à la fois.
#[derive(Debug)]
struct Question {
    answers: UnboundedReceiver<SudoAnswer>,
    sudo: Option<DockerRoute>,
    declined: Option<Instant>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Listed {
    name: String,
    #[serde(default)]
    config_files: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mounted {
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    mounts: Vec<Mount>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Mount {
    #[serde(rename = "Type", default)]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    destination: String,
}

/// Où le fichier d'un conteneur pourrait être sur le serveur.
#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    container: String,
    running: bool,
    /// Dossier du serveur, ou nom du volume dont le dossier reste à demander.
    source: Result<String, String>,
    /// Reste du chemin, avec sa barre oblique.
    rest: String,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_plain(path: &str) -> bool {
    path.starts_with('/')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| part == ".." || part == ".")
}

/// Montages qui contiennent `file`, vu d'un conteneur : le plus précis de chacun, les
/// conteneurs en marche d'abord.
fn candidates(json: &[u8], file: &str) -> Vec<Candidate> {
    if !is_plain(file) {
        return Vec::new();
    }
    let containers: Vec<Mounted> = serde_json::from_slice(json).unwrap_or_default();
    let mut found: Vec<Candidate> = containers
        .into_iter()
        .filter_map(|c| {
            let rest = |m: &Mount| {
                let inside = m.destination.trim_end_matches('/');
                let rest = file.strip_prefix(inside)?;
                (!inside.is_empty() && rest.starts_with('/')).then(|| rest.to_owned())
            };
            let (mount, rest) = c
                .mounts
                .iter()
                .filter_map(|m| Some((m, rest(m)?)))
                .min_by_key(|(_, rest)| rest.len())?;
            let source = if is_plain(&mount.source) {
                Ok(mount.source.trim_end_matches('/').to_owned())
            } else if mount.kind == "volume" && docker_cli::is_container_name(&mount.name) {
                Err(mount.name.clone())
            } else {
                return None;
            };
            let name = c.names.first().map_or("", |n| n.trim_start_matches('/'));
            Some(Candidate {
                container: name.chars().filter(|c| !c.is_control()).take(128).collect(),
                running: c.state == "running",
                source,
                rest,
            })
        })
        .collect();
    found.sort_by_key(|c| !c.running);
    found.truncate(MAX_MOUNTS);
    found
}

impl Stacks {
    /// `answers` : réponses de l'utilisateur à [`DockerEvent::NeedSudo`].
    pub fn new(answers: UnboundedReceiver<SudoAnswer>) -> Self {
        Self {
            files: Mutex::default(),
            places: Mutex::default(),
            question: tokio::sync::Mutex::new(Question {
                answers,
                sudo: None,
                declined: None,
            }),
        }
    }

    /// Retient la réponse de `compose ls --format json` (illisible = ignorée). Les anciens
    /// chemins d'un projet restent permis : déployer une stack depuis SSHRUST remplace le
    /// chemin du conteneur par celui du serveur.
    pub fn learn(&self, json: &[u8]) {
        let Ok(listed) = serde_json::from_slice::<Vec<Listed>>(json) else {
            return;
        };
        let mut known = lock(&self.files);
        for project in listed {
            let files = known.entry(project.name).or_default();
            for file in project.config_files.split(',') {
                if !files.iter().any(|f| f == file) && files.len() < MAX_FILES {
                    files.push(file.to_owned());
                }
            }
        }
    }

    /// Fichier compose de la stack qui permet d'ouvrir `file` : lui-même, ou celui dont le
    /// dossier contient ce `.env`.
    fn anchor(&self, project: &str, file: &str) -> Option<String> {
        let yaml = |f: &str| f.ends_with(".yml") || f.ends_with(".yaml");
        let env = |f: &str| match docker_cli::parent(f) {
            "/" => file == "/.env",
            folder => file == format!("{folder}/.env"),
        };
        lock(&self.files)
            .get(project)?
            .iter()
            .find(|f| f.starts_with('/') && ((yaml(f) && *f == file) || env(f)))
            .cloned()
    }

    /// Ce fichier appartient à la stack.
    pub fn allows(&self, project: &str, file: &str) -> bool {
        self.anchor(project, file).is_some()
    }

    /// Chemin pour les fichiers : celui de Docker, ou le sudo donné pour eux.
    pub async fn route(&self, docker: &DockerRoute) -> DockerRoute {
        if matches!(docker, DockerRoute::Command(Some(_))) {
            return docker.clone();
        }
        let question = self.question.lock().await;
        question.sudo.clone().unwrap_or_else(|| docker.clone())
    }

    /// Demande à l'utilisateur le mot de passe sudo ; `false` = refusé.
    async fn unlock(&self, session: &Session, results: &UnboundedSender<DockerEvent>) -> bool {
        let mut question = self.question.lock().await;
        if question.sudo.is_some() {
            return true;
        }
        if question.declined.is_some_and(|t| t.elapsed() < DECLINED) {
            return false;
        }
        // Réponse arrivée après une demande abandonnée.
        while question.answers.try_recv().is_ok() {}
        for attempt in 0..MAX_SUDO_TRIES {
            let _ = results.send(DockerEvent::NeedSudo {
                retry: attempt > 0,
                files: true,
            });
            let answer = tokio::time::timeout(SUDO_WAIT, question.answers.recv()).await;
            let Ok(Some(SudoAnswer(Some(password)))) = answer else {
                break;
            };
            let sudo = Sudo::Password(password);
            match session.check_file_sudo(&sudo).await {
                Ok(()) => {
                    question.sudo = Some(DockerRoute::Command(Some(sudo)));
                    return true;
                }
                Err(DockerError::SudoRefused(_)) => {}
                Err(_) => break,
            }
        }
        question.declined = Some(Instant::now());
        false
    }

    /// Emplacement réel d'un fichier permis. `ask` : l'utilisateur peut être interrogé.
    pub async fn place(
        &self,
        session: &Session,
        docker: &DockerRoute,
        project: &str,
        file: &str,
        ask: Option<&UnboundedSender<DockerEvent>>,
    ) -> Result<Place, DockerError> {
        let anchor = self.anchor(project, file).ok_or(FileProblem::NotInStack)?;
        let known = lock(&self.places).get(&anchor).cloned();
        let place = match known {
            Some(place) => place,
            None => {
                let mut found = self.find(session, docker, &anchor).await;
                if let (Err(DockerError::File(FileProblem::SudoPassword)), Some(results)) =
                    (&found, ask)
                    && self.unlock(session, results).await
                {
                    found = self.find(session, docker, &anchor).await;
                }
                let place = found?;
                lock(&self.places).insert(anchor.clone(), place.clone());
                place
            }
        };
        if file == anchor {
            return Ok(place);
        }
        // Le `.env` est dans le même dossier.
        let folder = docker_cli::parent(&place.path).trim_end_matches('/');
        Ok(Place {
            path: format!("{folder}/.env"),
            ..place
        })
    }

    /// Oublie un emplacement (fichier déplacé depuis).
    pub fn forget(&self, project: &str, file: &str) {
        if let Some(anchor) = self.anchor(project, file) {
            lock(&self.places).remove(&anchor);
        }
    }

    /// Cherche un fichier compose : sur le serveur, puis derrière les montages des conteneurs.
    async fn find(
        &self,
        session: &Session,
        docker: &DockerRoute,
        file: &str,
    ) -> Result<Place, DockerError> {
        let files = self.route(docker).await;
        let place = |path: &str, container: Option<&str>, sudo| Place {
            path: path.to_owned(),
            container: container.map(str::to_owned),
            sudo,
        };
        let mut refused = None;
        let mut no_file = false;
        match session.probe_stack_file(&files, file).await {
            Ok(Probe::File(sudo)) => return Ok(place(file, None, sudo)),
            Ok(Probe::NoFile) => no_file = true,
            Ok(Probe::Nothing) => {}
            Err(DockerError::File(problem)) => refused = Some(problem),
            Err(e) => return Err(e),
        }
        let list = session
            .docker_request(docker, "GET", "/containers/json?all=1", None, MAX_LIST)
            .await?;
        let mut found: Vec<(Place, bool)> = Vec::new();
        for candidate in candidates(&list.body, file) {
            let source = match &candidate.source {
                Ok(source) => source.clone(),
                Err(volume) => match volume_folder(session, docker, volume).await {
                    Some(source) => source,
                    None => continue,
                },
            };
            let path = format!("{source}{}", candidate.rest);
            if found.iter().any(|(p, _)| p.path == path) {
                continue;
            }
            match session.probe_stack_file(&files, &path).await {
                Ok(Probe::File(sudo)) => {
                    let container = Some(candidate.container.as_str());
                    found.push((place(&path, container, sudo), candidate.running));
                }
                Ok(_) | Err(DockerError::Invalid(_)) => {}
                // Un dossier caché par ses droits : un mot de passe sudo peut l'ouvrir.
                Err(DockerError::File(problem)) => {
                    if refused != Some(FileProblem::SudoPassword) {
                        refused = Some(problem);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        if found.len() > 1 && found.iter().any(|(_, running)| *running) {
            found.retain(|(_, running)| *running);
        }
        match (found.len(), refused) {
            (1, _) => Ok(found.remove(0).0),
            (0, Some(problem)) => Err(problem.into()),
            // Fichier compose effacé, dossier toujours là : le `.env` reste lisible.
            (0, None) if no_file => Ok(place(file, None, false)),
            (0, None) => Err(FileProblem::Missing.into()),
            _ => Err(FileProblem::Ambiguous.into()),
        }
    }
}

/// Dossier d'un volume sur le serveur (la liste des conteneurs ne le donne pas toujours).
async fn volume_folder(session: &Session, docker: &DockerRoute, name: &str) -> Option<String> {
    let path = format!("/volumes/{name}");
    let reply = session
        .docker_request(docker, "GET", &path, None, 64 * 1024)
        .await
        .ok()?;
    let json: serde_json::Value = serde_json::from_slice(&reply.body).ok()?;
    let folder = json.get("Mountpoint")?.as_str()?;
    is_plain(folder).then(|| folder.trim_end_matches('/').to_owned())
}

/// Vérifie le fichier contre la liste de Docker, relue à chaque fois.
pub async fn allow(
    session: &Session,
    route: &DockerRoute,
    stacks: &Stacks,
    project: &str,
    file: &str,
) -> Result<(), DockerError> {
    let args = docker_cli::compose_args(ComposeAction::Ls, None, &[], &[], None)?;
    let out = session.docker_cli(route, &args, MAX_REPLY).await?;
    if out.status == Some(0) {
        stacks.learn(&out.stdout);
    }
    if stacks.allows(project, file) {
        Ok(())
    } else {
        Err(FileProblem::NotInStack.into())
    }
}

/// Fichiers réels d'une commande compose et chemin pour la lancer (sudo si un fichier n'est
/// lisible que par lui). `down` et `restart` se passent des fichiers introuvables : Docker
/// retrouve la stack par son nom.
pub async fn compose_files(
    session: &Session,
    docker: &DockerRoute,
    stacks: &Stacks,
    action: ComposeAction,
    project: &str,
    files: &[String],
    results: &UnboundedSender<DockerEvent>,
) -> Result<(Vec<String>, DockerRoute), DockerError> {
    let by_name = matches!(action, ComposeAction::Down | ComposeAction::Restart);
    let mut real = Vec::with_capacity(files.len());
    let mut route = docker.clone();
    for file in files {
        // Un fichier que Docker ne donne pas pour cette stack n'est ni cherché ni ouvert par
        // sudo : la commande part avec ce chemin, comme avant.
        if !stacks.allows(project, file) {
            real.push(file.clone());
            continue;
        }
        let ask = (!by_name).then_some(results);
        match stacks.place(session, docker, project, file, ask).await {
            Ok(place) => {
                if place.sudo && !matches!(route, DockerRoute::Command(Some(_))) {
                    route = match stacks.route(docker).await {
                        sudo @ DockerRoute::Command(Some(_)) => sudo,
                        _ => DockerRoute::Command(Some(Sudo::NoPassword)),
                    };
                }
                real.push(place.path);
            }
            Err(DockerError::File(_)) if by_name => return Ok((Vec::new(), docker.clone())),
            Err(e) => return Err(e),
        }
    }
    Ok((real, route))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stacks() -> Stacks {
        Stacks::new(tokio::sync::mpsc::unbounded_channel().1)
    }

    #[test]
    fn only_the_files_docker_gives_for_the_stack_are_open() {
        let stacks = stacks();
        assert!(!stacks.allows("web", "/srv/web/compose.yml"));
        stacks.learn(
            br#"[{"Name":"web","Status":"running(1)","ConfigFiles":"/srv/web/compose.yml,/srv/web/prod.yaml"},
                {"Name":"odd","Status":"","ConfigFiles":"/etc/shadow"},
                {"Name":"rel","Status":"","ConfigFiles":"compose.yml"}]"#,
        );
        for good in [
            "/srv/web/compose.yml",
            "/srv/web/prod.yaml",
            "/srv/web/.env",
        ] {
            assert!(stacks.allows("web", good), "{good}");
        }
        for bad in [
            "/srv/web/../web/compose.yml",
            "/srv/web/.env.prod",
            "/srv/.env",
            "/etc/shadow",
            "",
        ] {
            assert!(!stacks.allows("web", bad), "{bad}");
        }
        // Ni le fichier d'une autre stack, ni un fichier qui n'est pas du YAML.
        assert!(!stacks.allows("odd", "/srv/web/compose.yml"));
        assert!(!stacks.allows("odd", "/etc/shadow"));
        assert!(!stacks.allows("rel", "compose.yml"));
        // Une liste où la stack n'est plus (après `down`) ne l'oublie pas.
        stacks.learn(b"[]");
        stacks.learn(b"pas du json");
        assert!(stacks.allows("web", "/srv/web/compose.yml"));
    }

    #[test]
    fn a_path_of_a_container_is_found_behind_its_mounts() {
        let json = br#"[
            {"Names":["/off"],"State":"exited","Mounts":[
                {"Type":"bind","Source":"/old","Destination":"/app/data"}]},
            {"Names":["/dockhand"],"State":"running","Mounts":[
                {"Type":"bind","Source":"/var/run/docker.sock","Destination":"/var/run/docker.sock"},
                {"Type":"volume","Name":"app","Source":"","Destination":"/app"},
                {"Type":"bind","Source":"/opt/dockhand/","Destination":"/app/data/"}]},
            {"Names":["/vol"],"State":"running","Mounts":[
                {"Type":"volume","Name":"data","Source":"","Destination":"/app/data"}]},
            {"Names":["/other"],"State":"running","Mounts":[
                {"Type":"bind","Source":"/x","Destination":"/app/dat"},
                {"Type":"bind","Source":"../y","Destination":"/app/data"}]},
            {"Names":["/none"]}
        ]"#;
        let found = candidates(json, "/app/data/stacks/pi/compose.yaml");
        let short: Vec<_> = found
            .iter()
            .map(|c| (c.container.as_str(), c.source.clone(), c.rest.as_str()))
            .collect();
        let rest = "/stacks/pi/compose.yaml";
        assert_eq!(
            short,
            [
                ("dockhand", Ok("/opt/dockhand".to_owned()), rest),
                ("vol", Err("data".to_owned()), rest),
                ("off", Ok("/old".to_owned()), rest),
            ]
        );
        for bad in [
            "/app/data/../../etc/x.yml",
            "app/data/x.yml",
            "/app",
            "/srv/x.yml",
        ] {
            assert!(candidates(json, bad).is_empty(), "{bad}");
        }
        assert!(candidates(b"{}", "/app/data/x.yml").is_empty());
    }

    #[test]
    fn a_stack_redeployed_from_here_keeps_its_first_path() {
        let stacks = stacks();
        let list = |file: &str| format!(r#"[{{"Name":"web","ConfigFiles":"{file}"}}]"#);
        stacks.learn(list("/app/data/web/compose.yaml").as_bytes());
        stacks.learn(list("/opt/dockhand/web/compose.yaml").as_bytes());
        assert!(stacks.allows("web", "/app/data/web/compose.yaml"));
        assert!(stacks.allows("web", "/opt/dockhand/web/.env"));
        assert!(!stacks.allows("web", "/opt/dockhand/.env"));
    }
}
