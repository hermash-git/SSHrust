//! Connexion à travers des rebonds (`ProxyJump`). Chaque saut suit le parcours d'un hôte
//! direct, dans l'ordre : clé d'hôte lue (à travers les sauts déjà franchis) puis confirmée
//! ou bloquée, secret obtenu ; la cible vient en dernier. Rien n'est envoyé à la cible avant
//! que TOUS les sauts aient été vérifiés.

use iced::Task;
use sshrust_core::{Host, HostKeyPolicy, Zeroizing};

use crate::app::{App, Message};
use crate::session::{self, Connection, Hop, SecretSlot};
use crate::t;
use crate::tunnels::HostChoice;

/// Parcours en cours vers `target` à travers `hops` (du premier au dernier).
pub(crate) struct Chain {
    pub(crate) target: u64,
    pub(crate) hops: Vec<u64>,
    /// Secret obtenu pour chaque saut déjà franchi (même ordre que `hops`).
    pub(crate) secrets: Vec<Option<Zeroizing<String>>>,
}

impl Chain {
    /// Hôte dont la clé et le secret sont attendus maintenant.
    pub(crate) fn current(&self) -> u64 {
        self.hops
            .get(self.secrets.len())
            .copied()
            .unwrap_or(self.target)
    }
}

/// Suite donnée au secret obtenu pour un hôte.
pub(crate) enum Step {
    /// Un rebond a été franchi : on lit la clé du saut suivant.
    Next(Task<Message>),
    /// Tout est vérifié : connexion (directe ou par rebonds) et ses secrets.
    /// `Box` : `Connection` est bien plus grande que les autres variantes (clippy
    /// `large_enum_variant`, plus marqué sous Windows).
    Open(Box<Connection>, SecretSlot),
    /// Parcours impossible (message pour l'utilisateur).
    Blocked(String),
}

impl App {
    /// Début d'une connexion demandée par l'utilisateur : prépare les rebonds éventuels et
    /// renvoie l'hôte dont il faut lire la clé en premier.
    pub(crate) fn start_chain(&mut self, host_id: u64) -> Result<u64, String> {
        self.chain = None;
        let hops: Vec<u64> = match &self.store {
            Ok(store) => store
                .jump_chain(host_id)
                .map_err(|e| crate::errors::jump(&e))?
                .iter()
                .map(|h| h.id)
                .collect(),
            Err(_) => Vec::new(),
        };
        let Some(&first) = hops.first() else {
            return Ok(host_id);
        };
        self.chain = Some(Chain {
            target: host_id,
            hops,
            secrets: Vec::new(),
        });
        Ok(first)
    }

    /// Lit la clé de l'hôte `host_id` : en direct, ou à travers les rebonds déjà franchis
    /// s'il est l'étape courante d'un parcours.
    pub(crate) fn probe(&mut self, host_id: u64) -> Task<Message> {
        let Some(host) = self.host(host_id).cloned() else {
            return Task::none();
        };
        if !self.probing.insert(host_id) {
            return Task::none();
        }
        self.info(t!("chain-checking-key", name = host.name.as_str()));
        let (address, port) = (host.address.clone(), host.port);
        let via = self
            .chain
            .as_ref()
            .filter(|c| c.current() == host_id && !c.secrets.is_empty())
            .and_then(|c| self.via(c));
        Task::perform(
            async move {
                let key = match via {
                    None => sshrust_core::probe_host_key(&address, port).await,
                    Some((connection, secret)) => match session::open(&connection, &secret).await {
                        Ok(route) => {
                            let key = route.probe_host_key(&address, port).await;
                            let _ = route.disconnect().await;
                            key
                        }
                        Err(e) => Err(e),
                    },
                };
                key.map_err(|e| crate::errors::core(&e))
            },
            move |result| Message::HostKeyProbed(host_id, result),
        )
    }

    /// Connexion jusqu'au dernier saut franchi de `chain` (pour lire la clé du suivant).
    fn via(&self, chain: &Chain) -> Option<(Connection, SecretSlot)> {
        let mut hops = self.hops(&chain.hops[..chain.secrets.len()])?;
        let last = hops.pop()?;
        let mut secrets = chain.secrets.clone();
        let secret = secrets.pop().flatten();
        Some((
            Connection {
                host_id: last.host_id,
                target: last.target,
                auth: last.auth,
                jumps: hops,
                log: None,
                protocol: sshrust_core::Protocol::Ssh,
                serial: None,
                exec: None,
                local: None,
            },
            SecretSlot::with_jumps(secret, secrets),
        ))
    }

    /// Rebonds enregistrés `ids`, avec leur vérification de clé normale (`known_hosts`).
    fn hops(&self, ids: &[u64]) -> Option<Vec<Hop>> {
        let paths = self.paths.as_ref()?;
        ids.iter()
            .map(|&id| {
                self.host(id).map(|h| Hop {
                    host_id: h.id,
                    name: h.name.clone(),
                    target: h.target(HostKeyPolicy::KnownHosts(paths.known_hosts())),
                    auth: h.auth.clone(),
                })
            })
            .collect()
    }

    /// Le secret de `host` est obtenu (ou inutile) : saut suivant, ou connexion complète.
    pub(crate) fn chain_step(&mut self, host: &Host, secret: Option<Zeroizing<String>>) -> Step {
        let Some(paths) = &self.paths else {
            return Step::Blocked(t!("chain-no-config-dir"));
        };
        let target = host.target(HostKeyPolicy::KnownHosts(paths.known_hosts()));
        match &mut self.chain {
            Some(chain) if chain.current() == host.id && chain.target != host.id => {
                chain.secrets.push(secret);
                let next = chain.current();
                Step::Next(self.probe(next))
            }
            Some(chain) if chain.target == host.id && chain.secrets.len() == chain.hops.len() => {
                let chain = self.chain.take().expect("parcours présent");
                let Some(jumps) = self.hops(&chain.hops) else {
                    return Step::Blocked(t!("chain-jump-removed", name = host.name.as_str()));
                };
                Step::Open(
                    Box::new(Connection {
                        host_id: host.id,
                        target,
                        auth: host.auth.clone(),
                        jumps,
                        log: None,
                        protocol: sshrust_core::Protocol::Ssh,
                        serial: None,
                        exec: None,
                        local: None,
                    }),
                    SecretSlot::with_jumps(secret, chain.secrets),
                )
            }
            // Jamais de connexion directe vers un hôte qui doit passer par un rebond.
            _ if host.jump.is_some() => {
                Step::Blocked(t!("chain-direct-refused", name = host.name.as_str()))
            }
            _ => Step::Open(
                Box::new(Connection {
                    host_id: host.id,
                    target,
                    auth: host.auth.clone(),
                    jumps: Vec::new(),
                    log: None,
                    protocol: sshrust_core::Protocol::Ssh,
                    serial: None,
                    exec: None,
                    local: None,
                }),
                SecretSlot::new(secret),
            ),
        }
    }

    /// Rebonds proposés dans le formulaire de l'hôte `editing` (0 = nouvel hôte) : tous les
    /// hôtes enregistrés sauf ceux qui créeraient une boucle.
    pub(crate) fn jump_choices(&self, editing: u64) -> Vec<HostChoice> {
        let Ok(store) = &self.store else {
            return Vec::new();
        };
        store
            .hosts()
            .iter()
            .filter(|h| h.id != editing && !store.would_loop(editing, h.id))
            .map(|h| HostChoice {
                id: h.id,
                name: h.name.clone(),
            })
            .collect()
    }

    /// Vrai si un parcours vers `host_id` attend encore une clé ou une réponse.
    pub(crate) fn chain_pending(&self, host_id: u64) -> bool {
        self.chain.as_ref().is_some_and(|c| c.target == host_id)
            && (!self.probing.is_empty() || self.modal.is_some())
    }

    /// Secrets d'une reconnexion SANS invite : cible (`secret`) et chaque rebond
    /// (trousseau ouvert, mémorisés, clé non chiffrée, agent). Erreur lisible sinon.
    pub(crate) fn restart_secrets(
        &self,
        connection: &Connection,
        secret: Option<Zeroizing<String>>,
    ) -> Result<SecretSlot, String> {
        let mut jumps = Vec::with_capacity(connection.jumps.len());
        for hop in &connection.jumps {
            match self.secret_without_prompt(hop.host_id) {
                Some(secret) => jumps.push(secret),
                None => {
                    return Err(format!(
                        "Le secret du rebond « {} » n'est plus disponible : rouvrez la \
                         session depuis la page Hôtes.",
                        hop.name
                    ));
                }
            }
        }
        Ok(SecretSlot::with_jumps(secret, jumps))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use sshrust_core::{HostAuth, HostStore};

    use super::*;
    use crate::settings::Settings;
    use crate::storage::Paths;

    /// Application sur un dossier temporaire : bastion (1) ← interne (2) ← base (3), et un
    /// hôte direct (4). Tous par mot de passe.
    pub(crate) fn app() -> App {
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "sshrust-chain-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let paths = Paths {
            hosts_file: root.join("hosts.toml"),
            home: root.join("home"),
            ssh_config: root.join("ssh_config"),
            known_hosts: root.join("known_hosts"),
            ssh_known_hosts: root.join("openssh_known_hosts"),
            vault_file: root.join("vault.age"),
        };
        let mut app = App::with(Some(paths.clone()), Settings::default(), None);
        let mut store = HostStore::load(&paths.hosts_file).unwrap();
        for (id, name, jump) in [
            (1, "bastion", None),
            (2, "interne", Some(1)),
            (3, "base", Some(2)),
            (4, "direct", None),
        ] {
            store.upsert(Host {
                passwords: Vec::new(),
                id,
                name: name.into(),
                address: format!("{name}.example"),
                port: 22,
                user: "u".into(),
                auth: HostAuth::Password,
                group: None,
                tags: Vec::new(),
                fingerprint: None,
                last_connected: None,
                tunnels: Vec::new(),
                jump,
                import_jump: None,
                highlights: Vec::new(),
                buttons: Vec::new(),
                log: false,
                color: None,
                actions: Vec::new(),
                protocol: Default::default(),
                serial: None,
            });
        }
        app.store = Ok(store);
        app
    }

    fn secret(s: &str) -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(s.into()))
    }

    fn host(app: &App, id: u64) -> Host {
        app.host(id).cloned().unwrap()
    }

    #[test]
    fn direct_host_opens_without_jumps() {
        let mut app = app();
        assert_eq!(app.start_chain(4), Ok(4));
        assert!(app.chain.is_none());
        let Step::Open(connection, slot) = app.chain_step(&host(&app, 4), secret("d")) else {
            panic!("connexion directe attendue");
        };
        assert!(connection.jumps.is_empty());
        assert_eq!(slot.take_all().0.as_deref().map(String::as_str), Some("d"));
    }

    #[test]
    fn every_hop_is_crossed_in_order_before_the_target() {
        let mut app = app();
        // La clé du PREMIER rebond est lue d'abord, jamais celle de la cible.
        assert_eq!(app.start_chain(3), Ok(1));
        assert!(matches!(
            app.chain_step(&host(&app, 1), secret("s1")),
            Step::Next(_)
        ));
        assert!(app.probing.contains(&2), "clé du saut suivant en lecture");
        app.probing.clear();
        // La cible ne peut pas passer avant le saut courant.
        assert!(matches!(
            app.chain_step(&host(&app, 3), secret("x")),
            Step::Blocked(_)
        ));
        assert!(matches!(
            app.chain_step(&host(&app, 2), secret("s2")),
            Step::Next(_)
        ));
        assert!(app.probing.contains(&3));
        let Step::Open(connection, slot) = app.chain_step(&host(&app, 3), secret("s3")) else {
            panic!("connexion par rebonds attendue");
        };
        let names: Vec<_> = connection.jumps.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["bastion", "interne"]);
        let (target, jumps) = slot.take_all();
        assert_eq!(target.as_deref().map(String::as_str), Some("s3"));
        let jumps: Vec<_> = jumps.iter().map(|s| s.as_deref().cloned()).collect();
        assert_eq!(jumps, [Some("s1".to_owned()), Some("s2".to_owned())]);
        assert!(app.chain.is_none(), "parcours terminé");
    }

    /// Telnet (étape 24) : onglet ouvert tout de suite, sans lecture de clé, sans secret
    /// et sans rebond (même hérité) ; SFTP et tunnels refusés.
    #[test]
    fn a_telnet_host_opens_directly_and_refuses_sftp_and_tunnels() {
        let mut app = app();
        if let Ok(store) = &mut app.store {
            // « interne » passe normalement par le bastion.
            store.update(2, |h| {
                h.protocol = sshrust_core::Protocol::Telnet;
                h.port = 23;
            });
        }
        let _ = app.connect(2);
        assert!(app.probing.is_empty() && app.modal.is_none() && app.chain.is_none());
        let tab = app.tabs.last().expect("onglet Telnet");
        assert!(tab.connection.is_telnet());
        assert!(
            tab.connection.jumps.is_empty(),
            "jamais de rebond pour Telnet"
        );
        assert_eq!(tab.connection.label(), "telnet://interne.example:23");

        let _ = app.update(crate::app::Message::OpenSftp(2));
        assert!(app.sftp_tabs.is_empty(), "pas de SFTP en Telnet");
        assert!(matches!(&app.notice, Some((_, true))), "erreur affichée");
        let tabs = app.tabs.len();
        let _ = app.connect_for_tunnels(2);
        assert_eq!(app.tabs.len(), tabs);
        assert!(app.tunnel_opening.is_empty() && app.opening.is_empty());
    }

    /// Série (étape 24b) : comme Telnet, onglet direct avec les réglages de la ligne, sans
    /// rebond hérité, ni SFTP ni tunnels.
    #[test]
    fn a_serial_host_opens_directly_with_its_line_settings() {
        use sshrust_core::serial::{Parity, SerialSettings};
        let line = SerialSettings {
            baud: 115_200,
            parity: Parity::Even,
            ..SerialSettings::default()
        };
        let mut app = app();
        if let Ok(store) = &mut app.store {
            store.update(2, |h| {
                h.protocol = sshrust_core::Protocol::Serial;
                h.address = "/dev/ttyUSB0".into();
                h.port = 0;
                h.serial = Some(line);
            });
        }
        let _ = app.connect(2);
        assert!(app.probing.is_empty() && app.modal.is_none() && app.chain.is_none());
        let tab = app.tabs.last().expect("onglet série");
        assert!(!tab.connection.is_ssh() && !tab.connection.is_telnet());
        assert!(tab.connection.jumps.is_empty(), "jamais de rebond en série");
        assert_eq!(tab.connection.serial_settings(), line);
        assert_eq!(tab.connection.label(), "/dev/ttyUSB0");

        let _ = app.update(crate::app::Message::OpenSftp(2));
        assert!(app.sftp_tabs.is_empty(), "pas de SFTP en série");
        let tabs = app.tabs.len();
        let _ = app.connect_for_tunnels(2);
        assert_eq!(app.tabs.len(), tabs);
    }

    #[test]
    fn a_pending_chain_keeps_the_hand() {
        let mut app = app();
        let _ = app.connect(3);
        assert!(app.probing.contains(&1), "clé du premier rebond en lecture");
        // Une autre connexion pendant le parcours est refusée, le parcours reste intact.
        let _ = app.connect(4);
        assert!(!app.probing.contains(&4));
        assert_eq!(app.chain.as_ref().map(|c| c.target), Some(3));
        // Parcours abandonné (plus rien en attente) : une nouvelle connexion repart à zéro.
        app.probing.clear();
        let _ = app.connect(4);
        assert!(app.probing.contains(&4));
        assert!(app.chain.is_none());
    }

    #[test]
    fn a_host_behind_a_jump_never_connects_directly() {
        let mut app = app();
        // Aucun parcours en cours (par exemple après une annulation) : refus.
        assert!(matches!(
            app.chain_step(&host(&app, 2), secret("x")),
            Step::Blocked(_)
        ));
    }

    #[test]
    fn missing_or_looping_jumps_stop_before_any_probe() {
        let mut app = app();
        if let Ok(store) = &mut app.store {
            let mut bastion = store.get(1).cloned().unwrap();
            bastion.jump = Some(3);
            store.upsert(bastion);
        }
        assert!(app.start_chain(3).is_err());
        assert!(app.probing.is_empty());
    }

    #[test]
    fn jump_choices_exclude_the_host_and_loops() {
        let app = app();
        let ids =
            |editing| -> Vec<u64> { app.jump_choices(editing).iter().map(|c| c.id).collect() };
        assert_eq!(ids(0), [1, 2, 3, 4], "nouvel hôte : tous");
        // « bastion » ne peut pas passer par « interne » ni « base », qui passent par lui.
        assert_eq!(ids(1), [4]);
        assert_eq!(ids(3), [1, 2, 4]);
    }

    #[test]
    fn reconnecting_needs_every_hop_secret_without_prompt() {
        let mut app = app();
        assert_eq!(app.start_chain(2), Ok(1));
        let _ = app.chain_step(&host(&app, 1), secret("s1"));
        let Step::Open(connection, _) = app.chain_step(&host(&app, 2), secret("s2")) else {
            panic!("connexion attendue");
        };
        let error = app.restart_secrets(&connection, secret("s2")).err();
        assert!(error.is_some_and(|e| e.contains("bastion")));
        app.remembered.insert(1, Zeroizing::new("s1".into()));
        let slot = app.restart_secrets(&connection, secret("s2")).unwrap();
        assert_eq!(slot.take_all().1.len(), 1);
    }
}
