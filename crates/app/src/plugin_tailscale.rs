//! Demandes de l'API 0.4 exécutées par l'interface : état Tailscale de la machine locale
//! (`tailscale.read`) et hôtes proposés (`hosts.propose`), vérifiées d'abord par le fil du
//! plugin (permission).
//!
//! Hôtes proposés : SSHRUST vérifie chaque entrée, écarte celles dont l'adresse existe déjà
//! et demande confirmation à CHAQUE fois. Les hôtes sont seulement ajoutés, dans le dossier
//! du plugin : jamais supprimés ni modifiés. Leur clé d'hôte est confirmée à la première
//! connexion, comme pour tout hôte.

use iced::Task;
use sshrust_core::hosts::normalize_folder;
use sshrust_core::{Host, HostAuth};
use sshrust_plugin::api::{Event, ProposedHost, Request};

use crate::app::{App, Message, Modal};
use crate::plugins::PluginMsg;
use crate::tailscale;

/// Hôtes proposés d'un coup au plus.
pub const MAX_PROPOSED: usize = 200;
const MAX_NAME: usize = 64;
const MAX_KEY: usize = 128;
const MAX_TAG: usize = 32;
const MAX_HOST_TAGS: usize = 8;

/// Proposition à confirmer.
#[derive(Debug, Clone)]
pub struct Proposal {
    pub index: usize,
    pub generation: u64,
    pub plugin: String,
    pub folder: String,
    pub hosts: Vec<ProposedHost>,
    /// Clés écartées parce que l'adresse existe déjà.
    pub existing: Vec<String>,
}

/// Nom DNS ou adresse IP, sans rien qui puisse passer pour une option ou un chemin.
pub fn is_safe_address(address: &str) -> bool {
    if address.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    address.len() <= 253
        && address.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Tag ACL (`tag:prod`) → tag SSHRUST (`prod`) ; `None` si inutilisable.
fn tag(text: &str) -> Option<String> {
    let tag = text.strip_prefix("tag:").unwrap_or(text);
    (!tag.is_empty()
        && tag.len() <= MAX_TAG
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then(|| tag.to_owned())
}

/// Entrée vérifiée (nom et tags nettoyés), ou `None`.
pub fn check(host: &ProposedHost) -> Option<ProposedHost> {
    let name = host.name.trim();
    let valid_key = !host.key.is_empty()
        && host.key.len() <= MAX_KEY
        && !host.key.chars().any(char::is_control);
    let valid_name =
        !name.is_empty() && name.chars().count() <= MAX_NAME && !name.chars().any(char::is_control);
    (valid_key && valid_name && host.port != 0 && is_safe_address(&host.address)).then(|| {
        let mut tags: Vec<String> = host.tags.iter().filter_map(|t| tag(t)).collect();
        tags.dedup();
        tags.truncate(MAX_HOST_TAGS);
        ProposedHost {
            key: host.key.clone(),
            name: name.to_owned(),
            address: host.address.to_ascii_lowercase(),
            port: host.port,
            tags,
        }
    })
}

impl App {
    pub(crate) fn plugin_app_request(
        &mut self,
        index: usize,
        generation: u64,
        request: Request,
    ) -> Task<Message> {
        match request {
            Request::TailscaleStatus { id } => self.tailscale_status(index, generation, id),
            Request::ProposeHosts { hosts } => {
                self.propose_hosts(index, generation, hosts);
                Task::none()
            }
            Request::Timer { id, seconds } => {
                self.plugin_timer(index, id, seconds);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn refuse(&mut self, index: usize, request: &str, reason: &str) {
        self.plugins.send_event(
            index,
            Event::Refused {
                request: request.into(),
                reason: reason.into(),
            },
        );
    }

    /// Une lecture à la fois par plugin : la commande est lancée hors du fil d'interface.
    fn tailscale_status(&mut self, index: usize, generation: u64, id: String) -> Task<Message> {
        let Some(run) = self
            .plugins
            .entries
            .get_mut(index)
            .and_then(|e| e.run.as_mut())
        else {
            return Task::none();
        };
        if run.tailscale_busy {
            self.refuse(
                index,
                "tailscale_status",
                "a status read is already running",
            );
            return Task::none();
        }
        run.tailscale_busy = true;
        Task::perform(
            async {
                tokio::task::spawn_blocking(tailscale::status)
                    .await
                    .unwrap_or(Err(tailscale::StatusError::Invalid))
            },
            move |result| {
                Message::Plugin(PluginMsg::Tailscale(
                    index,
                    generation,
                    id.clone(),
                    result.map_err(|e| e.to_string()),
                ))
            },
        )
    }

    pub(crate) fn tailscale_done(
        &mut self,
        index: usize,
        generation: u64,
        id: String,
        result: Result<sshrust_plugin::api::Tailnet, String>,
    ) {
        let Some(run) = self
            .plugins
            .entries
            .get_mut(index)
            .and_then(|e| e.run.as_mut())
            .filter(|run| run.generation == generation)
        else {
            return;
        };
        run.tailscale_busy = false;
        let (status, error) = match result {
            Ok(status) => (Some(status), None),
            Err(error) => (None, Some(error)),
        };
        self.plugins
            .send_event(index, Event::TailscaleStatus { id, status, error });
    }

    fn propose_hosts(&mut self, index: usize, generation: u64, hosts: Vec<ProposedHost>) {
        const REQUEST: &str = "propose_hosts";
        if !self.plugin_shown(index) {
            return self.refuse(index, REQUEST, "the plugin page is not shown");
        }
        if self.modal.is_some() || self.lock_screen.is_some() {
            return self.refuse(index, REQUEST, "another window is open");
        }
        let Ok(store) = &self.store else {
            return self.refuse(index, REQUEST, "the host list cannot be saved");
        };
        let Some(plugin) = self
            .plugins
            .entries
            .get(index)
            .map(|e| e.found.manifest.name.clone())
        else {
            return;
        };
        let folder = normalize_folder(&plugin).unwrap_or_else(|| "Plugins".into());
        let known: Vec<String> = store
            .hosts()
            .iter()
            .map(|h| h.address.to_ascii_lowercase())
            .collect();
        let mut fresh: Vec<ProposedHost> = Vec::new();
        let mut existing = Vec::new();
        for host in hosts.iter().take(MAX_PROPOSED).filter_map(check) {
            if known.contains(&host.address) {
                existing.push(host.key);
            } else if !fresh.iter().any(|h| h.address == host.address) {
                fresh.push(host);
            }
        }
        if fresh.is_empty() {
            return self.plugins.send_event(
                index,
                Event::HostsAdded {
                    added: Vec::new(),
                    existing,
                    cancelled: false,
                },
            );
        }
        self.modal = Some(Modal::ConfirmProposedHosts(Proposal {
            index,
            generation,
            plugin,
            folder,
            hosts: fresh,
            existing,
        }));
    }

    /// L'utilisateur a confirmé : hôtes ajoutés dans le dossier du plugin.
    pub(crate) fn confirm_proposed_hosts(&mut self) {
        let Some(Modal::ConfirmProposedHosts(proposal)) = self.modal.take() else {
            return;
        };
        let Ok(store) = &mut self.store else {
            return;
        };
        // Utilisateur hérité du dossier s'il en a un ; sinon celui de cette machine.
        let user = if store.inherited(Some(&proposal.folder)).user.is_some() {
            String::new()
        } else {
            crate::storage::default_user()
        };
        let mut added = Vec::new();
        let mut existing = proposal.existing;
        for host in proposal.hosts {
            // Revérifié : la liste a pu changer pendant que la fenêtre était ouverte.
            if store
                .hosts()
                .iter()
                .any(|h| h.address.eq_ignore_ascii_case(&host.address))
            {
                existing.push(host.key);
                continue;
            }
            store.upsert(Host {
                id: 0,
                name: host.name,
                address: host.address,
                port: host.port,
                user: user.clone(),
                auth: HostAuth::Inherit,
                group: Some(proposal.folder.clone()),
                tags: host.tags,
                fingerprint: None,
                last_connected: None,
                tunnels: Vec::new(),
                jump: None,
                import_jump: None,
                highlights: Vec::new(),
                buttons: Vec::new(),
                log: false,
                color: None,
                actions: Vec::new(),
                passwords: Vec::new(),
                protocol: Default::default(),
                serial: None,
            });
            added.push(host.key);
        }
        if let Err(error) = self.save_store() {
            self.error(error);
        }
        if self.plugins.generation(proposal.index) == Some(proposal.generation) {
            self.plugins.send_event(
                proposal.index,
                Event::HostsAdded {
                    added,
                    existing,
                    cancelled: false,
                },
            );
        }
    }

    /// Fenêtre fermée sans ajout.
    pub(crate) fn cancel_proposed_hosts(&mut self, proposal: Proposal) {
        if self.plugins.generation(proposal.index) == Some(proposal.generation) {
            self.plugins.send_event(
                proposal.index,
                Event::HostsAdded {
                    added: Vec::new(),
                    existing: proposal.existing,
                    cancelled: true,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposed(key: &str, name: &str, address: &str) -> ProposedHost {
        ProposedHost {
            key: key.into(),
            name: name.into(),
            address: address.into(),
            port: 22,
            tags: vec!["tag:prod".into(), "tag:bad tag".into(), "tag:prod".into()],
        }
    }

    #[test]
    fn proposed_hosts_are_checked() {
        let ok = check(&proposed("n1", " web ", "Web.tail1234.ts.net")).unwrap();
        assert_eq!(ok.name, "web");
        assert_eq!(ok.address, "web.tail1234.ts.net");
        assert_eq!(ok.tags, ["prod"]);
        assert!(check(&proposed("n1", "v6", "fd7a:115c:a1e0::1")).is_some());
        for address in [
            "-oProxyCommand=x",
            "a b",
            "host;rm",
            "",
            "a..b",
            "/etc/passwd",
            "x\u{1b}[31m",
        ] {
            assert!(check(&proposed("n1", "x", address)).is_none(), "{address}");
        }
        assert!(check(&proposed("", "x", "a.b")).is_none(), "clé vide");
        assert!(check(&proposed("n1", "a\nb", "a.b")).is_none(), "nom piégé");
        assert!(check(&proposed("n1", "  ", "a.b")).is_none(), "nom vide");
        let mut zero = proposed("n1", "x", "a.b");
        zero.port = 0;
        assert!(check(&zero).is_none());
    }

    fn sent(app: &mut App) -> Vec<Event> {
        std::mem::take(&mut app.plugins.entries[0].run.as_mut().unwrap().pending)
    }

    #[test]
    fn proposed_hosts_are_added_only_after_confirmation_without_duplicates() {
        let mut app = crate::chain::tests::app();
        app.plugins =
            crate::plugins::tests::install(&crate::plugins::tests::temp_dir(), "\"hosts.propose\"");
        app.plugins.entries[0].run = Some(crate::plugins::Run::default());
        let before = app.store.as_ref().unwrap().hosts().len();
        let request = || Request::ProposeHosts {
            hosts: vec![
                proposed("n1", "web", "web.tail.ts.net"),
                proposed("n2", "same", "DIRECT.example"),
                proposed("n3", "bad", "-oProxyCommand=x"),
                proposed("n4", "web again", "web.tail.ts.net"),
            ],
        };
        // Page du plugin non affichée : refusé, aucune fenêtre.
        let _ = app.plugin_app_request(0, 0, request());
        assert!(app.modal.is_none());
        assert!(matches!(&sent(&mut app)[..], [Event::Refused { .. }]));

        app.page = crate::app::Page::Plugin(crate::plugins::PluginPage {
            entry: 0,
            section: 0,
        });
        // Annulé : rien n'est ajouté, le plugin le sait.
        let _ = app.plugin_app_request(0, 0, request());
        match &app.modal {
            Some(Modal::ConfirmProposedHosts(p)) => {
                assert_eq!(p.folder, "Hello");
                let keys: Vec<_> = p.hosts.iter().map(|h| h.key.as_str()).collect();
                assert_eq!(keys, ["n1"], "invalide et doublon écartés");
                assert_eq!(p.existing, ["n2"]);
            }
            _ => panic!("fenêtre attendue"),
        }
        let _ = app.update(Message::CancelModal);
        assert_eq!(app.store.as_ref().unwrap().hosts().len(), before);
        assert!(matches!(
            &sent(&mut app)[..],
            [Event::HostsAdded {
                cancelled: true,
                ..
            }]
        ));

        // Confirmé : ajouté dans le dossier du plugin, tags sans « tag: ».
        let _ = app.plugin_app_request(0, 0, request());
        let _ = app.update(Message::ConfirmProposedHosts);
        let store = app.store.as_ref().unwrap();
        assert_eq!(store.hosts().len(), before + 1);
        let web = store
            .hosts()
            .iter()
            .find(|h| h.address == "web.tail.ts.net")
            .unwrap();
        assert_eq!(web.group.as_deref(), Some("Hello"));
        assert_eq!(web.tags, ["prod"]);
        assert_eq!(web.port, 22);
        assert!(
            web.fingerprint.is_none(),
            "clé confirmée à la 1re connexion"
        );
        assert!(!web.user.is_empty());
        match &sent(&mut app)[..] {
            [
                Event::HostsAdded {
                    added,
                    existing,
                    cancelled: false,
                },
            ] => {
                assert_eq!(added, &["n1"]);
                assert_eq!(existing, &["n2"]);
            }
            other => panic!("{other:?}"),
        }

        // Deuxième fois : tout existe déjà, aucune fenêtre.
        let _ = app.plugin_app_request(0, 0, request());
        assert!(app.modal.is_none());
        assert_eq!(app.store.as_ref().unwrap().hosts().len(), before + 1);
        match &sent(&mut app)[..] {
            [
                Event::HostsAdded {
                    added, existing, ..
                },
            ] => {
                assert!(added.is_empty());
                assert_eq!(existing, &["n1", "n2", "n4"]);
            }
            other => panic!("{other:?}"),
        }
    }
}
