//! Formulaire d'ajout / d'édition d'hôte (écran 2 de `docs/ecrans.md`).

use std::path::{Path, PathBuf};

use iced::widget::{Space, column, container, pick_list, row, scrollable, text};
use iced::{Alignment, Element, Length, Task};
use sshrust_core::known_hosts::{self, HostKeyStatus};
use sshrust_core::{
    Folder, HighlightColor, HighlightRule, Host, HostAuth, KnownHosts, Protocol, PublicKey,
    Zeroizing, normalize_folder,
    serial::{self, FlowControl, Parity, SerialSettings},
};

use crate::buttons::{self, ButtonEdit, SnippetChoice};
use crate::highlights::{self, RuleDraft, RuleEdit};
use crate::logon::{self, ActionDraft, ActionEdit};
use crate::passwords::{self, PasswordDraft, PasswordEdit};
use crate::theme::Theme;
use crate::tunnels::HostChoice;
use crate::{fonts, t, ui};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthChoice {
    /// Méthode du dossier (étape 22).
    Inherit,
    Password,
    Key,
    Agent,
}

/// Section affichée dans la modale (navigation de gauche).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormSection {
    General,
    Auth,
    HostKey,
    Highlighting,
    Buttons,
    Actions,
    Passwords,
    Logging,
}

/// Résultat du bouton « Tester la connexion » (clé lue puis comparée à `known_hosts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    Idle,
    Running,
    /// Serveur joignable, clé jamais approuvée.
    Unknown {
        address: String,
        port: u16,
        key: PublicKey,
        fingerprint: String,
        key_type: String,
        other_types: bool,
    },
    /// Clé déjà connue (`known_hosts`).
    Verified,
    /// Clé DIFFÉRENTE de celle enregistrée : connexion bloquée, pas d'acceptation possible.
    Mismatch {
        fingerprint: String,
        removal: String,
    },
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum FormMessage {
    Name(String),
    Address(String),
    Port(String),
    User(String),
    Auth(AuthChoice),
    KeyPath(String),
    Browse,
    Browsed(Option<PathBuf>),
    Group(String),
    Tags(String),
    /// Rebond choisi (identifiant 0 = connexion directe).
    Jump(HostChoice),
    Section(FormSection),
    /// Règles de surlignage propres à l'hôte.
    Highlight(RuleEdit),
    /// Barre de boutons de l'hôte.
    Buttons(ButtonEdit),
    /// Actions à la connexion.
    Action(ActionEdit),
    /// Mots de passe à la demande.
    Password(PasswordEdit),
    /// Journal de session pour cet hôte.
    Log(bool),
    /// Couleur de repère (onglet, carte) ; `None` = héritée ou aucune.
    Color(Option<HighlightColor>),
    /// Transport : SSH, Telnet (non chiffré) ou port série.
    Protocol(Protocol),
    /// Réglages d'un hôte série.
    Serial(SerialEdit),
    Test,
    /// Adresse, port testés et clé lue.
    Tested(Result<(String, u16, PublicKey), String>),
    Trust,
    Save,
    Cancel,
}

/// Modification des réglages d'un hôte série.
#[derive(Debug, Clone)]
pub enum SerialEdit {
    /// Port choisi dans la liste des ports détectés (devient l'adresse).
    Port(String),
    Baud(u32),
    DataBits(u8),
    Parity(Parity),
    StopBits(u8),
    Flow(FlowControl),
    /// Relire la liste des ports de la machine.
    Refresh,
}

/// Ce que l'application doit faire après un message du formulaire.
pub enum FormAction {
    None,
    Run(Task<FormMessage>),
    Save(Box<Host>),
    /// Réglages d'un dossier (formulaire en mode dossier).
    SaveFolder(Box<Folder>),
    Cancel,
}

/// Erreurs de validation, affichées sous chaque champ.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Errors {
    pub name: Option<String>,
    pub address: Option<String>,
    pub port: Option<String>,
    pub user: Option<String>,
    pub key_path: Option<String>,
}

impl Errors {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub struct HostForm {
    editing: Option<u64>,
    pub name: String,
    pub address: String,
    pub port: String,
    pub user: String,
    pub auth: AuthChoice,
    pub key_path: String,
    pub group: String,
    pub tags: String,
    /// ANCIENNE empreinte de l'étape 4 (`Host::fingerprint`), conservée pour la migration
    /// vers `known_hosts` ; perdue si l'adresse ou le port changent.
    fingerprint: Option<String>,
    /// Adresse, port et empreinte de départ (édition).
    original: Option<(String, u16, Option<String>)>,
    last_connected: Option<u64>,
    /// Tunnels de l'hôte, gardés tels quels (ils se règlent dans la page Tunnels).
    tunnels: Vec<sshrust_core::TunnelSpec>,
    /// Rebond (`ProxyJump`) : identifiant d'un autre hôte enregistré.
    pub jump: Option<u64>,
    /// Rebonds possibles (hôtes enregistrés qui ne créent pas de boucle), remplis par l'app.
    pub jump_choices: Vec<HostChoice>,
    /// Règles de surlignage propres à l'hôte et règle en cours de saisie.
    pub highlights: Vec<HighlightRule>,
    pub highlight_draft: RuleDraft,
    /// Barre de boutons (identifiants de snippets) et snippets proposés, remplis par l'app.
    pub buttons: Vec<u64>,
    pub snippet_choices: Vec<SnippetChoice>,
    /// Actions à la connexion et action en cours de saisie.
    pub actions: Vec<sshrust_core::LogonAction>,
    /// Mots de passe à la demande (sans secret) ; les secrets saisis attendent l’enregistrement
    /// dans `password_secrets`, alignés sur cette liste.
    pub passwords: Vec<sshrust_core::SessionPassword>,
    pub password_secrets: Vec<Option<Zeroizing<String>>>,
    pub password_draft: PasswordDraft,
    /// Identifiants dont le secret est dans le trousseau (affichage), remplis par l'app.
    pub stored_secrets: std::collections::HashSet<u64>,
    pub action_draft: ActionDraft,
    /// Journal de session pour cet hôte.
    pub log: bool,
    /// Réglage global « toutes les sessions » (affichage seulement), rempli par l'app.
    pub log_all: bool,
    /// Couleur de repère propre (`None` = celle du dossier, ou aucune).
    pub color: Option<HighlightColor>,
    /// Transport de l'hôte (jamais pour un dossier : il ne se règle que par hôte).
    pub protocol: Protocol,
    /// Réglages de la ligne (hôte série) et ports détectés sur cette machine.
    pub serial: SerialSettings,
    pub serial_ports: Vec<String>,
    /// Mode dossier : chemin du dossier dont on règle les valeurs (pas d'adresse, pas de
    /// clé du serveur). `None` = formulaire d'hôte.
    folder: Option<String>,
    /// Ce que les dossiers parents transmettent (indications « hérité : … »), rempli par
    /// l'app à chaque changement de dossier.
    pub inherited: Folder,
    pub probe: Probe,
    pub save_error: Option<String>,
    pub section: FormSection,
    home: PathBuf,
    known_hosts: KnownHosts,
}

impl HostForm {
    pub fn new(home: PathBuf, default_user: &str, known_hosts: KnownHosts) -> Self {
        Self {
            editing: None,
            name: String::new(),
            address: String::new(),
            port: "22".into(),
            user: default_user.into(),
            auth: AuthChoice::Password,
            key_path: "~/.ssh/id_ed25519".into(),
            group: String::new(),
            tags: String::new(),
            fingerprint: None,
            original: None,
            last_connected: None,
            tunnels: Vec::new(),
            jump: None,
            jump_choices: Vec::new(),
            highlights: Vec::new(),
            highlight_draft: RuleDraft::default(),
            buttons: Vec::new(),
            snippet_choices: Vec::new(),
            actions: Vec::new(),
            passwords: Vec::new(),
            password_secrets: Vec::new(),
            password_draft: PasswordDraft::default(),
            stored_secrets: Default::default(),
            action_draft: ActionDraft::default(),
            log: false,
            log_all: false,
            color: None,
            protocol: Protocol::Ssh,
            serial: SerialSettings::default(),
            serial_ports: Vec::new(),
            folder: None,
            inherited: Folder::default(),
            probe: Probe::Idle,
            save_error: None,
            section: FormSection::General,
            home,
            known_hosts,
        }
    }

    pub fn edit(host: &Host, home: PathBuf, known_hosts: KnownHosts) -> Self {
        let (auth, key_path) = match &host.auth {
            HostAuth::Password => (AuthChoice::Password, "~/.ssh/id_ed25519".to_owned()),
            HostAuth::Inherit => (AuthChoice::Inherit, "~/.ssh/id_ed25519".to_owned()),
            HostAuth::Key { path } => (AuthChoice::Key, path.display().to_string()),
            HostAuth::Agent => (AuthChoice::Agent, String::new()),
        };
        Self {
            editing: Some(host.id),
            name: host.name.clone(),
            address: host.address.clone(),
            port: host.port.to_string(),
            user: host.user.clone(),
            auth,
            key_path,
            group: host.group.clone().unwrap_or_default(),
            tags: host.tags.join(", "),
            fingerprint: host.fingerprint.clone(),
            original: Some((host.address.clone(), host.port, host.fingerprint.clone())),
            last_connected: host.last_connected,
            tunnels: host.tunnels.clone(),
            jump: host.jump,
            jump_choices: Vec::new(),
            highlights: host.highlights.clone(),
            highlight_draft: RuleDraft::default(),
            buttons: host.buttons.clone(),
            snippet_choices: Vec::new(),
            actions: host.actions.clone(),
            passwords: host.passwords.clone(),
            password_secrets: vec![None; host.passwords.len()],
            password_draft: PasswordDraft::default(),
            stored_secrets: Default::default(),
            action_draft: ActionDraft::default(),
            log: host.log,
            log_all: false,
            color: host.color,
            protocol: host.protocol,
            serial: host.serial_settings(),
            serial_ports: if host.protocol == Protocol::Serial {
                serial::list_ports()
            } else {
                Vec::new()
            },
            folder: None,
            inherited: Folder::default(),
            probe: Probe::Idle,
            save_error: None,
            section: FormSection::General,
            home,
            known_hosts,
        }
    }

    /// Formulaire des réglages d'un dossier : mêmes sections que pour un hôte, sans adresse ni
    /// clé du serveur ; chaque champ vide laisse passer la valeur du dossier parent.
    pub fn folder(folder: &Folder, home: PathBuf, known_hosts: KnownHosts) -> Self {
        let mut form = Self::new(home, "", known_hosts);
        let (auth, key_path) = match &folder.auth {
            None | Some(HostAuth::Inherit) => (AuthChoice::Inherit, form.key_path.clone()),
            Some(HostAuth::Password) => (AuthChoice::Password, form.key_path.clone()),
            Some(HostAuth::Key { path }) => (AuthChoice::Key, path.display().to_string()),
            Some(HostAuth::Agent) => (AuthChoice::Agent, String::new()),
        };
        form.folder = Some(folder.path.clone());
        form.group = folder.path.clone();
        form.user = folder.user.clone().unwrap_or_default();
        form.auth = auth;
        form.key_path = key_path;
        form.jump = folder.jump;
        form.log = folder.log;
        form.color = folder.color;
        form.buttons = folder.buttons.clone();
        form.highlights = folder.highlights.clone();
        form.actions = folder.actions.clone();
        form.passwords = folder.passwords.clone();
        form.password_secrets = vec![None; folder.passwords.len()];
        form
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some() || self.folder.is_some()
    }

    /// Chemin du dossier réglé (mode dossier).
    pub fn folder_path(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    /// Dossier dont les valeurs s'appliquent : celui de l'hôte, ou le PARENT du dossier réglé.
    pub fn inherit_from(&self) -> Option<String> {
        match &self.folder {
            Some(path) => path.rsplit_once('/').map(|(parent, _)| parent.to_owned()),
            None => normalize_folder(&self.group),
        }
    }

    fn port_value(&self) -> Option<u16> {
        self.port.trim().parse().ok().filter(|&p| p != 0)
    }

    /// Chemin de clé avec `~` développé.
    fn key_path_expanded(&self) -> PathBuf {
        expand_home(self.key_path.trim(), &self.home)
    }

    pub fn errors(&self) -> Errors {
        let required = |v: &str, empty: fn() -> String, space: fn() -> String| {
            let v = v.trim();
            if v.is_empty() {
                Some(empty())
            } else if v.contains(char::is_whitespace) {
                Some(space())
            } else {
                None
            }
        };
        // Utilisateur vide permis s'il vient d'un dossier (toujours pour un dossier). Telnet et
        // série : l'identifiant se tape dans le terminal, le champ n'existe pas.
        let user_optional =
            self.folder.is_some() || self.inherited.user.is_some() || self.is_direct();
        let user = if user_optional && self.user.trim().is_empty() {
            None
        } else {
            required(
                &self.user,
                || t!("form-error-user"),
                || t!("form-error-user-space"),
            )
        };
        if self.folder.is_some() {
            return Errors {
                user,
                key_path: self.key_path_error(),
                ..Errors::default()
            };
        }
        Errors {
            name: self.name.trim().is_empty().then(|| t!("form-error-name")),
            address: required(
                &self.address,
                || t!("form-error-address"),
                || t!("form-error-address-space"),
            ),
            // Série : pas de port réseau (l'adresse est le nom du port série).
            port: (!self.is_serial() && self.port_value().is_none()).then(|| t!("form-error-port")),
            user,
            key_path: self.key_path_error(),
        }
    }

    /// Hôte Telnet : liaison non chiffrée (encadré rouge).
    pub fn is_telnet(&self) -> bool {
        self.folder.is_none() && self.protocol == Protocol::Telnet
    }

    /// Hôte série : port de la machine au lieu d'une adresse réseau.
    pub fn is_serial(&self) -> bool {
        self.folder.is_none() && self.protocol == Protocol::Serial
    }

    /// Hôte joint sans SSH (Telnet, série) : pas d'authentification SSH, de clé du serveur ni
    /// de rebond.
    pub fn is_direct(&self) -> bool {
        self.folder.is_none() && !self.protocol.is_ssh()
    }

    fn key_path_error(&self) -> Option<String> {
        if self.is_direct() {
            return None;
        }
        match self.auth {
            AuthChoice::Key if self.key_path.trim().is_empty() => Some(t!("form-error-key-path")),
            AuthChoice::Key if !self.key_path_expanded().is_file() => {
                Some(t!("form-error-key-missing"))
            }
            _ => None,
        }
    }

    fn host_auth(&self) -> HostAuth {
        match self.auth {
            AuthChoice::Inherit => HostAuth::Inherit,
            AuthChoice::Password => HostAuth::Password,
            AuthChoice::Key => HostAuth::Key {
                path: self.key_path_expanded(),
            },
            AuthChoice::Agent => HostAuth::Agent,
        }
    }

    /// Réglages du dossier prêts à enregistrer (mode dossier), ou `None`.
    pub fn to_folder(&self) -> Option<Folder> {
        let path = self.folder.clone()?;
        if !self.errors().is_empty() {
            return None;
        }
        Some(Folder {
            passwords: self.passwords.clone(),
            path,
            user: Some(self.user.trim().to_owned()).filter(|u| !u.is_empty()),
            auth: Some(self.host_auth()).filter(|a| *a != HostAuth::Inherit),
            jump: self.jump,
            log: self.log,
            color: self.color,
            buttons: self.buttons.clone(),
            highlights: self.highlights.clone(),
            actions: self.actions.clone(),
        })
    }

    /// Hôte prêt à enregistrer, ou `None` si le formulaire est invalide.
    pub fn to_host(&self) -> Option<Host> {
        if !self.errors().is_empty() {
            return None;
        }
        let auth = self.host_auth();
        let group = normalize_folder(&self.group);
        let tags = parse_tags(&self.tags);
        Some(Host {
            passwords: self.passwords.clone(),
            id: self.editing.unwrap_or(0),
            name: self.name.trim().to_owned(),
            address: self.address.trim().to_owned(),
            port: if self.is_serial() {
                0
            } else {
                self.port_value()?
            },
            user: self.user.trim().to_owned(),
            auth,
            group,
            tags,
            fingerprint: self.fingerprint.clone(),
            last_connected: self.last_connected,
            tunnels: self.tunnels.clone(),
            jump: self.jump,
            import_jump: None,
            highlights: self.highlights.clone(),
            buttons: self.buttons.clone(),
            log: self.log,
            color: self.color,
            actions: self.actions.clone(),
            protocol: self.protocol,
            serial: self.is_serial().then_some(self.serial),
        })
    }

    /// Adresse ou port modifiés : l'empreinte approuvée ne vaut plus, sauf retour aux valeurs
    /// de départ.
    fn endpoint_changed(&mut self) {
        let same = self.original.as_ref().is_some_and(|(address, port, _)| {
            self.address.trim() == address && self.port_value() == Some(*port)
        });
        self.fingerprint = if same {
            self.original.as_ref().and_then(|(_, _, fp)| fp.clone())
        } else {
            None
        };
        self.probe = Probe::Idle;
    }

    /// Compare la clé lue aux fichiers `known_hosts` (et à l'ancienne empreinte éventuelle).
    fn judge(&mut self, address: String, port: u16, key: PublicKey) -> Probe {
        let fingerprint = known_hosts::fingerprint(&key);
        match self.known_hosts.check(&address, port, &key) {
            Err(e) => Probe::Failed(crate::errors::core(&e)),
            Ok(HostKeyStatus::Known) => Probe::Verified,
            Ok(HostKeyStatus::Changed { file, .. }) => Probe::Mismatch {
                fingerprint,
                removal: format!(
                    "{}\n{}",
                    t!("form-old-key-in", file = file.display().to_string()),
                    known_hosts::removal_command(&address, port, &file)
                ),
            },
            // Migration : empreinte déjà approuvée à l'étape 4.
            Ok(HostKeyStatus::Unknown { .. })
                if self.fingerprint.as_deref() == Some(&fingerprint) =>
            {
                match self.known_hosts.learn(&address, port, &key) {
                    Ok(()) => Probe::Verified,
                    Err(e) => Probe::Failed(crate::errors::core(&e)),
                }
            }
            Ok(HostKeyStatus::Unknown { .. }) if self.fingerprint.is_some() => Probe::Mismatch {
                fingerprint,
                removal: t!("form-old-fingerprint-differs"),
            },
            Ok(HostKeyStatus::Unknown { other_types }) => Probe::Unknown {
                key_type: known_hosts::key_type(&key),
                address,
                port,
                key,
                fingerprint,
                other_types,
            },
        }
    }

    pub fn update(&mut self, message: FormMessage) -> FormAction {
        match message {
            FormMessage::Name(v) => self.name = v,
            FormMessage::Address(v) => {
                self.address = v;
                self.endpoint_changed();
            }
            FormMessage::Port(v) => {
                self.port = v;
                self.endpoint_changed();
            }
            FormMessage::User(v) => self.user = v,
            FormMessage::Auth(choice) => self.auth = choice,
            FormMessage::KeyPath(v) => self.key_path = v,
            FormMessage::Browse => {
                let start = self.home.join(".ssh");
                let title = t!("form-choose-key");
                return FormAction::Run(Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title(title)
                            .set_directory(start)
                            .pick_file()
                            .await
                            .map(|file| file.path().to_owned())
                    },
                    FormMessage::Browsed,
                ));
            }
            FormMessage::Browsed(Some(path)) => self.key_path = path.display().to_string(),
            FormMessage::Browsed(None) => {}
            FormMessage::Group(v) => self.group = v,
            FormMessage::Tags(v) => self.tags = v,
            FormMessage::Jump(choice) => {
                self.jump = (choice.id != 0).then_some(choice.id);
                self.probe = Probe::Idle;
            }
            FormMessage::Section(section) => self.section = section,
            FormMessage::Highlight(edit) => {
                // Enregistré avec l'hôte (bouton « Enregistrer »), pas tout de suite.
                self.highlight_draft.apply(edit, &mut self.highlights);
            }
            // Comme le surlignage : enregistré avec l'hôte.
            FormMessage::Buttons(edit) => edit.apply(&mut self.buttons),
            FormMessage::Action(edit) => {
                self.action_draft.apply(edit, &mut self.actions);
            }
            FormMessage::Password(edit) => {
                self.password_draft
                    .apply(edit, &mut self.passwords, &mut self.password_secrets);
            }
            FormMessage::Log(on) => self.log = on,
            FormMessage::Color(color) => self.color = color,
            FormMessage::Protocol(protocol) => {
                // Port par défaut de l'ancien transport (ou vide) : celui du nouveau.
                let port = self.port.trim();
                if port.is_empty() || port == self.protocol.default_port().to_string() {
                    self.port = protocol.default_port().to_string();
                    self.endpoint_changed();
                }
                self.protocol = protocol;
                if !protocol.is_ssh() {
                    self.probe = Probe::Idle;
                    if matches!(self.section, FormSection::Auth | FormSection::HostKey) {
                        self.section = FormSection::General;
                    }
                }
                if protocol == Protocol::Serial {
                    self.serial_ports = serial::list_ports();
                }
            }
            FormMessage::Serial(edit) => match edit {
                SerialEdit::Port(port) => {
                    self.address = port;
                    self.endpoint_changed();
                }
                SerialEdit::Baud(baud) => self.serial.baud = baud,
                SerialEdit::DataBits(bits) => self.serial.data_bits = bits,
                SerialEdit::Parity(parity) => self.serial.parity = parity,
                SerialEdit::StopBits(bits) => self.serial.stop_bits = bits,
                SerialEdit::Flow(flow) => self.serial.flow = flow,
                SerialEdit::Refresh => self.serial_ports = serial::list_ports(),
            },
            FormMessage::Test if self.is_direct() => {}
            FormMessage::Test => {
                // Le résultat du test s'affiche dans la section « Clé du serveur ».
                self.section = FormSection::HostKey;
                if self.jump.is_some() {
                    // Hôte souvent injoignable en direct : sa clé est lue À TRAVERS le rebond
                    // et confirmée à la première connexion, comme celle de chaque saut.
                    self.probe = Probe::Failed(t!("form-test-with-jump"));
                    return FormAction::None;
                }
                let (Some(port), Some(address)) = (
                    self.port_value(),
                    Some(self.address.trim().to_owned()).filter(|a| !a.is_empty()),
                ) else {
                    return FormAction::None;
                };
                self.probe = Probe::Running;
                return FormAction::Run(Task::perform(
                    async move {
                        sshrust_core::probe_host_key(&address, port)
                            .await
                            .map(|key| (address, port, key))
                            .map_err(|e| crate::errors::core(&e))
                    },
                    FormMessage::Tested,
                ));
            }
            FormMessage::Tested(Err(error)) => self.probe = Probe::Failed(error),
            FormMessage::Tested(Ok((address, port, key))) => {
                self.probe = self.judge(address, port, key);
            }
            FormMessage::Trust => {
                if let Probe::Unknown {
                    address, port, key, ..
                } = &self.probe
                {
                    self.probe = match self.known_hosts.learn(address, *port, key) {
                        Ok(()) => Probe::Verified,
                        Err(e) => Probe::Failed(crate::errors::core(&e)),
                    };
                }
            }
            FormMessage::Save if self.folder.is_some() => {
                if let Some(folder) = self.to_folder() {
                    return FormAction::SaveFolder(Box::new(folder));
                }
            }
            FormMessage::Save => {
                if let Some(host) = self.to_host() {
                    return FormAction::Save(Box::new(host));
                }
            }
            FormMessage::Cancel => return FormAction::Cancel,
        }
        FormAction::None
    }

    /// Modale « Nouvel hôte » / « Modifier l'hôte » : en-tête, sections à gauche, champs,
    /// pied avec test, annulation et enregistrement.
    pub fn view<'a>(&'a self, t: &'a Theme) -> Element<'a, FormMessage> {
        let c = t.colors;
        let errors = self.errors();

        let header = container(
            row![
                column![
                    text(match (&self.folder, self.is_editing()) {
                        (Some(path), _) => t!("form-folder-title", path = folder_label(path)),
                        (None, true) => t!("form-edit-title"),
                        (None, false) => t!("palette-new-host"),
                    })
                    .size(t.text.h3)
                    .color(c.text),
                    text(if self.folder.is_some() {
                        t!("form-folder-subtitle")
                    } else {
                        t!("form-subtitle")
                    })
                    .size(t.text.md)
                    .color(c.text_muted),
                ]
                .spacing(t.spacing.x(0.75))
                .width(Length::Fill),
                ui::ghost_button(t, "×", Some(FormMessage::Cancel)),
            ]
            .align_y(Alignment::Start),
        )
        .padding([t.spacing.x(3.0), t.spacing.x(4.0)]);

        let general_errors = errors.name.is_some()
            || errors.address.is_some()
            || errors.port.is_some()
            || errors.user.is_some();
        let badge = |bad: bool| bad.then(|| t!("form-to-fix"));
        let nav = container(
            column![
                ui::nav_item(
                    t,
                    t!("form-section-general"),
                    badge(general_errors),
                    self.section == FormSection::General,
                    FormMessage::Section(FormSection::General),
                ),
                // Ni authentification SSH ni clé de serveur pour Telnet et le série.
                (!self.is_direct()).then(|| ui::nav_item(
                    t,
                    t!("form-section-auth"),
                    badge(errors.key_path.is_some()),
                    self.section == FormSection::Auth,
                    FormMessage::Section(FormSection::Auth),
                )),
                // Pas de clé de serveur pour un dossier.
                (self.folder.is_none() && !self.is_direct()).then(|| ui::nav_item(
                    t,
                    t!("form-section-host-key"),
                    None,
                    self.section == FormSection::HostKey,
                    FormMessage::Section(FormSection::HostKey),
                )),
                ui::nav_item(
                    t,
                    t!("form-section-highlighting"),
                    None,
                    self.section == FormSection::Highlighting,
                    FormMessage::Section(FormSection::Highlighting),
                ),
                ui::nav_item(
                    t,
                    t!("form-section-buttons"),
                    None,
                    self.section == FormSection::Buttons,
                    FormMessage::Section(FormSection::Buttons),
                ),
                ui::nav_item(
                    t,
                    t!("form-section-actions"),
                    None,
                    self.section == FormSection::Actions,
                    FormMessage::Section(FormSection::Actions),
                ),
                ui::nav_item(
                    t,
                    t!("form-section-passwords"),
                    None,
                    self.section == FormSection::Passwords,
                    FormMessage::Section(FormSection::Passwords),
                ),
                ui::nav_item(
                    t,
                    t!("form-section-logging"),
                    None,
                    self.section == FormSection::Logging,
                    FormMessage::Section(FormSection::Logging),
                ),
            ]
            .spacing(t.spacing.x(0.5)),
        )
        .width(200)
        .height(Length::Fill)
        .padding(t.spacing.x(1.5))
        .style(move |_| ui::surface(c.surface, None));

        let body: Element<'a, FormMessage> = match self.section {
            FormSection::General => self.general_view(t, &errors),
            FormSection::Auth => self.auth_view(t, &errors),
            FormSection::HostKey => column![
                text(t!("form-section-host-key"))
                    .size(t.text.xl)
                    .color(c.text),
                self.fingerprint_view(t),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
            FormSection::Highlighting => column![
                column![
                    text(t!("form-section-highlighting"))
                        .size(t.text.xl)
                        .color(c.text),
                    ui::caption(
                        t,
                        if self.folder.is_some() {
                            t!("form-folder-highlighting-hint")
                        } else {
                            t!("form-highlighting-hint")
                        }
                    ),
                ]
                .spacing(t.spacing.x(0.5)),
                highlights::editor(
                    t,
                    &self.highlights,
                    &self.highlight_draft,
                    "form-hl-pattern",
                    FormMessage::Highlight,
                ),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
            FormSection::Buttons => column![
                column![
                    text(t!("form-section-buttons"))
                        .size(t.text.xl)
                        .color(c.text),
                    ui::caption(
                        t,
                        if self.folder.is_some() {
                            t!("form-folder-buttons-hint")
                        } else {
                            t!("form-buttons-hint")
                        }
                    ),
                    // Barre vide : celle du dossier s'affiche.
                    (self.buttons.is_empty() && !self.inherited.buttons.is_empty()).then(|| {
                        ui::caption(
                            t,
                            t!(
                                "form-buttons-inherited",
                                count = self.inherited.buttons.len()
                            ),
                        )
                    }),
                ]
                .spacing(t.spacing.x(0.5)),
                buttons::editor(
                    t,
                    &self.buttons,
                    &self.snippet_choices,
                    FormMessage::Buttons
                ),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
            FormSection::Actions => column![
                column![
                    text(t!("form-section-actions"))
                        .size(t.text.xl)
                        .color(c.text),
                    ui::caption(
                        t,
                        if self.folder.is_some() {
                            t!("form-folder-actions-hint")
                        } else {
                            t!("form-actions-hint")
                        }
                    ),
                    // Liste vide : celle du dossier s'exécute.
                    (self.actions.is_empty() && !self.inherited.actions.is_empty()).then(|| {
                        ui::caption(
                            t,
                            t!(
                                "form-actions-inherited",
                                count = self.inherited.actions.len()
                            ),
                        )
                    }),
                ]
                .spacing(t.spacing.x(0.5)),
                logon::editor(t, &self.actions, &self.action_draft, FormMessage::Action),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
            FormSection::Passwords => column![
                column![
                    text(t!("form-section-passwords"))
                        .size(t.text.xl)
                        .color(c.text),
                    ui::caption(
                        t,
                        if self.folder.is_some() {
                            t!("form-folder-passwords-hint")
                        } else {
                            t!("form-passwords-hint")
                        }
                    ),
                    (self.passwords.is_empty() && !self.inherited.passwords.is_empty()).then(
                        || {
                            ui::caption(
                                t,
                                t!(
                                    "form-passwords-inherited",
                                    count = self.inherited.passwords.len()
                                ),
                            )
                        }
                    ),
                    self.is_telnet()
                        .then(|| ui::danger_box(t, t!("form-passwords-telnet"))),
                ]
                .spacing(t.spacing.x(0.5)),
                passwords::editor(
                    t,
                    &self.passwords,
                    &self.password_secrets,
                    &self.stored_secrets,
                    &self.password_draft,
                    FormMessage::Password
                ),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
            FormSection::Logging => column![
                column![
                    text(t!("form-section-logging"))
                        .size(t.text.xl)
                        .color(c.text),
                    ui::caption(t, t!("form-logging-hint")),
                ]
                .spacing(t.spacing.x(0.5)),
                row![
                    ui::switch(t, self.log, FormMessage::Log),
                    text(if self.folder.is_some() {
                        t!("form-folder-logging-switch")
                    } else {
                        t!("form-logging-switch")
                    })
                    .size(t.text.base)
                    .color(c.text),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
                ui::caption(
                    t,
                    if self.log_all {
                        t!("form-logging-all")
                    } else if self.inherited.log {
                        t!("form-logging-inherited")
                    } else {
                        t!("form-logging-where")
                    }
                ),
                ui::warning_box(t, t!("log-warning")),
            ]
            .spacing(t.spacing.x(2.0))
            .into(),
        };
        let body = row![
            nav,
            scrollable(container(body).padding([t.spacing.x(3.0), t.spacing.x(4.0)]))
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .height(BODY_HEIGHT);

        let can_test = errors.address.is_none() && errors.port.is_none();
        let test_button = if self.folder.is_some() || self.is_direct() {
            // Un dossier n'a pas d'adresse à tester ; Telnet et série n'ont pas de clé de serveur.
            Space::new().into()
        } else if self.probe == Probe::Running {
            ui::link_button(t, t!("form-testing"), None)
        } else {
            ui::link_button(t, t!("form-test"), can_test.then_some(FormMessage::Test))
        };
        let mut footer = row![
            // Aligné sur la colonne des champs (navigation de 200 px + marge).
            Space::new().width(200.0 - t.spacing.x(3.0) + t.spacing.x(4.0)),
            test_button,
            Space::new().width(Length::Fill),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center);
        if let Some(error) = &self.save_error {
            footer = footer.push(text(error).size(t.text.sm).color(c.error));
        }
        footer = footer
            .push(ui::secondary_button(
                t,
                t!("common-cancel"),
                Some(FormMessage::Cancel),
            ))
            .push(ui::primary_button(
                t,
                if self.is_editing() {
                    t!("common-save")
                } else {
                    t!("vault-create")
                },
                errors.is_empty().then_some(FormMessage::Save),
            ));
        let footer = container(footer).padding([t.spacing.x(2.0), t.spacing.x(3.0)]);

        let divider = || {
            container(Space::new())
                .width(Length::Fill)
                .height(1)
                .style(move |_| ui::surface(c.border, None))
        };
        container(column![header, divider(), body, divider(), footer])
            .width(MODAL_WIDTH)
            .clip(true)
            .style(move |_| {
                let mut style = ui::modal(t);
                style.background = Some(iced::Background::Color(c.modal_nav));
                style
            })
            .into()
    }

    fn field<'a>(
        &self,
        t: &'a Theme,
        label: String,
        placeholder: &str,
        value: &'a str,
        error: Option<String>,
        on_input: fn(String) -> FormMessage,
    ) -> Element<'a, FormMessage> {
        let c = t.colors;
        let mut col = column![
            text(label).size(t.text.md).color(c.text_muted),
            ui::text_field(t, placeholder, value, error.is_some(), on_input),
        ]
        .spacing(t.spacing.x(0.75));
        if let Some(error) = error {
            col = col.push(text(error).size(t.text.sm).color(c.error));
        }
        col.width(Length::Fill).into()
    }

    fn general_view<'a>(&'a self, t: &'a Theme, errors: &Errors) -> Element<'a, FormMessage> {
        let c = t.colors;
        let gap = t.spacing.x(3.0);
        // Utilisateur : la valeur héritée sert d'indication quand le champ est vide.
        let user_hint = match &self.inherited.user {
            Some(user) => t!("form-inherited", value = user.as_str()),
            None => "root".to_owned(),
        };
        let user = self.field(
            t,
            t!("form-user"),
            &user_hint,
            &self.user,
            errors.user.clone(),
            FormMessage::User,
        );
        if self.folder.is_some() {
            return column![
                ui::caption(t, t!("form-folder-hint")),
                row![user, self.jump_view(t)].spacing(gap),
                self.color_view(t),
            ]
            .spacing(t.spacing.x(2.5))
            .into();
        }
        let mut tags = row![].spacing(t.spacing.x(0.75));
        for tag in parse_tags(&self.tags) {
            tags = tags.push(ui::tag_chip(t, &tag));
        }
        let telnet = self.is_telnet();
        let serial = self.is_serial();
        // Telnet et série : l'identifiant se tape dans le terminal, pas de rebond.
        let user: Element<'a, FormMessage> = if self.is_direct() {
            Space::new().width(Length::Fill).into()
        } else {
            user
        };
        let jump: Element<'a, FormMessage> = if self.is_direct() {
            Space::new().width(Length::Fill).into()
        } else {
            self.jump_view(t)
        };
        let protocol = column![
            text(t!("form-protocol"))
                .size(t.text.md)
                .color(c.text_muted),
            ui::segmented(
                t,
                &[
                    (Protocol::Ssh, "SSH".to_owned()),
                    (Protocol::Telnet, "Telnet".to_owned()),
                    (Protocol::Serial, t!("form-protocol-serial")),
                ],
                self.protocol,
                FormMessage::Protocol,
            ),
        ]
        .spacing(t.spacing.x(0.75));
        let mut col = column![protocol].spacing(t.spacing.x(2.5));
        if telnet {
            col = col.push(ui::danger_box(t, t!("form-telnet-warning")));
        }
        col.push(
            column![
                row![
                    self.field(
                        t,
                        t!("form-name"),
                        &t!("form-name-placeholder"),
                        &self.name,
                        errors.name.clone(),
                        FormMessage::Name
                    ),
                    self.field(
                        t,
                        t!("form-group"),
                        &t!("form-group-placeholder"),
                        &self.group,
                        None,
                        FormMessage::Group
                    ),
                ]
                .spacing(gap),
                if serial {
                    self.serial_view(t, errors.address.clone())
                } else {
                    row![
                        self.field(
                            t,
                            t!("form-address"),
                            &t!("form-address-placeholder"),
                            &self.address,
                            errors.address.clone(),
                            FormMessage::Address,
                        ),
                        row![
                            container(self.field(
                                t,
                                t!("form-port"),
                                if telnet { "23" } else { "22" },
                                &self.port,
                                errors.port.clone(),
                                FormMessage::Port
                            ))
                            .width(96),
                            user,
                        ]
                        .spacing(t.spacing.x(3.0))
                        .width(Length::Fill),
                    ]
                    .spacing(gap)
                    .into()
                },
                row![
                    column![
                        self.field(
                            t,
                            t!("form-tags"),
                            &t!("form-tags-placeholder"),
                            &self.tags,
                            None,
                            FormMessage::Tags,
                        ),
                        tags,
                    ]
                    .spacing(t.spacing.x(1.0))
                    .width(Length::Fill),
                    jump,
                ]
                .spacing(gap),
                self.color_view(t),
                text(t!("form-tags-hint"))
                    .size(t.text.sm)
                    .color(c.text_subtle),
            ]
            .spacing(t.spacing.x(2.5)),
        )
        .into()
    }

    /// Couleur de repère : aucune propre (celle du dossier s'il en a une), ou une des six
    /// couleurs du thème.
    fn color_view<'a>(&'a self, t: &'a Theme) -> Element<'a, FormMessage> {
        let c = t.colors;
        let palette = t.terminal_palette();
        let none_label = match self.inherited.color {
            Some(color) => t!(
                "form-color-inherited",
                color = highlights::color_label(color)
            ),
            None => t!("form-color-none"),
        };
        let none = if self.color.is_none() {
            ui::secondary_button(t, none_label, None)
        } else {
            ui::ghost_button(t, none_label, Some(FormMessage::Color(None)))
        };
        let mut swatches = row![none]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center);
        for color in HighlightColor::ALL {
            swatches = swatches.push(highlights::swatch(
                t,
                &palette,
                color,
                self.color == Some(color),
                FormMessage::Color(Some(color)),
            ));
        }
        column![
            text(t!("form-color")).size(t.text.md).color(c.text_muted),
            swatches,
            ui::caption(t, t!("form-color-hint")),
        ]
        .spacing(t.spacing.x(0.75))
        .into()
    }

    /// Liste « Rebond » : connexion directe (ou rebond du dossier) ou à travers un autre
    /// hôte enregistré.
    /// Hôte série : nom du port (tapé ou choisi parmi les ports détectés) et réglages de la
    /// ligne.
    fn serial_view<'a>(
        &'a self,
        t: &'a Theme,
        address_error: Option<String>,
    ) -> Element<'a, FormMessage> {
        let c = t.colors;
        let gap = t.spacing.x(2.5);
        let label = |s: String| text(s).size(t.text.md).color(c.text_muted);
        fn edit<V>(e: fn(V) -> SerialEdit) -> impl Fn(V) -> FormMessage {
            move |v| FormMessage::Serial(e(v))
        }
        let detected: Element<'a, FormMessage> = if self.serial_ports.is_empty() {
            text(t!("form-serial-no-ports"))
                .size(t.text.sm)
                .color(c.text_subtle)
                .into()
        } else {
            let selected = self
                .serial_ports
                .iter()
                .find(|p| **p == self.address.trim())
                .cloned();
            pick_list(
                self.serial_ports.as_slice(),
                selected,
                edit(SerialEdit::Port),
            )
            .placeholder(t!("form-serial-detected"))
            .text_size(t.text.base)
            .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
            .width(Length::Fill)
            .style(ui::pick_list_style(t))
            .into()
        };
        let baud = pick_list(
            serial::COMMON_BAUD_RATES.as_slice(),
            Some(self.serial.baud),
            edit(SerialEdit::Baud),
        )
        .text_size(t.text.base)
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
        .width(Length::Fill)
        .style(ui::pick_list_style(t));
        column![
            row![
                self.field(
                    t,
                    t!("form-serial-port"),
                    &t!("form-serial-port-placeholder"),
                    &self.address,
                    address_error,
                    FormMessage::Address,
                ),
                column![
                    label(t!("form-serial-detected")),
                    row![
                        detected,
                        ui::ghost_button(
                            t,
                            t!("form-serial-refresh"),
                            Some(FormMessage::Serial(SerialEdit::Refresh)),
                        ),
                    ]
                    .spacing(t.spacing.x(1.0))
                    .align_y(Alignment::Center),
                ]
                .spacing(t.spacing.x(0.75))
                .width(Length::Fill),
            ]
            .spacing(gap),
            row![
                column![label(t!("form-serial-baud")), baud]
                    .spacing(t.spacing.x(0.75))
                    .width(Length::Fill),
                column![
                    label(t!("form-serial-data-bits")),
                    ui::segmented(
                        t,
                        &[(5u8, "5"), (6, "6"), (7, "7"), (8, "8")],
                        self.serial.data_bits,
                        edit(SerialEdit::DataBits),
                    ),
                ]
                .spacing(t.spacing.x(0.75)),
                column![
                    label(t!("form-serial-stop-bits")),
                    ui::segmented(
                        t,
                        &[(1u8, "1"), (2, "2")],
                        self.serial.stop_bits,
                        edit(SerialEdit::StopBits),
                    ),
                ]
                .spacing(t.spacing.x(0.75)),
            ]
            .spacing(gap),
            row![
                column![
                    label(t!("form-serial-parity")),
                    ui::segmented(
                        t,
                        &[
                            (Parity::None, t!("form-serial-parity-none")),
                            (Parity::Odd, t!("form-serial-parity-odd")),
                            (Parity::Even, t!("form-serial-parity-even")),
                        ],
                        self.serial.parity,
                        edit(SerialEdit::Parity),
                    ),
                ]
                .spacing(t.spacing.x(0.75)),
                column![
                    label(t!("form-serial-flow")),
                    ui::segmented(
                        t,
                        &[
                            (FlowControl::None, t!("form-serial-flow-none")),
                            (FlowControl::Software, "XON/XOFF".to_owned()),
                            (FlowControl::Hardware, "RTS/CTS".to_owned()),
                        ],
                        self.serial.flow,
                        edit(SerialEdit::Flow),
                    ),
                ]
                .spacing(t.spacing.x(0.75)),
            ]
            .spacing(gap),
        ]
        .spacing(gap)
        .into()
    }

    fn jump_view<'a>(&'a self, t: &'a Theme) -> Element<'a, FormMessage> {
        let inherited = self
            .inherited
            .jump
            .filter(|&id| Some(id) != self.editing)
            .map(|id| {
                self.jump_choices
                    .iter()
                    .find(|c| c.id == id)
                    .map_or_else(|| "?".to_owned(), |c| c.name.clone())
            });
        let mut choices = vec![HostChoice {
            id: 0,
            name: match inherited {
                Some(name) => t!("form-jump-inherited", name = name.as_str()),
                None => t!("form-jump-none"),
            },
        }];
        choices.extend(self.jump_choices.iter().cloned());
        let selected = choices
            .iter()
            .find(|c| c.id == self.jump.unwrap_or(0))
            .cloned();
        column![
            text(t!("form-jump"))
                .size(t.text.md)
                .color(t.colors.text_muted),
            pick_list(choices, selected, FormMessage::Jump)
                .text_size(t.text.base)
                .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
                .width(Length::Fill)
                .style(ui::pick_list_style(t)),
        ]
        .spacing(t.spacing.x(0.75))
        .width(Length::Fill)
        .into()
    }

    fn auth_view<'a>(&'a self, t: &'a Theme, errors: &Errors) -> Element<'a, FormMessage> {
        let c = t.colors;
        let mut col = column![
            text(t!("form-section-auth")).size(t.text.xl).color(c.text),
            ui::segmented(
                t,
                &[
                    (AuthChoice::Inherit, t!("form-auth-inherit")),
                    (AuthChoice::Password, t!("secret-password")),
                    (AuthChoice::Key, t!("form-auth-key")),
                    (AuthChoice::Agent, t!("form-auth-agent")),
                ],
                self.auth,
                FormMessage::Auth,
            ),
        ]
        .spacing(t.spacing.x(2.5));
        let hint = match self.auth {
            AuthChoice::Inherit => {
                let method = match &self.inherited.auth {
                    Some(HostAuth::Key { path }) => {
                        format!("{} ({})", t!("form-auth-key"), path.display())
                    }
                    Some(HostAuth::Agent) => t!("form-auth-agent"),
                    _ => t!("secret-password"),
                };
                t!("form-auth-inherit-hint", method = method)
            }
            AuthChoice::Password => t!("form-auth-password-hint"),
            AuthChoice::Key => t!("form-auth-key-hint"),
            AuthChoice::Agent => agent_hint(),
        };
        if self.auth == AuthChoice::Key {
            col = col.push(
                row![
                    self.field(
                        t,
                        t!("form-private-key"),
                        "~/.ssh/id_ed25519",
                        &self.key_path,
                        errors.key_path.clone(),
                        FormMessage::KeyPath,
                    ),
                    ui::secondary_button(t, t!("form-browse"), Some(FormMessage::Browse)),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::End),
            );
        } else if let Some(error) = &errors.key_path {
            col = col.push(text(error.clone()).size(t.text.sm).color(c.error));
        }
        col.push(text(hint).size(t.text.md).color(c.text_muted))
            .into()
    }

    fn fingerprint_view<'a>(&'a self, t: &'a Theme) -> Element<'a, FormMessage> {
        let c = t.colors;
        let mono = |s: &'a str| text(s).font(fonts::MONO).size(t.text.sm).color(c.text);
        let line = |s: String, color| text(s).size(t.text.sm).color(color);
        let content: Element<'a, FormMessage> = match &self.probe {
            Probe::Idle => line(t!("form-key-idle"), c.text_muted).into(),
            Probe::Running => line(t!("form-key-running"), c.text_muted).into(),
            Probe::Unknown {
                fingerprint,
                key_type,
                other_types,
                ..
            } => {
                let mut col = column![
                    line(t!("form-key-unknown"), c.text_muted),
                    line(key_type.clone(), c.text_muted),
                    mono(fingerprint),
                ]
                .spacing(t.spacing.x(1.0));
                if *other_types {
                    col = col.push(line(t!("form-key-other-type"), c.warning));
                }
                col.push(ui::primary_button(
                    t,
                    t!("form-trust-key"),
                    Some(FormMessage::Trust),
                ))
                .into()
            }
            Probe::Verified => line(t!("form-key-verified"), c.success).into(),
            Probe::Mismatch {
                fingerprint,
                removal,
            } => column![
                line(t!("form-key-changed"), c.error),
                line(t!("form-key-received"), c.text_muted),
                mono(fingerprint),
                mono(removal),
            ]
            .spacing(t.spacing.x(0.5))
            .into(),
            Probe::Failed(error) => line(error.clone(), c.error).into(),
        };
        let border = match self.probe {
            Probe::Mismatch { .. } => Some(c.error),
            _ => Some(c.border),
        };
        container(content)
            .width(Length::Fill)
            .padding(t.spacing.x(1.5))
            .style(move |_| ui::surface(c.surface, border))
            .into()
    }
}

/// Où l'agent SSH est cherché, selon le système.
fn agent_hint() -> String {
    if cfg!(windows) {
        t!("form-auth-agent-hint-windows")
    } else {
        t!("form-auth-agent-hint")
    }
}

/// « Client/Site » → « Client › Site » (affichage d'un chemin de dossier).
pub fn folder_label(path: &str) -> String {
    path.replace('/', " › ")
}

/// Largeur de la modale et hauteur fixe de sa zone de champs (stable d'une section à l'autre).
const MODAL_WIDTH: f32 = 960.0;
const BODY_HEIGHT: f32 = 540.0;

/// Étiquettes saisies « prod, api » → `["prod", "api"]` (vides ignorées).
pub fn parse_tags(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Développe un `~` initial avec le dossier personnel (`~/…`, ou `~\…` sous Windows).
pub fn expand_home(path: &str, home: &Path) -> PathBuf {
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => home.join(rest),
        None if path == "~" => home.to_owned(),
        None => PathBuf::from(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ED: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPkAnffpA+KhYd6Qd0ONW1c6iXpSnnjRK+KzSXf6szJW";
    const ED_OTHER: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";

    fn key(openssh: &str) -> PublicKey {
        PublicKey::from_openssh(openssh).unwrap()
    }

    /// Fichiers known_hosts propres à chaque test (dossier temporaire unique).
    fn known_hosts() -> KnownHosts {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-form-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("known_hosts"));
        KnownHosts::new(dir.join("known_hosts"), vec![dir.join("openssh")])
    }

    /// Telnet : port par défaut suivi, ni utilisateur ni clé exigés, pas de test de clé.
    #[test]
    fn telnet_hosts_need_no_user_key_or_host_key() {
        let mut f = HostForm::new("/home/u".into(), "u", known_hosts());
        f.name = "Switch".into();
        f.address = "10.0.0.2".into();
        assert_eq!(f.port, "22");
        f.auth = AuthChoice::Key;
        f.key_path = "/nulle/part".into();
        f.section = FormSection::Auth;
        let _ = f.update(FormMessage::Protocol(Protocol::Telnet));
        assert_eq!(f.port, "23", "port Telnet par défaut");
        assert_eq!(f.section, FormSection::General, "section SSH quittée");
        f.user.clear();
        assert!(f.errors().is_empty(), "{:?}", f.errors());
        assert!(matches!(f.update(FormMessage::Test), FormAction::None));
        assert_eq!(f.probe, Probe::Idle);
        let host = f.to_host().expect("hôte valide");
        assert_eq!(host.protocol, Protocol::Telnet);
        assert_eq!(host.port, 23);
        // Port choisi à la main : gardé ; retour à SSH avec le port par défaut : 22.
        f.port = "2323".into();
        let _ = f.update(FormMessage::Protocol(Protocol::Ssh));
        assert_eq!(f.port, "2323");
        f.port = "23".into();
        let _ = f.update(FormMessage::Protocol(Protocol::Telnet));
        let _ = f.update(FormMessage::Protocol(Protocol::Ssh));
        assert_eq!(f.port, "22");
        assert!(
            !f.errors().is_empty(),
            "SSH : utilisateur et clé exigés de nouveau"
        );
    }

    /// Série (étape 24b) : le port de la machine tient lieu d'adresse, pas de port réseau, et
    /// les réglages de la ligne sont enregistrés avec l'hôte.
    #[test]
    fn serial_hosts_keep_the_port_name_and_line_settings() {
        use sshrust_core::serial::{FlowControl, Parity, SerialSettings};
        let mut f = HostForm::new("/home/u".into(), "u", known_hosts());
        f.name = "Console".into();
        f.user.clear();
        let _ = f.update(FormMessage::Protocol(Protocol::Serial));
        assert!(f.is_serial() && f.is_direct() && !f.is_telnet());
        assert!(f.errors().address.is_some(), "nom du port exigé");
        assert!(f.errors().port.is_none(), "pas de port réseau en série");
        let _ = f.update(FormMessage::Serial(SerialEdit::Port("/dev/ttyUSB0".into())));
        for edit in [
            SerialEdit::Baud(115_200),
            SerialEdit::DataBits(7),
            SerialEdit::Parity(Parity::Even),
            SerialEdit::StopBits(2),
            SerialEdit::Flow(FlowControl::Hardware),
        ] {
            let _ = f.update(FormMessage::Serial(edit));
        }
        assert!(f.errors().is_empty(), "{:?}", f.errors());
        assert!(matches!(f.update(FormMessage::Test), FormAction::None));
        let host = f.to_host().expect("hôte valide");
        assert_eq!(host.protocol, Protocol::Serial);
        assert_eq!((host.address.as_str(), host.port), ("/dev/ttyUSB0", 0));
        let line = SerialSettings {
            baud: 115_200,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow: FlowControl::Hardware,
        };
        assert_eq!(host.serial, Some(line));
        // Rouvert : mêmes réglages ; retour à SSH : port 22, plus de réglages série.
        let mut f = HostForm::edit(&host, "/home/u".into(), known_hosts());
        assert_eq!(f.serial, line);
        let _ = f.update(FormMessage::Protocol(Protocol::Ssh));
        assert_eq!(f.port, "22");
        f.user = "u".into();
        assert_eq!(f.to_host().expect("hôte SSH").serial, None);
    }

    fn form() -> HostForm {
        let mut f = HostForm::new("/home/u".into(), "u", known_hosts());
        f.name = "Docker".into();
        f.address = "127.0.0.1".into();
        f.port = "2222".into();
        f
    }

    #[test]
    fn new_form_has_defaults_and_requires_fields() {
        let f = HostForm::new("/home/u".into(), "alice", known_hosts());
        assert_eq!((f.port.as_str(), f.user.as_str()), ("22", "alice"));
        let e = f.errors();
        assert!(e.name.is_some() && e.address.is_some());
        assert!(e.port.is_none() && e.user.is_none());
        assert!(f.to_host().is_none());
    }

    #[test]
    fn field_validation() {
        let mut f = form();
        assert!(f.errors().is_empty());
        for bad in ["0", "65536", "abc", ""] {
            f.port = bad.into();
            assert!(f.errors().port.is_some(), "port {bad}");
        }
        f.port = "22".into();
        f.address = "a b".into();
        assert!(f.errors().address.is_some());
        f.address = "host".into();
        f.user = " ".into();
        assert!(f.errors().user.is_some());
        f.user = "u".into();
        f.auth = AuthChoice::Key;
        f.key_path = "/chemin/absent".into();
        assert_eq!(
            f.errors().key_path.as_deref(),
            Some("Fichier de clé introuvable.")
        );
        f.auth = AuthChoice::Agent;
        assert!(f.errors().is_empty(), "agent : aucun chemin de clé requis");
        assert_eq!(f.to_host().unwrap().auth, HostAuth::Agent);
    }

    #[test]
    fn testing_shows_the_host_key_section() {
        let mut f = form();
        assert_eq!(f.section, FormSection::General);
        let _ = f.update(FormMessage::Section(FormSection::Auth));
        assert_eq!(f.section, FormSection::Auth);
        let _ = f.update(FormMessage::Test);
        assert_eq!(f.section, FormSection::HostKey);
    }

    #[test]
    fn tags_are_split_on_commas() {
        assert_eq!(parse_tags(" prod, ,api ,"), ["prod", "api"]);
        assert!(parse_tags("").is_empty());
    }

    #[test]
    fn builds_host_with_trimmed_values_group_and_tags() {
        let mut f = form();
        f.name = "  Docker  ".into();
        f.group = " Tests ".into();
        f.tags = "a, ,b ,".into();
        let host = f.to_host().unwrap();
        assert_eq!(host.name, "Docker");
        assert_eq!((host.port, host.group.as_deref()), (2222, Some("Tests")));
        assert_eq!(host.tags, ["a", "b"]);
        assert_eq!(host.fingerprint, None);
    }

    fn tested(openssh: &str) -> FormMessage {
        FormMessage::Tested(Ok(("127.0.0.1".into(), 2222, key(openssh))))
    }

    #[test]
    fn probe_flow_requires_explicit_trust() {
        let mut f = form();
        f.update(tested(ED));
        assert!(matches!(f.probe, Probe::Unknown { .. }));
        let status = f.known_hosts.check("127.0.0.1", 2222, &key(ED)).unwrap();
        assert!(
            matches!(status, HostKeyStatus::Unknown { .. }),
            "pas d'approbation implicite"
        );

        f.update(FormMessage::Trust);
        assert_eq!(f.probe, Probe::Verified);
        let status = f.known_hosts.check("127.0.0.1", 2222, &key(ED)).unwrap();
        assert_eq!(status, HostKeyStatus::Known, "clé écrite dans known_hosts");
        f.update(tested(ED));
        assert_eq!(f.probe, Probe::Verified);

        // Clé modifiée : rouge, et « Faire confiance » n'a aucun effet.
        f.update(tested(ED_OTHER));
        assert!(matches!(f.probe, Probe::Mismatch { .. }));
        f.update(FormMessage::Trust);
        assert!(matches!(f.probe, Probe::Mismatch { .. }));
        let status = f
            .known_hosts
            .check("127.0.0.1", 2222, &key(ED_OTHER))
            .unwrap();
        assert!(matches!(status, HostKeyStatus::Changed { .. }));
    }

    #[test]
    fn legacy_fingerprint_migrates_or_blocks() {
        let mut host = form().to_host().unwrap();
        host.fingerprint = Some(known_hosts::fingerprint(&key(ED)));
        let mut f = HostForm::edit(&host, "/home/u".into(), known_hosts());
        // Même empreinte que celle approuvée à l'étape 4 : apprise sans redemander.
        f.update(tested(ED));
        assert_eq!(f.probe, Probe::Verified);
        assert_eq!(
            f.known_hosts.check("127.0.0.1", 2222, &key(ED)).unwrap(),
            HostKeyStatus::Known
        );
        // Autre clé alors qu'une ancienne empreinte existe : bloqué.
        let mut f = HostForm::edit(&host, "/home/u".into(), known_hosts());
        f.update(tested(ED_OTHER));
        assert!(matches!(f.probe, Probe::Mismatch { .. }));
    }

    #[test]
    fn changing_endpoint_drops_approved_fingerprint() {
        let mut host = form().to_host().unwrap();
        host.id = 7;
        host.fingerprint = Some("SHA256:abc".into());
        let mut f = HostForm::edit(&host, "/home/u".into(), known_hosts());
        f.update(FormMessage::Address("10.0.0.1".into()));
        assert_eq!(f.to_host().unwrap().fingerprint, None);
        f.update(FormMessage::Address("127.0.0.1".into()));
        assert_eq!(
            f.to_host().unwrap().fingerprint.as_deref(),
            Some("SHA256:abc")
        );
        f.update(FormMessage::Port("22".into()));
        assert_eq!(f.to_host().unwrap().fingerprint, None);
        assert_eq!(f.to_host().unwrap().id, 7);
    }

    #[test]
    fn home_expansion() {
        let home = Path::new("/home/u");
        assert_eq!(expand_home("~/.ssh/k", home), Path::new("/home/u/.ssh/k"));
        assert_eq!(expand_home("/abs/k", home), Path::new("/abs/k"));
        // Saisie à la Windows : même résultat que `~/`.
        assert_eq!(expand_home("~\\.ssh\\k", home), home.join(".ssh\\k"));
        assert_eq!(expand_home("~", home), home);
    }

    #[test]
    fn folder_form_keeps_empty_fields_empty_and_needs_no_address() {
        let folder = Folder {
            path: "Client/Site".into(),
            user: Some("netops".into()),
            log: true,
            color: Some(HighlightColor::Red),
            ..Folder::default()
        };
        let mut f = HostForm::folder(&folder, "/home/u".into(), known_hosts());
        assert_eq!(f.auth, AuthChoice::Inherit);
        assert_eq!(f.inherit_from().as_deref(), Some("Client"));
        assert!(f.errors().is_empty(), "ni nom ni adresse pour un dossier");
        assert_eq!(f.to_folder().unwrap(), folder);
        f.user.clear();
        let _ = f.update(FormMessage::Color(None));
        let saved = match f.update(FormMessage::Save) {
            FormAction::SaveFolder(folder) => *folder,
            _ => panic!("un dossier s'enregistre comme dossier"),
        };
        assert_eq!((saved.user, saved.auth, saved.color), (None, None, None));
    }

    #[test]
    fn a_host_may_leave_its_user_empty_only_if_a_folder_gives_one() {
        let mut f = form();
        f.user.clear();
        f.group = " Client / Site ".into();
        assert!(f.errors().user.is_some());
        f.inherited.user = Some("netops".into());
        assert!(f.errors().is_empty());
        let host = f.to_host().unwrap();
        assert_eq!(host.user, "", "l'utilisateur reste hérité");
        assert_eq!(host.group.as_deref(), Some("Client/Site"));
    }
}
