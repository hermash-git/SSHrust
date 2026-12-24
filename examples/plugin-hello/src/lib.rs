//! Plugin d'exemple de SSHRUST (API 0.1) : un compteur gardé entre deux lancements
//! (permission `storage`), la liste des hôtes (permission `hosts.read`) et une note.
//!
//! Il traduit lui-même sa page avec la langue reçue au démarrage.

use sshrust_plugin_sdk::Plugin;
use sshrust_plugin_sdk::api::{
    ButtonStyle, Event, HostInfo, Permission, Request, Response, TableRow, TextStyle, Tone,
    UiEvent, View,
};
use sshrust_plugin_sdk::view::{button, card, column, muted, row, table, text, title};

/// Lignes du journal gardées.
const MAX_LOG: usize = 8;

#[derive(Default)]
pub struct Hello {
    english: bool,
    granted: Vec<Permission>,
    count: u64,
    note: String,
    draft: String,
    hosts: Option<Vec<HostInfo>>,
    log: Vec<String>,
}

impl Hello {
    fn tr<'a>(&self, fr: &'a str, en: &'a str) -> &'a str {
        if self.english { en } else { fr }
    }

    fn can(&self, permission: Permission) -> bool {
        self.granted.contains(&permission)
    }

    fn note(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > MAX_LOG {
            self.log.remove(0);
        }
    }

    fn page(&self) -> View {
        let mut counter = vec![
            title(self.tr("Compteur", "Counter")),
            text(self.count.to_string(), TextStyle::Mono),
            row(vec![
                button("plus", "+1", ButtonStyle::Primary),
                button(
                    "reset",
                    self.tr("Remettre à zéro", "Reset"),
                    ButtonStyle::Secondary,
                ),
            ]),
        ];
        if !self.can(Permission::Storage) {
            counter.push(text(
                self.tr(
                    "Sans la permission « stockage », le compteur repart de zéro à chaque lancement.",
                    "Without the “storage” permission, the counter starts from zero at each launch.",
                ),
                TextStyle::Warning,
            ));
        }

        let mut hosts = vec![row(vec![
            title(self.tr("Vos hôtes", "Your hosts")),
            button("hosts", self.tr("Charger", "Load"), ButtonStyle::Secondary),
        ])];
        match &self.hosts {
            Some(list) if list.is_empty() => hosts.push(muted(self.tr("Aucun hôte.", "No host."))),
            Some(list) => hosts.push(table(
                "hosts",
                &[
                    self.tr("Nom", "Name"),
                    self.tr("Adresse", "Address"),
                    self.tr("Utilisateur", "User"),
                    self.tr("Dossier", "Folder"),
                ],
                list.iter()
                    .map(|h| TableRow {
                        id: h.id.to_string(),
                        cells: vec![
                            h.name.clone(),
                            format!("{}:{}", h.address, h.port),
                            h.user.clone(),
                            h.folder.clone().unwrap_or_default(),
                        ],
                    })
                    .collect(),
            )),
            None => hosts.push(muted(self.tr(
                "Demande la permission « lire la liste des hôtes ». Aucun secret n’est jamais transmis.",
                "Needs the “read the host list” permission. No secret is ever sent.",
            ))),
        }

        let note = vec![
            title(self.tr("Note", "Note")),
            View::Input {
                id: "note".into(),
                value: self.draft.clone(),
                placeholder: self.tr("Écrire puis Entrée…", "Type then Enter…").into(),
            },
            if self.note.is_empty() {
                muted(self.tr("Aucune note enregistrée.", "No note saved."))
            } else {
                text(self.note.clone(), TextStyle::Body)
            },
        ];

        column(vec![
            row(vec![
                title(self.tr("Bonjour !", "Hello!")),
                View::Badge {
                    text: self.tr("exemple", "example").into(),
                    tone: Tone::Neutral,
                },
            ]),
            muted(self.tr(
                "Cette page est décrite par le plugin et dessinée par SSHRUST.",
                "This page is described by the plugin and drawn by SSHRUST.",
            )),
            card(counter),
            card(hosts),
            card(note),
            View::Log {
                lines: self.log.clone(),
            },
        ])
    }

    fn save(&self, key: &str, value: String) -> Option<Request> {
        self.can(Permission::Storage).then(|| Request::StorageSet {
            key: key.into(),
            value: Some(value),
        })
    }
}

impl Plugin for Hello {
    fn handle(&mut self, event: Event) -> Response {
        let mut requests = Vec::new();
        match event {
            Event::Init { lang, granted, .. } => {
                self.english = lang == "en";
                self.granted = granted;
                if self.can(Permission::Storage) {
                    for key in ["count", "note"] {
                        requests.push(Request::StorageGet { key: key.into() });
                    }
                }
                self.note(self.tr("démarré", "started").into());
            }
            Event::Open { section } => {
                let line = if self.english {
                    format!("opened \u{201c}{section}\u{201d}")
                } else {
                    format!("ouvert « {section} »")
                };
                self.note(line)
            }
            Event::Ui(UiEvent::Click { id }) => match id.as_str() {
                "plus" => {
                    self.count += 1;
                    requests.extend(self.save("count", self.count.to_string()));
                }
                "reset" => {
                    self.count = 0;
                    requests.extend(self.save("count", "0".into()));
                }
                // Demandée même sans la permission : SSHRUST la refuse et le dit.
                "hosts" => requests.push(Request::Hosts),
                _ => {}
            },
            Event::Ui(UiEvent::Input { id, value }) if id == "note" => {
                self.draft = value;
                // Rien à redessiner : SSHRUST garde le texte tapé.
                return Response::default();
            }
            Event::Ui(UiEvent::Submit { id }) if id == "note" => {
                self.note = std::mem::take(&mut self.draft);
                requests.extend(self.save("note", self.note.clone()));
            }
            Event::Ui(UiEvent::Row { row, .. }) => {
                let name = self
                    .hosts
                    .iter()
                    .flatten()
                    .find(|h| h.id.to_string() == row)
                    .map_or(row.clone(), |h| h.name.clone());
                self.note(format!("{} {name}", self.tr("choisi :", "picked:")));
            }
            Event::Ui(_) => {}
            Event::Hosts { hosts } => {
                self.note(format!(
                    "{} {}",
                    hosts.len(),
                    self.tr("hôte(s) reçu(s)", "host(s) received")
                ));
                self.hosts = Some(hosts);
            }
            Event::Stored { key, value } => match (key.as_str(), value) {
                ("count", Some(value)) => self.count = value.parse().unwrap_or(0),
                ("note", Some(value)) => self.note = value,
                _ => {}
            },
            Event::Refused { request, reason } => {
                let line = if self.english {
                    format!("refused: {request}: {reason}")
                } else {
                    format!("refusé : {request} : {reason}")
                };
                self.note(line);
            }
            // Événements des versions suivantes de l’API (Docker…) : ignorés.
            _ => {}
        }
        Response {
            view: Some(self.page()),
            requests,
            ..Default::default()
        }
    }
}

sshrust_plugin_sdk::plugin!(Hello);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counter_asks_to_be_saved_only_with_the_permission() {
        let mut plugin = Hello::default();
        let init = |granted| Event::Init {
            api: "0.1".into(),
            lang: "fr".into(),
            granted,
            docker_hosts: Vec::new(),
        };
        let response = plugin.handle(init(vec![]));
        assert!(response.requests.is_empty());
        let click = Event::Ui(UiEvent::Click { id: "plus".into() });
        assert!(plugin.handle(click.clone()).requests.is_empty());
        assert_eq!(plugin.count, 1);

        let mut plugin = Hello::default();
        assert_eq!(
            plugin
                .handle(init(vec![Permission::Storage]))
                .requests
                .len(),
            2
        );
        assert_eq!(
            plugin.handle(click).requests,
            vec![Request::StorageSet {
                key: "count".into(),
                value: Some("1".into())
            }]
        );
    }
}
