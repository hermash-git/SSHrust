//! Page Tunnels (cadre 228 de la maquette, sans le SOCKS -D hors périmètre) : tunnels
//! enregistrés par hôte, interrupteur marche / arrêt, état, débit, aperçu et formulaire.
//!
//! Chaque hôte qui a un tunnel en marche a UNE connexion dédiée ([`crate::tunnel_session`]),
//! ouverte par le parcours de connexion habituel (clé d'hôte vérifiée, secret du trousseau ou
//! invite) et fermée quand son dernier tunnel s'arrête.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::time::Instant;

use iced::widget::{
    Space, checkbox, column, container, mouse_area, opaque, pick_list, row, scrollable, stack, text,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Task};
use sshrust_core::{Host, TunnelKind, TunnelSpec, Zeroizing};
use tokio::sync::mpsc::UnboundedSender;

use crate::app::{App, Message};
use crate::session::{Connection, SecretSlot};
use crate::tunnel_session::{Counters, TunnelCommand, TunnelEvent, TunnelIndex};
use crate::ui::{self, Status};

/// Un tunnel : hôte et rang dans sa liste.
pub type TunnelKey = (u64, TunnelIndex);

/// Messages de la page Tunnels.
#[derive(Debug, Clone)]
pub enum TunnelMsg {
    Toggle(TunnelKey, bool),
    Select(TunnelKey),
    New,
    Edit(TunnelKey),
    Duplicate(TunnelKey),
    Delete(TunnelKey),
    Form(FormMsg),
    Event((u64, TunnelEvent)),
}

#[derive(Debug, Clone)]
pub enum FormMsg {
    Host(HostChoice),
    Name(String),
    Kind(TunnelKind),
    Exposed(bool),
    BindPort(String),
    DestHost(String),
    DestPort(String),
    Save,
    Cancel,
}

/// Hôte proposé dans la liste du formulaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostChoice {
    pub id: u64,
    pub name: String,
}

impl fmt::Display for HostChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// État d'un tunnel démarré (ou en cours de démarrage).
#[derive(Debug, Clone)]
pub enum RunState {
    Starting,
    Running { since: Instant, bound: SocketAddr },
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct Run {
    pub state: RunState,
    pub counters: Counters,
    /// Débit en octets par seconde (envoyé, reçu), calculé entre deux relevés.
    pub rate: (u64, u64),
    /// Dernière erreur d'une connexion à travers le tunnel (le tunnel reste en marche).
    pub last_error: Option<String>,
    measured: Option<Instant>,
}

impl Run {
    pub(crate) fn new(state: RunState) -> Self {
        Self {
            state,
            counters: Counters::default(),
            rate: (0, 0),
            last_error: None,
            measured: None,
        }
    }
}

/// Connexion des tunnels d'un hôte.
pub struct Link {
    /// `None` tant que le parcours de connexion (clé d'hôte, secret) n'est pas terminé.
    pub session: Option<(Connection, SecretSlot)>,
    commands: Option<UnboundedSender<TunnelCommand>>,
    /// Tunnels à démarrer dès que la connexion est prête.
    pending: Vec<TunnelIndex>,
}

/// Formulaire d'ajout ou de modification.
#[derive(Debug, Clone)]
pub struct TunnelForm {
    /// Tunnel modifié (`None` = nouveau).
    pub editing: Option<TunnelKey>,
    pub host: Option<HostChoice>,
    pub name: String,
    pub kind: TunnelKind,
    /// Écoute sur toutes les interfaces (`0.0.0.0`) : choix explicite, signalé.
    pub exposed: bool,
    /// Adresse d'écoute du tunnel modifié (vide = nouveau) : gardée tant que la case
    /// « réseau » ne change pas, pour ne jamais élargir en silence une adresse choisie à la
    /// main dans `hosts.toml` (ex. `192.168.1.10` → `0.0.0.0`).
    pub bind_address: String,
    pub bind_port: String,
    pub dest_host: String,
    pub dest_port: String,
    pub error: Option<String>,
}

impl TunnelForm {
    fn new(host: Option<HostChoice>) -> Self {
        Self {
            editing: None,
            host,
            name: String::new(),
            kind: TunnelKind::Local,
            exposed: false,
            bind_address: String::new(),
            bind_port: String::new(),
            dest_host: "localhost".into(),
            dest_port: String::new(),
            error: None,
        }
    }

    fn from_spec(key: Option<TunnelKey>, host: HostChoice, spec: &TunnelSpec) -> Self {
        Self {
            editing: key,
            host: Some(host),
            name: spec.name.clone(),
            kind: spec.kind,
            exposed: spec.is_exposed(),
            bind_address: spec.bind_address.trim().to_owned(),
            bind_port: spec.bind_port.to_string(),
            dest_host: spec.dest_host.clone(),
            dest_port: spec.dest_port.to_string(),
            error: None,
        }
    }

    /// Tunnel prêt à enregistrer, ou message d'erreur lisible.
    pub fn to_spec(&self) -> Result<(u64, TunnelSpec), String> {
        let host = self.host.as_ref().ok_or("choisissez un hôte")?;
        let port = |value: &str, what: &str, zero_ok: bool| {
            value
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|p| zero_ok || *p != 0)
                .ok_or(format!(
                    "{what} : nombre entre {} et 65535",
                    u8::from(!zero_ok)
                ))
        };
        let spec = TunnelSpec {
            name: self.name.trim().to_owned(),
            kind: self.kind,
            bind_address: self.listen_address(),
            bind_port: port(&self.bind_port, "port d'écoute", true)?,
            dest_host: self.dest_host.trim().to_owned(),
            dest_port: port(&self.dest_port, "port de destination", false)?,
        };
        spec.validate().map_err(|e| e.to_string())?;
        Ok((host.id, spec))
    }

    /// Adresse d'écoute : celle d'origine si elle correspond encore à la case « réseau »,
    /// sinon `0.0.0.0` (case cochée) ou `127.0.0.1`.
    pub fn listen_address(&self) -> String {
        let original = TunnelSpec {
            bind_address: self.bind_address.clone(),
            ..TunnelSpec::new(self.kind, 0, "localhost", 1)
        };
        if !self.bind_address.is_empty() && original.is_exposed() == self.exposed {
            self.bind_address.clone()
        } else if self.exposed {
            "0.0.0.0".into()
        } else {
            "127.0.0.1".into()
        }
    }
}

/// État de la page Tunnels.
#[derive(Default)]
pub struct TunnelsState {
    pub links: HashMap<u64, Link>,
    pub runs: HashMap<TunnelKey, Run>,
    pub selected: Option<TunnelKey>,
    pub form: Option<TunnelForm>,
}

impl TunnelsState {
    /// Le tunnel est en marche ou en train de démarrer (interrupteur sur « marche »).
    pub fn is_on(&self, key: TunnelKey) -> bool {
        matches!(
            self.runs.get(&key).map(|r| &r.state),
            Some(RunState::Starting | RunState::Running { .. })
        )
    }

    fn host_busy(&self, host_id: u64) -> bool {
        self.runs
            .keys()
            .any(|(h, i)| *h == host_id && self.is_on((*h, *i)))
    }
}

/// Débit lisible : `12 Ko/s`.
pub fn format_rate(bytes_per_sec: u64) -> String {
    format!("{}/s", crate::sftp_tab::human_size(bytes_per_sec))
}

impl App {
    /// Tunnels enregistrés : (clé, hôte, réglage), dans l'ordre des hôtes.
    fn tunnel_list(&self) -> Vec<(TunnelKey, &Host, &TunnelSpec)> {
        let Ok(store) = &self.store else {
            return Vec::new();
        };
        store
            .hosts()
            .iter()
            .flat_map(|host| {
                host.tunnels
                    .iter()
                    .enumerate()
                    .map(move |(i, spec)| ((host.id, i), host, spec))
            })
            .collect()
    }

    fn tunnel_spec(&self, (host_id, index): TunnelKey) -> Option<TunnelSpec> {
        self.host(host_id)?.tunnels.get(index).cloned()
    }

    /// Le parcours de connexion d'un hôte s'est arrêté sans aboutir (clé refusée, invite
    /// annulée, erreur) : rien n'est plus en cours pour ses tunnels.
    pub(crate) fn tunnel_link_stalled(&self, host_id: u64) -> bool {
        self.tunnels
            .links
            .get(&host_id)
            .is_some_and(|link| link.session.is_none())
            && !self.probing.contains(&host_id)
            && self.modal.is_none()
    }

    pub(crate) fn tunnels_update(&mut self, message: TunnelMsg) -> Task<Message> {
        match message {
            TunnelMsg::Toggle(key, on) => return self.toggle_tunnel(key, on),
            TunnelMsg::Select(key) => self.tunnels.selected = Some(key),
            TunnelMsg::New => {
                let host = self.tunnel_hosts().into_iter().next();
                self.tunnels.form = Some(TunnelForm::new(host));
            }
            TunnelMsg::Edit(key) | TunnelMsg::Duplicate(key) => {
                let editing = matches!(message, TunnelMsg::Edit(_)).then_some(key);
                if editing.is_some() && self.tunnels.is_on(key) {
                    return Task::none();
                }
                if let (Some(spec), Some(host)) = (self.tunnel_spec(key), self.host(key.0)) {
                    let choice = HostChoice {
                        id: host.id,
                        name: host.name.clone(),
                    };
                    let mut form = TunnelForm::from_spec(editing, choice, &spec);
                    if editing.is_none() {
                        form.name = format!("{} (copie)", spec.title());
                    }
                    self.tunnels.form = Some(form);
                }
            }
            TunnelMsg::Delete(key) => self.delete_tunnel(key),
            TunnelMsg::Form(message) => self.tunnel_form_update(message),
            TunnelMsg::Event((host_id, event)) => self.on_tunnel_event(host_id, event),
        }
        Task::none()
    }

    fn tunnel_hosts(&self) -> Vec<HostChoice> {
        self.store
            .as_ref()
            .map(|store| {
                store
                    .hosts()
                    .iter()
                    .map(|h| HostChoice {
                        id: h.id,
                        name: h.name.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn toggle_tunnel(&mut self, key: TunnelKey, on: bool) -> Task<Message> {
        let host_id = key.0;
        if !on {
            self.tunnels.runs.remove(&key);
            let link = self.tunnels.links.get_mut(&host_id);
            if let Some(link) = link {
                link.pending.retain(|i| *i != key.1);
                if let Some(commands) = &link.commands {
                    let _ = commands.send(TunnelCommand::Stop(key.1));
                }
            }
            self.close_idle_tunnel_link(host_id);
            return Task::none();
        }
        let Some(spec) = self.tunnel_spec(key) else {
            return Task::none();
        };
        if self.tunnels.is_on(key) {
            return Task::none();
        }
        // Parcours précédent abandonné : on repart de zéro.
        if self.tunnel_link_stalled(host_id) {
            self.tunnels.links.remove(&host_id);
        }
        self.tunnels.selected = Some(key);
        self.tunnels.runs.insert(key, Run::new(RunState::Starting));
        match self.tunnels.links.get_mut(&host_id) {
            Some(link) => {
                match &link.commands {
                    Some(commands) => {
                        let _ = commands.send(TunnelCommand::Start(key.1, spec));
                    }
                    None => link.pending.push(key.1),
                }
                Task::none()
            }
            None => {
                self.tunnels.links.insert(
                    host_id,
                    Link {
                        session: None,
                        commands: None,
                        pending: vec![key.1],
                    },
                );
                self.connect_for_tunnels(host_id)
            }
        }
    }

    /// Fin du parcours de connexion pour les tunnels : la connexion dédiée démarre
    /// (abonnement `tunnel_session`).
    pub(crate) fn open_tunnel_link(&mut self, host: &Host, secret: Option<Zeroizing<String>>) {
        let Some(paths) = &self.paths else {
            return;
        };
        let connection = Connection {
            host_id: host.id,
            target: host.target(sshrust_core::HostKeyPolicy::KnownHosts(paths.known_hosts())),
            auth: host.auth.clone(),
        };
        self.notice = None;
        let link = self.tunnels.links.entry(host.id).or_insert(Link {
            session: None,
            commands: None,
            pending: Vec::new(),
        });
        link.session = Some((connection, SecretSlot::new(secret)));
    }

    /// Plus aucun tunnel en marche pour cet hôte : sa connexion dédiée est fermée (l'abandon
    /// de l'abonnement libère la session).
    fn close_idle_tunnel_link(&mut self, host_id: u64) {
        if !self.tunnels.host_busy(host_id) {
            self.tunnels.links.remove(&host_id);
        }
    }

    fn on_tunnel_event(&mut self, host_id: u64, event: TunnelEvent) {
        match event {
            TunnelEvent::Ready(commands) => {
                let pending = match self.tunnels.links.get_mut(&host_id) {
                    Some(link) => {
                        link.commands = Some(commands.clone());
                        std::mem::take(&mut link.pending)
                    }
                    None => return,
                };
                for index in pending {
                    if let Some(spec) = self.tunnel_spec((host_id, index)) {
                        let _ = commands.send(TunnelCommand::Start(index, spec));
                    }
                }
            }
            TunnelEvent::Started(index, bound) => {
                if let Some(run) = self.tunnels.runs.get_mut(&(host_id, index)) {
                    run.state = RunState::Running {
                        since: Instant::now(),
                        bound,
                    };
                } else if let Some(Some(commands)) =
                    self.tunnels.links.get(&host_id).map(|l| l.commands.clone())
                {
                    // Arrêté pendant le démarrage.
                    let _ = commands.send(TunnelCommand::Stop(index));
                }
            }
            TunnelEvent::StartFailed(index, why) => {
                if let Some(run) = self.tunnels.runs.get_mut(&(host_id, index)) {
                    run.state = RunState::Failed(why);
                }
                self.close_idle_tunnel_link(host_id);
            }
            TunnelEvent::Stopped(_) => {}
            TunnelEvent::Stats(stats) => {
                let now = Instant::now();
                for (index, counters, last_error) in stats {
                    let Some(run) = self.tunnels.runs.get_mut(&(host_id, index)) else {
                        continue;
                    };
                    if let Some(at) = run.measured {
                        let secs = now.duration_since(at).as_secs_f64().max(0.1);
                        let per_sec =
                            |new: u64, old: u64| (new.saturating_sub(old) as f64 / secs) as u64;
                        run.rate = (
                            per_sec(counters.sent, run.counters.sent),
                            per_sec(counters.received, run.counters.received),
                        );
                    }
                    run.measured = Some(now);
                    run.counters = counters;
                    run.last_error = last_error;
                }
            }
            TunnelEvent::Failed { message, .. } => {
                // Connexion perdue ou refusée : tous les tunnels de l'hôte s'arrêtent, en
                // affichant pourquoi.
                self.tunnels.links.remove(&host_id);
                for ((h, _), run) in self.tunnels.runs.iter_mut() {
                    if *h == host_id && !matches!(run.state, RunState::Failed(_)) {
                        run.state = RunState::Failed(message.clone());
                    }
                }
            }
        }
    }

    fn delete_tunnel(&mut self, key: TunnelKey) {
        if self.tunnels.is_on(key) {
            return;
        }
        let (host_id, index) = key;
        let Some(mut host) = self.host(host_id).cloned() else {
            return;
        };
        if index >= host.tunnels.len() {
            return;
        }
        host.tunnels.remove(index);
        // Les tunnels suivants changent de rang : leurs états suivent.
        let runs: Vec<_> = self
            .tunnels
            .runs
            .drain()
            .filter_map(|((h, i), run)| match (h == host_id, i.cmp(&index)) {
                (true, std::cmp::Ordering::Equal) => None,
                (true, std::cmp::Ordering::Greater) => Some(((h, i - 1), run)),
                _ => Some(((h, i), run)),
            })
            .collect();
        self.tunnels.runs = runs.into_iter().collect();
        self.tunnels.selected = None;
        self.save_host(host);
    }

    /// Enregistre l'hôte modifié (liste de tunnels) ; erreur affichée en bandeau.
    fn save_host(&mut self, host: Host) {
        if let Ok(store) = &mut self.store {
            store.upsert(host);
            if let Err(e) = self.save_store() {
                self.error(e);
            }
        }
    }

    fn tunnel_form_update(&mut self, message: FormMsg) {
        let Some(form) = self.tunnels.form.as_mut() else {
            return;
        };
        form.error = None;
        match message {
            FormMsg::Host(host) => form.host = Some(host),
            FormMsg::Name(v) => form.name = v,
            FormMsg::Kind(kind) => form.kind = kind,
            FormMsg::Exposed(v) => form.exposed = v,
            FormMsg::BindPort(v) => form.bind_port = v,
            FormMsg::DestHost(v) => form.dest_host = v,
            FormMsg::DestPort(v) => form.dest_port = v,
            FormMsg::Cancel => self.tunnels.form = None,
            FormMsg::Save => {
                let form = form.clone();
                match form.to_spec() {
                    Err(why) => {
                        if let Some(f) = self.tunnels.form.as_mut() {
                            f.error = Some(why);
                        }
                    }
                    Ok((host_id, spec)) => self.save_tunnel(form.editing, host_id, spec),
                }
            }
        }
    }

    fn save_tunnel(&mut self, editing: Option<TunnelKey>, host_id: u64, spec: TunnelSpec) {
        // Un tunnel modifié change d'hôte : retiré de l'ancien, ajouté au nouveau.
        if let Some(old) = editing
            && old.0 != host_id
        {
            self.delete_tunnel(old);
        }
        let Some(mut host) = self.host(host_id).cloned() else {
            return;
        };
        let index = match editing.filter(|old| old.0 == host_id) {
            Some((_, i)) if i < host.tunnels.len() => {
                host.tunnels[i] = spec;
                i
            }
            _ => {
                host.tunnels.push(spec);
                host.tunnels.len() - 1
            }
        };
        self.save_host(host);
        self.tunnels.form = None;
        self.tunnels.selected = Some((host_id, index));
    }

    pub(crate) fn tunnels_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let can_add = !self.tunnel_hosts().is_empty();
        let header = row![
            column![
                text("Tunnels").size(t.text.h1).color(c.text),
                text(
                    "Redirections de ports locales (-L) et distantes (-R). Activez-les d'un \
                     clic ; elles écoutent sur 127.0.0.1 sauf choix contraire."
                )
                .size(t.text.md)
                .color(c.text_muted),
            ]
            .spacing(t.spacing.x(0.5))
            .width(Length::Fill),
            ui::primary_button(
                t,
                "+ Nouveau tunnel",
                can_add.then_some(Message::Tunnels(TunnelMsg::New))
            ),
        ]
        .align_y(Alignment::Center);

        let list = self.tunnel_list();
        let body: Element<'_, Message> = if list.is_empty() {
            ui::empty_state(
                t,
                "Aucun tunnel",
                if can_add {
                    "Un tunnel local (-L) rend un service du serveur accessible sur votre \
                     poste ; un tunnel distant (-R) fait l'inverse."
                } else {
                    "Ajoutez d'abord un hôte : chaque tunnel passe par un hôte enregistré."
                },
                ui::primary_button(
                    t,
                    "+ Nouveau tunnel",
                    can_add.then_some(Message::Tunnels(TunnelMsg::New)),
                ),
            )
        } else {
            let mut rows = column![].spacing(t.spacing.x(1.5));
            for (key, host, spec) in &list {
                rows = rows.push(self.tunnel_row(*key, host, spec));
            }
            let selected = self
                .tunnels
                .selected
                .and_then(|key| list.iter().find(|(k, _, _)| *k == key));
            if let Some((key, host, spec)) = selected {
                rows = rows.push(Space::new().height(t.spacing.x(1.0)));
                rows = rows.push(self.tunnel_detail(*key, host, spec));
            }
            scrollable(rows).height(Length::Fill).into()
        };

        let page = container(column![header, body].spacing(t.spacing.x(4.0)))
            .padding([t.spacing.x(4.0), t.spacing.x(4.0)])
            .width(Length::Fill)
            .height(Length::Fill);
        match &self.tunnels.form {
            Some(form) => self.tunnel_form_overlay(page.into(), form),
            None => page.into(),
        }
    }

    /// État affiché d'un tunnel : pastille, texte, couleur.
    fn tunnel_status(&self, key: TunnelKey) -> (Status, String) {
        match self.tunnels.runs.get(&key).map(|r| &r.state) {
            Some(RunState::Starting) if self.tunnel_link_stalled(key.0) => {
                (Status::Idle, "Arrêté".into())
            }
            Some(RunState::Starting) => (Status::Pending, "Démarrage…".into()),
            Some(RunState::Running { since, .. }) => (
                Status::Ok,
                format!("Actif · {}", crate::app::format_duration(since.elapsed())),
            ),
            Some(RunState::Failed(why)) => (Status::Error, why.clone()),
            None => (Status::Idle, "Arrêté".into()),
        }
    }

    fn tunnel_row<'a>(
        &'a self,
        key: TunnelKey,
        host: &'a Host,
        spec: &'a TunnelSpec,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let on = self.tunnels.is_on(key) && !self.tunnel_link_stalled(key.0);
        let (status, label) = self.tunnel_status(key);
        let failed = status == Status::Error;
        let selected = self.tunnels.selected == Some(key);
        let (kind_label, kind_fg, kind_bg) = match spec.kind {
            TunnelKind::Local => ("Local  -L", c.accent, c.accent_tint),
            TunnelKind::Remote => ("Distant  -R", c.warning, c.warning_tint),
        };
        let mut route = row![
            text(spec.route())
                .size(t.text.sm)
                .font(crate::fonts::MONO)
                .color(c.text_muted)
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center);
        if spec.is_exposed() {
            route = route.push(ui::pill(
                t,
                text("réseau").size(t.text.xs).color(c.error),
                c.error_tint,
            ));
        }
        let content = row![
            ui::switch(t, on, move |v| Message::Tunnels(TunnelMsg::Toggle(key, v))),
            column![text(spec.title()).size(t.text.base).color(c.text), route]
                .spacing(t.spacing.x(0.5))
                .width(Length::FillPortion(4)),
            container(ui::pill(
                t,
                text(kind_label).size(t.text.sm).color(kind_fg),
                kind_bg
            ))
            .width(Length::FillPortion(2)),
            text(format!("via {}", host.name))
                .size(t.text.md)
                .color(c.text_muted)
                .width(Length::FillPortion(2)),
            row![
                ui::status_dot(t, status),
                text(label).size(t.text.md).color(match status {
                    Status::Ok => c.success,
                    Status::Error => c.error,
                    Status::Pending => c.warning,
                    Status::Idle => c.text_subtle,
                })
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center)
            .width(Length::FillPortion(3)),
        ]
        .spacing(t.spacing.x(3.0))
        .align_y(Alignment::Center);
        let radius = t.radius.lg;
        let border = if failed {
            c.error
        } else if selected {
            c.primary
        } else {
            c.border
        };
        mouse_area(
            container(content)
                .padding([t.spacing.x(2.0), t.spacing.x(3.0)])
                .width(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(c.surface)),
                    border: Border {
                        color: border,
                        width: 1.0,
                        radius: radius.into(),
                    },
                    ..container::Style::default()
                }),
        )
        .on_press(Message::Tunnels(TunnelMsg::Select(key)))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
    }

    /// Aperçu du tunnel choisi : actions, schéma, explication et trafic.
    fn tunnel_detail<'a>(
        &'a self,
        key: TunnelKey,
        host: &'a Host,
        spec: &'a TunnelSpec,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let on = self.tunnels.is_on(key);
        let msg = |m: TunnelMsg| Message::Tunnels(m);
        let actions = row![
            ui::link_button(t, "Modifier", (!on).then(|| msg(TunnelMsg::Edit(key)))),
            ui::caption(t, "·"),
            ui::link_button(t, "Dupliquer", Some(msg(TunnelMsg::Duplicate(key)))),
            ui::caption(t, "·"),
            ui::link_button(t, "Supprimer", (!on).then(|| msg(TunnelMsg::Delete(key)))),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center);
        let header = row![
            text(format!("Aperçu · {}", spec.title()))
                .size(t.text.base)
                .color(c.text)
                .width(Length::Fill),
            actions,
        ]
        .align_y(Alignment::Center);

        let bind = format!("{}:{}", spec.bind_address, spec.bind_port);
        let dest = format!("{}:{}", spec.dest_host, spec.dest_port);
        let server = format!("serveur SSH · {}", host.address);
        let (first, middle, last, link1, link2) = match spec.kind {
            TunnelKind::Local => (
                ("Votre ordinateur".to_owned(), bind.clone()),
                (host.name.clone(), server),
                (spec.dest_host.clone(), dest.clone()),
                "tunnel SSH chiffré",
                "réseau du serveur",
            ),
            TunnelKind::Remote => (
                (host.name.clone(), format!("écoute {bind}")),
                ("Votre ordinateur".to_owned(), "client SSHRUST".to_owned()),
                (spec.dest_host.clone(), dest.clone()),
                "tunnel SSH chiffré",
                "réseau de ce poste",
            ),
        };
        let radius = t.radius.lg;
        let node = move |(title, detail): (String, String), highlight: bool| {
            container(
                column![
                    text(title).size(t.text.base).color(c.text),
                    text(detail).size(t.text.sm).color(if highlight {
                        c.primary
                    } else {
                        c.text_muted
                    }),
                ]
                .spacing(t.spacing.x(1.0)),
            )
            .padding([t.spacing.x(2.5), t.spacing.x(3.0)])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(Background::Color(c.background)),
                border: Border {
                    color: if highlight { c.primary } else { c.border },
                    width: 1.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            })
        };
        let wire = move |label: &'static str, strong: bool| {
            column![
                container(Space::new())
                    .height(2)
                    .width(Length::Fill)
                    .style(move |_| ui::surface(
                        if strong { c.primary } else { c.border_strong },
                        None
                    )),
                text(label).size(t.text.xs).color(c.text_muted),
            ]
            .spacing(t.spacing.x(1.0))
            .align_x(Alignment::Center)
            .width(Length::FillPortion(2))
        };
        let diagram = row![
            container(node(first, spec.kind == TunnelKind::Local)).width(Length::FillPortion(3)),
            wire(link1, true),
            container(node(middle, false)).width(Length::FillPortion(3)),
            wire(link2, false),
            container(node(last, spec.kind == TunnelKind::Remote)).width(Length::FillPortion(3)),
        ]
        .align_y(Alignment::Center);

        let explanation = match spec.kind {
            TunnelKind::Local => format!(
                "Toute connexion vers {bind} sur ce poste est transmise à {dest} en passant par {}.",
                host.name
            ),
            TunnelKind::Remote => format!(
                "Toute connexion vers {bind} sur {} revient vers {dest}, vu depuis ce poste.",
                host.name
            ),
        };
        let mut info = column![text(explanation).size(t.text.md).color(c.text_muted)]
            .spacing(t.spacing.x(1.0));
        if let Some(run) = self.tunnels.runs.get(&key) {
            if let RunState::Running { bound, .. } = &run.state {
                let n = run.counters.active;
                info = info.push(
                    text(format!(
                        "Écoute effective {bound} · trafic ↑ {} ↓ {} · {n} connexion{} ouverte{} \
                         · {} au total",
                        format_rate(run.rate.0),
                        format_rate(run.rate.1),
                        if n > 1 { "s" } else { "" },
                        if n > 1 { "s" } else { "" },
                        run.counters.total,
                    ))
                    .size(t.text.md)
                    .color(c.text),
                );
            }
            if let Some(why) = &run.last_error {
                info = info.push(
                    text(format!("Dernière connexion en échec : {why}"))
                        .size(t.text.sm)
                        .color(c.warning),
                );
            }
        }
        if spec.is_exposed() {
            info = info.push(
                text(format!(
                    "Attention : écoute sur {} — d'autres machines du réseau peuvent utiliser ce \
                     tunnel.",
                    spec.bind_address
                ))
                .size(t.text.sm)
                .color(c.error),
            );
        }
        if on {
            info = info.push(ui::caption(
                t,
                "Arrêtez le tunnel pour le modifier ou le supprimer.",
            ));
        }
        container(column![header, diagram, info].spacing(t.spacing.x(3.0)))
            .padding(t.spacing.x(3.0))
            .width(Length::Fill)
            .style(move |_| ui::card(t))
            .into()
    }

    fn tunnel_form_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
        form: &'a TunnelForm,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let f = |m: FormMsg| Message::Tunnels(TunnelMsg::Form(m));
        let label = |s: &'static str| text(s).size(t.text.sm).color(c.text_muted);
        let hosts = self.tunnel_hosts();
        let picker = pick_list(hosts, form.host.clone(), move |h| f(FormMsg::Host(h)))
            .placeholder("Choisir un hôte")
            .text_size(t.text.base)
            .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
            .width(Length::Fill)
            .style(move |_, status| pick_list::Style {
                text_color: c.text,
                placeholder_color: c.text_subtle,
                handle_color: c.text_muted,
                background: Background::Color(c.background),
                border: Border {
                    color: match status {
                        pick_list::Status::Opened { .. } => c.primary,
                        pick_list::Status::Hovered => c.border_strong,
                        pick_list::Status::Active => c.border,
                    },
                    width: 1.0,
                    radius: t.radius.md.into(),
                },
            });
        let (listen_label, dest_label) = match form.kind {
            TunnelKind::Local => (
                "Port d'écoute sur ce poste",
                "Destination (vue depuis le serveur)",
            ),
            TunnelKind::Remote => (
                "Port d'écoute sur le serveur",
                "Destination (vue depuis ce poste)",
            ),
        };
        let field = |placeholder: &str, value: &str, on: fn(String) -> FormMsg| {
            ui::text_field(t, placeholder, value, false, move |v| f(on(v)))
        };
        let mut content = column![
            text(if form.editing.is_some() {
                "Modifier le tunnel"
            } else {
                "Nouveau tunnel"
            })
            .size(t.text.h3)
            .color(c.text),
            column![label("Hôte (serveur SSH)"), picker].spacing(t.spacing.x(0.75)),
            column![
                label("Nom (facultatif)"),
                field("Base de données", &form.name, FormMsg::Name)
            ]
            .spacing(t.spacing.x(0.75)),
            ui::segmented(
                t,
                &[
                    (TunnelKind::Local, "Local  -L"),
                    (TunnelKind::Remote, "Distant  -R"),
                ],
                form.kind,
                move |k| f(FormMsg::Kind(k)),
            ),
            row![
                column![
                    label(listen_label),
                    field("8080 (0 = automatique)", &form.bind_port, FormMsg::BindPort)
                ]
                .spacing(t.spacing.x(0.75))
                .width(Length::FillPortion(2)),
            ],
            column![
                label(dest_label),
                row![
                    container(field("localhost", &form.dest_host, FormMsg::DestHost))
                        .width(Length::FillPortion(3)),
                    container(field("5432", &form.dest_port, FormMsg::DestPort))
                        .width(Length::FillPortion(1)),
                ]
                .spacing(t.spacing.x(1.0)),
            ]
            .spacing(t.spacing.x(0.75)),
            checkbox(form.exposed)
                .label(if form.exposed {
                    format!(
                        "Accessible depuis le réseau (écoute sur {})",
                        form.listen_address()
                    )
                } else {
                    "Accessible depuis le réseau (écoute sur 0.0.0.0)".to_owned()
                })
                .on_toggle(move |v| f(FormMsg::Exposed(v)))
                .size(t.text.base)
                .text_size(t.text.md),
        ]
        .spacing(t.spacing.x(2.0));
        if form.exposed {
            content = content.push(
                text(
                    "D'autres machines du réseau pourront utiliser ce tunnel. Ne cochez que si \
                     vous savez pourquoi.",
                )
                .size(t.text.sm)
                .color(c.error),
            );
        }
        if let Some(why) = &form.error {
            content = content.push(text(why.as_str()).size(t.text.sm).color(c.error));
        }
        content = content.push(
            row![
                Space::new().width(Length::Fill),
                ui::secondary_button(t, "Annuler", Some(f(FormMsg::Cancel))),
                ui::primary_button(t, "Enregistrer", Some(f(FormMsg::Save))),
            ]
            .spacing(t.spacing.x(1.0)),
        );
        let card = container(content)
            .width(520)
            .padding(t.spacing.x(3.0))
            .style(move |_| ui::modal(t));
        let backdrop = Color { a: 0.8, ..c.veil };
        stack![
            base,
            opaque(
                container(card)
                    .center(Length::Fill)
                    .style(move |_| ui::surface(backdrop, None))
            ),
        ]
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> TunnelForm {
        let mut form = TunnelForm::new(Some(HostChoice {
            id: 7,
            name: "docker".into(),
        }));
        form.bind_port = "8080".into();
        form.dest_port = "5432".into();
        form
    }

    #[test]
    fn form_builds_a_loopback_tunnel_by_default() {
        let (host, spec) = form().to_spec().unwrap();
        assert_eq!(host, 7);
        assert_eq!(spec.bind_address, "127.0.0.1");
        assert!(!spec.is_exposed());
        assert_eq!(spec.route(), "127.0.0.1:8080 → localhost:5432");
    }

    #[test]
    fn exposure_is_an_explicit_choice() {
        let mut f = form();
        f.exposed = true;
        let (_, spec) = f.to_spec().unwrap();
        assert_eq!(spec.bind_address, "0.0.0.0");
        assert!(spec.is_exposed());
    }

    #[test]
    fn editing_keeps_a_hand_chosen_listen_address() {
        let choice = HostChoice {
            id: 7,
            name: "docker".into(),
        };
        let mut spec = TunnelSpec::new(TunnelKind::Local, 8080, "db", 5432);
        // Adresse précise du réseau : jamais élargie à 0.0.0.0 en enregistrant.
        spec.bind_address = "192.168.1.10".into();
        let f = TunnelForm::from_spec(None, choice.clone(), &spec);
        assert_eq!(f.to_spec().unwrap().1.bind_address, "192.168.1.10");
        // Case décochée : retour à la boucle locale.
        let mut f = TunnelForm::from_spec(None, choice.clone(), &spec);
        f.exposed = false;
        assert_eq!(f.to_spec().unwrap().1.bind_address, "127.0.0.1");
        // Boucle locale choisie à la main (::1) : gardée ; cocher passe à 0.0.0.0.
        spec.bind_address = "::1".into();
        let f = TunnelForm::from_spec(None, choice.clone(), &spec);
        assert_eq!(f.to_spec().unwrap().1.bind_address, "::1");
        let mut f = TunnelForm::from_spec(None, choice, &spec);
        f.exposed = true;
        assert_eq!(f.to_spec().unwrap().1.bind_address, "0.0.0.0");
    }

    #[test]
    fn form_errors_are_readable() {
        let mut f = form();
        f.dest_port = "0".into();
        assert!(f.to_spec().unwrap_err().contains("port de destination"));
        let mut f = form();
        f.bind_port = "99999".into();
        assert!(f.to_spec().unwrap_err().contains("port d'écoute"));
        let mut f = form();
        f.dest_host = "a b".into();
        assert!(f.to_spec().is_err());
        let mut f = form();
        f.host = None;
        assert_eq!(f.to_spec().unwrap_err(), "choisissez un hôte");
    }
}
