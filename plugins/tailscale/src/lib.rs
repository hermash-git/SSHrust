//! Plugin Tailscale de SSHRUST (étape 29b), en lecture seule : les machines du tailnet de CET
//! ordinateur, leur statut et leurs tags, et « Ajouter à SSHRUST ».
//!
//! Le plugin ne lance rien lui-même : il demande l'état à SSHRUST (`tailscale_status`), qui
//! lance une commande fixe et filtre la réponse, et propose des hôtes (`propose_hosts`), que
//! SSHRUST n'ajoute qu'après confirmation. Rien ne change sur le tailnet.

use sshrust_plugin_sdk::Plugin;
use sshrust_plugin_sdk::api::{
    Badge, ButtonStyle, Event, HostInfo, Machine, Permission, ProposedHost, Request, Response,
    TableRow, Tailnet, TextStyle, Tone, UiEvent, View,
};
use sshrust_plugin_sdk::view::{button, card, column, muted, row, table, text, title};

#[derive(Debug, Default)]
pub struct TailscalePlugin {
    english: bool,
    granted: Vec<Permission>,
    net: Option<Tailnet>,
    /// Échec de la dernière lecture (texte de SSHRUST : `not_installed`, `failed: …`…).
    error: Option<String>,
    /// Identifiant de la lecture attendue ; une réponse plus ancienne est ignorée.
    waiting: Option<String>,
    reads: u32,
    filter: String,
    show_offline: bool,
    /// Adresses déjà présentes dans SSHRUST (en minuscules).
    known: Vec<String>,
    /// Résultat du dernier ajout, à afficher.
    notice: Option<(String, Tone)>,
}

/// Adresse proposée : le nom MagicDNS, sinon la première IP.
pub fn address(machine: &Machine) -> Option<String> {
    if !machine.dns_name.is_empty() {
        return Some(machine.dns_name.to_ascii_lowercase());
    }
    machine.ips.first().cloned()
}

/// Date seule d'un horodatage RFC 3339 (`2026-12-20T10:00:00Z` → `2026-12-20`).
fn day(stamp: &str) -> &str {
    stamp.split('T').next().unwrap_or("")
}

impl TailscalePlugin {
    fn tr(&self, fr: &'static str, en: &'static str) -> &'static str {
        if self.english { en } else { fr }
    }

    fn has(&self, permission: Permission) -> bool {
        self.granted.contains(&permission)
    }

    fn read(&mut self) -> Vec<Request> {
        if !self.has(Permission::TailscaleRead) {
            return Vec::new();
        }
        self.reads += 1;
        let id = format!("s{}", self.reads);
        self.waiting = Some(id.clone());
        let mut requests = vec![Request::TailscaleStatus { id }];
        if self.has(Permission::HostsRead) {
            requests.push(Request::Hosts);
        }
        requests
    }

    fn is_known(&self, machine: &Machine) -> bool {
        address(machine).is_some_and(|a| self.known.contains(&a))
    }

    /// Machines affichées : filtre (nom, adresse, OS, tags), hors ligne masquées sauf choix.
    pub fn shown(&self) -> Vec<&Machine> {
        let Some(net) = &self.net else {
            return Vec::new();
        };
        let needle = self.filter.trim().to_lowercase();
        net.machines
            .iter()
            .filter(|m| self.show_offline || m.online || m.id == net.self_id)
            .filter(|m| {
                needle.is_empty()
                    || [&m.name, &m.dns_name, &m.os]
                        .iter()
                        .any(|f| f.to_lowercase().contains(&needle))
                    || m.tags.iter().any(|t| t.to_lowercase().contains(&needle))
                    || m.ips.iter().any(|ip| ip.contains(&needle))
            })
            .collect()
    }

    /// Machines à proposer parmi `machines` : ni celle-ci, ni celles déjà présentes.
    fn proposal(&self, machines: &[&Machine]) -> Vec<ProposedHost> {
        let self_id = self.net.as_ref().map(|n| n.self_id.as_str()).unwrap_or("");
        machines
            .iter()
            .filter(|m| m.id != self_id && !self.is_known(m))
            .filter_map(|m| {
                Some(ProposedHost {
                    key: m.id.clone(),
                    name: m.name.clone(),
                    address: address(m)?,
                    port: 22,
                    tags: m.tags.clone(),
                })
            })
            .collect()
    }

    fn propose(&mut self, hosts: Vec<ProposedHost>) -> Vec<Request> {
        if hosts.is_empty() {
            self.notice = Some((
                self.tr("Rien à ajouter.", "Nothing to add.").into(),
                Tone::Neutral,
            ));
            return Vec::new();
        }
        if !self.has(Permission::HostsPropose) {
            return Vec::new();
        }
        vec![Request::ProposeHosts { hosts }]
    }

    fn online(&self) -> usize {
        self.net
            .as_ref()
            .map_or(0, |n| n.machines.iter().filter(|m| m.online).count())
    }

    /// Pastille de la barre latérale : machines en ligne, ou l'état.
    pub fn badge(&self) -> Badge {
        let (text, tone) = match (&self.net, &self.error) {
            (_, Some(error)) if error == "not_installed" => {
                (self.tr("absent", "missing").to_owned(), Tone::Error)
            }
            (_, Some(_)) => (self.tr("erreur", "error").to_owned(), Tone::Error),
            (Some(net), None) if net.state != "Running" => {
                (self.tr("arrêté", "stopped").to_owned(), Tone::Warning)
            }
            (Some(_), None) => (
                format!("{} {}", self.online(), self.tr("en ligne", "online")),
                Tone::Success,
            ),
            (None, None) => (String::new(), Tone::Neutral),
        };
        Badge { text, tone }
    }

    fn error_text(&self, error: &str) -> String {
        if error == "not_installed" {
            return self
                .tr(
                    "Tailscale n’est pas installé sur cet ordinateur (commande « tailscale » introuvable). Installez-le depuis tailscale.com, puis Actualiser.",
                    "Tailscale is not installed on this computer (no “tailscale” command). Install it from tailscale.com, then Refresh.",
                )
                .into();
        }
        if error == "timeout" {
            return self
                .tr(
                    "Tailscale n’a pas répondu à temps.",
                    "Tailscale did not answer in time.",
                )
                .into();
        }
        if let Some(detail) = error.strip_prefix("failed: ") {
            return format!(
                "{} {detail}",
                self.tr(
                    "Tailscale ne répond pas (le service est-il lancé ?) :",
                    "Tailscale does not answer (is the service running?):"
                )
            );
        }
        self.tr(
            "Réponse de Tailscale illisible.",
            "Unreadable answer from Tailscale.",
        )
        .into()
    }

    fn header(&self) -> View {
        let mut items = vec![title("Tailscale")];
        if let Some(net) = &self.net {
            let (label, tone) = if net.state == "Running" {
                (
                    format!("{} {}", self.online(), self.tr("en ligne", "online")),
                    Tone::Success,
                )
            } else {
                (net.state.clone(), Tone::Warning)
            };
            items.push(View::Badge { text: label, tone });
            if !net.magic_dns_suffix.is_empty() {
                items.push(muted(net.magic_dns_suffix.clone()));
            }
        }
        items.push(View::Space);
        items.push(button(
            "refresh",
            self.tr("Actualiser", "Refresh"),
            ButtonStyle::Secondary,
        ));
        row(items)
    }

    fn page(&self) -> View {
        let mut children = vec![self.header()];
        if !self.has(Permission::TailscaleRead) {
            children.push(muted(self.tr(
                "Permission « tailscale.read » non accordée : rien à afficher.",
                "Permission “tailscale.read” not granted: nothing to show.",
            )));
            return column(children);
        }
        if let Some(error) = &self.error {
            children.push(card(vec![text(self.error_text(error), TextStyle::Error)]));
            return column(children);
        }
        let Some(net) = &self.net else {
            children.push(muted(self.tr("Lecture de l’état…", "Reading the status…")));
            return column(children);
        };
        if net.state != "Running" {
            children.push(card(vec![text(
                format!(
                    "{} « {} ». {}",
                    self.tr(
                        "Tailscale n’est pas connecté : état",
                        "Tailscale is not connected: state"
                    ),
                    net.state,
                    self.tr(
                        "Connectez-le (« tailscale up » ou l’application), puis Actualiser.",
                        "Connect it (“tailscale up” or the app), then Refresh."
                    )
                ),
                TextStyle::Warning,
            )]));
        }
        let shown = self.shown();
        let to_add = self.proposal(&shown).len();
        children.push(row(vec![
            View::Input {
                id: "filter".into(),
                value: self.filter.clone(),
                placeholder: self
                    .tr(
                        "Filtrer : nom, adresse, OS, tag",
                        "Filter: name, address, OS, tag",
                    )
                    .into(),
            },
            View::Toggle {
                id: "offline".into(),
                label: self.tr("Hors ligne aussi", "Offline too").into(),
                value: self.show_offline,
            },
            View::Button {
                id: "add".into(),
                label: format!(
                    "{} ({to_add})",
                    self.tr("Ajouter à SSHRUST", "Add to SSHRUST")
                ),
                style: ButtonStyle::Primary,
                enabled: to_add > 0 && self.has(Permission::HostsPropose),
            },
        ]));
        if let Some((notice, tone)) = &self.notice {
            let style = match tone {
                Tone::Success => TextStyle::Success,
                Tone::Warning | Tone::Error => TextStyle::Warning,
                Tone::Neutral => TextStyle::Muted,
            };
            children.push(text(notice.clone(), style));
        }
        let yes = self.tr("oui", "yes");
        let rows = shown
            .iter()
            .map(|m| TableRow {
                id: m.id.clone(),
                cells: vec![
                    if m.id == net.self_id {
                        format!(
                            "{} ({})",
                            m.name,
                            self.tr("cet ordinateur", "this computer")
                        )
                    } else {
                        m.name.clone()
                    },
                    if m.online || m.id == net.self_id {
                        self.tr("en ligne", "online").into()
                    } else {
                        self.tr("hors ligne", "offline").into()
                    },
                    m.os.clone(),
                    address(m).unwrap_or_default(),
                    m.ips.first().cloned().unwrap_or_default(),
                    m.tags
                        .iter()
                        .map(|t| t.strip_prefix("tag:").unwrap_or(t))
                        .collect::<Vec<_>>()
                        .join(", "),
                    day(&m.last_seen).to_owned(),
                    if self.is_known(m) {
                        yes.into()
                    } else {
                        String::new()
                    },
                ],
            })
            .collect();
        children.push(table(
            "machines",
            &[
                self.tr("Nom", "Name"),
                self.tr("État", "Status"),
                self.tr("Système", "OS"),
                self.tr("Adresse", "Address"),
                "IP",
                "Tags",
                self.tr("Vue le", "Last seen"),
                "SSHRUST",
            ],
            rows,
        ));
        children.push(muted(self.tr(
            "Clic sur une ligne : proposer cette machine seule. Les hôtes vont dans le dossier « Tailscale » ; leur clé est confirmée à la première connexion.",
            "Click a row: propose that machine alone. Hosts go into the “Tailscale” folder; their key is confirmed at the first connection.",
        )));
        column(children)
    }

    fn on_ui(&mut self, event: UiEvent) -> Vec<Request> {
        match event {
            UiEvent::Click { id } if id == "refresh" => {
                self.notice = None;
                self.read()
            }
            UiEvent::Click { id } if id == "add" => {
                let hosts = self.proposal(&self.shown());
                self.propose(hosts)
            }
            UiEvent::Row { id, row } if id == "machines" => {
                let hosts = self
                    .net
                    .as_ref()
                    .and_then(|n| n.machines.iter().find(|m| m.id == row))
                    .map(|m| self.proposal(&[m]))
                    .unwrap_or_default();
                self.propose(hosts)
            }
            UiEvent::Input { id, value } if id == "filter" => {
                self.filter = value;
                Vec::new()
            }
            UiEvent::Toggle { id, value } if id == "offline" => {
                self.show_offline = value;
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

impl Plugin for TailscalePlugin {
    fn handle(&mut self, event: Event) -> Response {
        let requests = match event {
            Event::Init { lang, granted, .. } => {
                self.english = lang != "fr";
                self.granted = granted;
                // Lu tout de suite : la pastille de la barre latérale en dépend.
                self.read()
            }
            Event::Open { .. } => self.read(),
            Event::Ui(event) => self.on_ui(event),
            Event::TailscaleStatus { id, status, error } => {
                if self.waiting.as_deref() == Some(id.as_str()) {
                    self.waiting = None;
                    self.error = error;
                    if status.is_some() || self.error.is_some() {
                        self.net = status;
                    }
                }
                Vec::new()
            }
            Event::Hosts { hosts } => {
                self.known = hosts
                    .iter()
                    .map(|h: &HostInfo| h.address.to_ascii_lowercase())
                    .collect();
                Vec::new()
            }
            Event::HostsAdded {
                added,
                existing,
                cancelled,
            } => {
                self.notice = Some(if cancelled {
                    (self.tr("Ajout annulé.", "Cancelled.").into(), Tone::Neutral)
                } else {
                    (
                        format!(
                            "{} {}, {} {}.",
                            added.len(),
                            self.tr("ajouté(s)", "added"),
                            existing.len(),
                            self.tr("déjà présent(s)", "already there")
                        ),
                        Tone::Success,
                    )
                });
                if self.has(Permission::HostsRead) {
                    vec![Request::Hosts]
                } else {
                    Vec::new()
                }
            }
            Event::Refused { request, reason } => {
                self.notice = Some((format!("{request} : {reason}"), Tone::Warning));
                Vec::new()
            }
            _ => Vec::new(),
        };
        Response {
            view: Some(self.page()),
            requests,
            badge: Some(self.badge()),
        }
    }
}

sshrust_plugin_sdk::plugin!(TailscalePlugin);

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(id: &str, name: &str, online: bool, tags: &[&str]) -> Machine {
        Machine {
            id: id.into(),
            name: name.into(),
            dns_name: format!("{}.tail.ts.net", name.to_lowercase()),
            ips: vec![format!("100.64.0.{}", id.len())],
            os: "linux".into(),
            online,
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            last_seen: "2026-12-20T10:00:00Z".into(),
        }
    }

    fn net() -> Tailnet {
        Tailnet {
            state: "Running".into(),
            magic_dns_suffix: "tail.ts.net".into(),
            self_id: "n1".into(),
            machines: vec![
                machine("n1", "pi", true, &[]),
                machine("n2", "Web", true, &["tag:prod"]),
                machine("n3", "old", false, &[]),
            ],
        }
    }

    fn started(granted: Vec<Permission>) -> (TailscalePlugin, Response) {
        let mut plugin = TailscalePlugin::default();
        let response = plugin.handle(Event::Init {
            api: "0.4".into(),
            lang: "fr".into(),
            granted,
            docker_hosts: Vec::new(),
        });
        (plugin, response)
    }

    fn all() -> Vec<Permission> {
        vec![
            Permission::TailscaleRead,
            Permission::HostsPropose,
            Permission::HostsRead,
        ]
    }

    fn answer(
        plugin: &mut TailscalePlugin,
        status: Option<Tailnet>,
        error: Option<&str>,
    ) -> Response {
        let id = plugin.waiting.clone().expect("une lecture attendue");
        plugin.handle(Event::TailscaleStatus {
            id,
            status,
            error: error.map(str::to_owned),
        })
    }

    #[test]
    fn the_status_is_read_at_start_and_the_badge_counts_online_machines() {
        let (mut plugin, response) = started(all());
        assert!(matches!(
            &response.requests[..],
            [Request::TailscaleStatus { .. }, Request::Hosts]
        ));
        let response = answer(&mut plugin, Some(net()), None);
        assert_eq!(response.badge.unwrap().text, "2 en ligne");
        // Hors ligne masquée par défaut, visible sur demande.
        assert_eq!(plugin.shown().len(), 2);
        plugin.handle(Event::Ui(UiEvent::Toggle {
            id: "offline".into(),
            value: true,
        }));
        assert_eq!(plugin.shown().len(), 3);
        plugin.handle(Event::Ui(UiEvent::Input {
            id: "filter".into(),
            value: "PROD".into(),
        }));
        let names: Vec<_> = plugin.shown().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["Web"], "filtre sur les tags, sans casse");

        // Une réponse périmée est ignorée.
        plugin.handle(Event::TailscaleStatus {
            id: "s0".into(),
            status: None,
            error: Some("timeout".into()),
        });
        assert!(plugin.error.is_none());
    }

    #[test]
    fn errors_and_a_stopped_tailnet_are_explained() {
        let (mut plugin, _) = started(all());
        let response = answer(&mut plugin, None, Some("not_installed"));
        assert_eq!(response.badge.as_ref().unwrap().tone, Tone::Error);
        assert!(format!("{:?}", response.view).contains("pas installé"));
        plugin.handle(Event::Ui(UiEvent::Click {
            id: "refresh".into(),
        }));
        let stopped = Tailnet {
            state: "Stopped".into(),
            ..Tailnet::default()
        };
        let response = answer(&mut plugin, Some(stopped), None);
        assert_eq!(response.badge.unwrap().text, "arrêté");
        assert!(format!("{:?}", response.view).contains("tailscale up"));

        // Sans la permission : aucune demande.
        let (_, response) = started(vec![]);
        assert!(response.requests.is_empty());
    }

    #[test]
    fn adding_proposes_shown_machines_except_this_one_and_known_ones() {
        let (mut plugin, _) = started(all());
        answer(&mut plugin, Some(net()), None);
        plugin.handle(Event::Ui(UiEvent::Toggle {
            id: "offline".into(),
            value: true,
        }));
        plugin.handle(Event::Hosts {
            hosts: vec![HostInfo {
                id: 1,
                name: "old".into(),
                address: "OLD.tail.ts.net".into(),
                port: 22,
                user: "u".into(),
                folder: None,
                protocol: "ssh".into(),
            }],
        });
        let response = plugin.handle(Event::Ui(UiEvent::Click { id: "add".into() }));
        match &response.requests[..] {
            [Request::ProposeHosts { hosts }] => {
                let keys: Vec<_> = hosts.iter().map(|h| h.key.as_str()).collect();
                assert_eq!(keys, ["n2"], "ni cet ordinateur ni une adresse connue");
                assert_eq!(hosts[0].address, "web.tail.ts.net");
                assert_eq!(hosts[0].tags, ["tag:prod"]);
            }
            other => panic!("{other:?}"),
        }
        // Une ligne : cette machine seule ; une machine connue : rien.
        let response = plugin.handle(Event::Ui(UiEvent::Row {
            id: "machines".into(),
            row: "n3".into(),
        }));
        assert!(response.requests.is_empty());
        let response = plugin.handle(Event::HostsAdded {
            added: vec!["n2".into()],
            existing: vec![],
            cancelled: false,
        });
        assert!(matches!(&response.requests[..], [Request::Hosts]));
        assert!(format!("{:?}", response.view).contains("1 ajouté"));
    }
}
