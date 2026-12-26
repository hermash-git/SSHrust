//! Fichiers qu'un plugin peut ouvrir (permission `docker.files`) : SSHRUST demande lui-même
//! `docker compose ls` et n'accepte que les fichiers compose de la stack et le `.env` de leur
//! dossier. Une stack arrêtée par `down` quitte cette liste : ses fichiers restent permis
//! jusqu'à la fin de la connexion, pour pouvoir la corriger et la relancer.

use std::collections::HashMap;
use std::sync::Mutex;

use sshrust_core::Session;
use sshrust_core::docker::{DockerError, DockerRoute};
use sshrust_core::docker_cli::{self, ComposeAction};
use sshrust_core::stack_file::FileProblem;

use crate::docker_link::MAX_REPLY;

/// Fichiers compose par projet, vus pendant la connexion.
#[derive(Debug, Default)]
pub struct Stacks(Mutex<HashMap<String, Vec<String>>>);

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Listed {
    name: String,
    #[serde(default)]
    config_files: String,
}

impl Stacks {
    /// Retient la réponse de `compose ls --format json` (illisible = ignorée).
    pub fn learn(&self, json: &[u8]) {
        let Ok(listed) = serde_json::from_slice::<Vec<Listed>>(json) else {
            return;
        };
        let mut known = match self.0.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        };
        for project in listed {
            let files = project.config_files.split(',').map(str::to_owned);
            known.insert(project.name, files.collect());
        }
    }

    /// Ce fichier appartient à la stack.
    pub fn allows(&self, project: &str, file: &str) -> bool {
        let known = match self.0.lock() {
            Ok(known) => known,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(files) = known.get(project) else {
            return false;
        };
        let yaml = |f: &str| f.ends_with(".yml") || f.ends_with(".yaml");
        let env = |f: &str| match docker_cli::parent(f) {
            "/" => file == "/.env",
            folder => file == format!("{folder}/.env"),
        };
        files
            .iter()
            .any(|f| f.starts_with('/') && ((yaml(f) && f == file) || env(f)))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_files_docker_gives_for_the_stack_are_open() {
        let stacks = Stacks::default();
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
}
