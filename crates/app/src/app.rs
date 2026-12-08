//! Coque de l'application : onglet d'accueil (hôtes), onglets de session, barre de statut.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::canvas::Canvas;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Size, Subscription, Task, clipboard, time, window};
use sshrust_core::known_hosts::{self, HostKeyStatus};
use sshrust_core::{Host, HostAuth, HostKeyPolicy, HostStore, PublicKey, Zeroizing};
use sshrust_terminal::{CellMetrics, TerminalEvent, TerminalView};

use crate::form::{FormAction, FormMessage, HostForm};
use crate::locking::{
    self, CreateVault, LockScreen, SaveQueue, UNLOCK_INPUT, VaultMessage, VaultState,
};
use crate::session::{self, Connection, SecretSlot, SessionEvent, TabId};
use crate::settings::{self, Settings, ThemeChoice};
use crate::settings_view::{SettingsMsg, SettingsPage};
use crate::sftp_session::{self, Direction, SftpEvent};
use crate::sftp_tab::{SftpAction, SftpMsg, SftpState, SftpTab};
use crate::storage::{self, Paths};
use crate::tab::{KeyOutcome, Tab, TabState};
use crate::theme::Theme;
use crate::{fonts, ui};

/// Taille initiale de la fenêtre.
pub const WINDOW: Size = Size::new(1440.0, 900.0);

/// Identifiant du champ de la modale de secret (pour lui donner le focus).
pub(crate) const SECRET_INPUT: &str = "secret-input";

/// Secret demandé à la connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Password,
    Passphrase,
}

pub struct SecretPrompt {
    pub host_id: u64,
    pub kind: SecretKind,
    pub value: Zeroizing<String>,
    pub remember: bool,
    /// Enregistrer aussi dans le coffre (s'il est ouvert).
    pub save_to_vault: bool,
    /// Reconnexion d'un onglet existant (au lieu d'en ouvrir un nouveau).
    pub reconnect_tab: Option<TabId>,
}

/// Onglet fermé dont la tâche envoie encore la déconnexion SSH propre : son abonnement est
/// gardé vivant jusqu'à l'accusé de réception (ou `CLOSE_GRACE`).
struct Closing {
    id: TabId,
    kind: TabKind,
    connection: Connection,
    secret: SecretSlot,
    deadline: Instant,
}

/// Type d'onglet ouvert pour un hôte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Terminal,
    Sftp,
}

/// Délai maximal accordé à une déconnexion propre.
const CLOSE_GRACE: Duration = Duration::from_secs(5);

pub enum Modal {
    Secret(SecretPrompt),
    ConfirmDelete(u64),
    /// SFTP : la destination existe, l'écraser ?
    ConfirmOverwrite {
        tab: TabId,
        direction: Direction,
        local: PathBuf,
        remote: String,
    },
    /// Première connexion : confirmer la clé d'hôte (écran 4 de la spécification).
    HostKeyUnknown {
        host_id: u64,
        key: PublicKey,
        fingerprint: String,
        key_type: String,
        other_types: bool,
    },
    /// Clé modifiée : écran BLOQUANT, sans acceptation possible (écran 13).
    HostKeyChanged {
        host_id: u64,
        fingerprint: String,
        /// Comment retirer l'ancienne clé si le changement est légitime.
        removal: String,
        /// Nouvelle clé, si l'ancienne est dans un fichier de SSHRUST (remplacement possible
        /// après confirmation) ; `None` si elle est dans un fichier en lecture seule.
        replacement: Option<PublicKey>,
        /// Nom de l'hôte retapé par l'utilisateur pour confirmer le remplacement.
        confirm: String,
    },
}

pub struct App {
    pub(crate) theme: Theme,
    pub(crate) metrics: CellMetrics,
    /// Police du terminal choisie dans les réglages.
    pub(crate) terminal_font: iced::Font,
    pub(crate) settings_page: Option<SettingsPage>,
    /// La page Réglages remplace l'accueil quand aucun onglet n'est actif.
    pub(crate) show_settings: bool,
    window: Size,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) sftp_tabs: Vec<SftpTab>,
    /// Type d'onglet à ouvrir à la fin du parcours de connexion de chaque hôte.
    opening: HashMap<u64, TabKind>,
    /// Onglet affiché ; `None` = accueil.
    pub(crate) active: Option<TabId>,
    pub(crate) next_id: TabId,
    pub(crate) search: String,
    pub(crate) paths: Option<Paths>,
    /// Hôtes enregistrés, ou message d'erreur si le fichier est illisible (il n'est alors
    /// jamais réécrit).
    pub(crate) store: Result<HostStore, String>,
    pub(crate) selected: Option<u64>,
    pub(crate) collapsed: HashSet<String>,
    /// Hôte dont le menu contextuel est ouvert.
    pub(crate) menu: Option<u64>,
    pub(crate) form: Option<HostForm>,
    pub(crate) modal: Option<Modal>,
    /// Message affiché en haut de l'accueil (texte, erreur ?).
    pub(crate) notice: Option<(String, bool)>,
    /// Secrets mémorisés « pour cette session » (en mémoire seulement, effacés à la sortie).
    pub(crate) remembered: HashMap<u64, Zeroizing<String>>,
    /// Hôtes dont la clé est en cours de vérification (évite les doubles connexions).
    probing: HashSet<u64>,
    pub(crate) vault: VaultState,
    pub(crate) lock_screen: Option<LockScreen>,
    pub(crate) create_vault: Option<CreateVault>,
    pub(crate) save_queue: SaveQueue,
    /// Dernière activité (touche, clic, molette) et délai de verrouillage automatique.
    pub(crate) last_activity: Instant,
    closing: Vec<Closing>,
    /// `None` = verrouillage automatique désactivé.
    pub(crate) auto_lock_after: Option<Duration>,
    pub(crate) settings: Settings,
    settings_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Session((TabId, SessionEvent)),
    Terminal(TabId, TerminalEvent),
    Key(keyboard::Event),
    Paste(TabId, Option<String>),
    Resized(Size),
    ShowHome,
    OpenSettings,
    Settings(SettingsMsg),
    Select(TabId),
    Close(TabId),
    Tick,
    // Accueil
    Search(String),
    SelectHost(u64),
    OpenHost(u64),
    HostMenu(u64),
    CloseMenu,
    NewHost,
    EditHost(u64),
    DuplicateHost(u64),
    AskDelete(u64),
    ConfirmDelete,
    ImportSshConfig,
    ToggleGroup(String),
    DismissNotice,
    Form(FormMessage),
    // Modale de secret
    SecretInput(String),
    SecretRemember(bool),
    SecretSubmit,
    CancelModal,
    // Clé d'hôte
    HostKeyProbed(u64, Result<PublicKey, String>),
    AcceptHostKey,
    ReplaceConfirm(String),
    ReplaceHostKey,
    // Coffre
    Vault(VaultMessage),
    SecretSaveToVault(bool),
    // Verrouillage automatique
    Activity,
    LockTick(Instant),
    // Fiabilité
    Reconnect(TabId),
    // SFTP
    OpenSftp(u64),
    SftpSession((TabId, SftpEvent)),
    Sftp(TabId, SftpMsg),
    ConfirmOverwrite,
    RetryTick(Instant),
    /// Mode capture : la scène `0` a été capturée (ou la fenêtre est introuvable).
    Captured(usize, Option<window::Screenshot>),
}

impl App {
    pub fn new() -> Self {
        let paths = Paths::detect();
        let settings_path = paths
            .as_ref()
            .map(|p| settings::settings_path(&p.hosts_file));
        let settings = settings_path
            .as_deref()
            .map(Settings::load)
            .unwrap_or_default();
        Self::with(paths, settings, settings_path)
    }

    /// Construction à partir de chemins et de réglages donnés (application normale, ou
    /// démonstration du mode capture, qui n'utilise aucun fichier réel).
    pub(crate) fn with(
        paths: Option<Paths>,
        settings: Settings,
        settings_path: Option<PathBuf>,
    ) -> Self {
        let theme = Theme::from_choice(settings.theme);
        let metrics = fonts::terminal_metrics(f32::from(settings.terminal_font_size));
        let store = match &paths {
            Some(paths) => HostStore::load(&paths.hosts_file).map_err(|e| e.to_string()),
            None => {
                Err("dossier personnel introuvable : impossible d'enregistrer les hôtes".into())
            }
        };
        // Coffre existant : écran de verrouillage dès le démarrage (contournable à ce stade).
        let (vault, lock_screen) = match &paths {
            Some(p) if sshrust_vault::Vault::exists(&p.vault_file) => {
                (VaultState::Locked, Some(LockScreen::new(true)))
            }
            _ => (VaultState::Absent, None),
        };
        Self {
            theme,
            metrics,
            terminal_font: fonts::MONO,
            settings_page: None,
            show_settings: false,
            window: WINDOW,
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            search: String::new(),
            paths,
            store,
            selected: None,
            collapsed: HashSet::new(),
            menu: None,
            form: None,
            modal: None,
            notice: None,
            remembered: HashMap::new(),
            probing: HashSet::new(),
            vault,
            lock_screen,
            create_vault: None,
            save_queue: SaveQueue::default(),
            last_activity: Instant::now(),
            closing: Vec::new(),
            sftp_tabs: Vec::new(),
            opening: HashMap::new(),
            auto_lock_after: locking::auto_lock_after(settings.auto_lock()),
            settings,
            settings_path,
        }
    }

    fn ids(&self) -> Vec<TabId> {
        self.tabs
            .iter()
            .map(|t| t.id)
            .chain(self.sftp_tabs.iter().map(|t| t.id))
            .collect()
    }

    fn sftp_tab_mut(&mut self, id: TabId) -> Option<&mut SftpTab> {
        self.sftp_tabs.iter_mut().find(|t| t.id == id)
    }

    fn active_sftp(&self) -> Option<&SftpTab> {
        self.active
            .and_then(|id| self.sftp_tabs.iter().find(|t| t.id == id))
    }

    /// Ouvre un onglet du type demandé au terme du parcours de connexion.
    fn connect_as(&mut self, host_id: u64, kind: TabKind) -> Task<Message> {
        self.opening.insert(host_id, kind);
        self.connect(host_id)
    }

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.active
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
    }

    fn grid(&self) -> (usize, usize) {
        terminal_grid(self.window, &self.theme, &self.metrics)
    }

    pub(crate) fn host(&self, id: u64) -> Option<&Host> {
        self.store.as_ref().ok()?.get(id)
    }

    /// Vrai si une session connectée existe pour cet hôte (pastille verte).
    pub(crate) fn host_online(&self, id: u64) -> bool {
        self.tabs
            .iter()
            .any(|t| t.connection.host_id == id && t.is_connected())
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), false));
    }

    pub(crate) fn error(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), true));
    }

    /// Enregistre la liste d'hôtes ; renvoie l'erreur lisible en cas d'échec.
    fn save_store(&mut self) -> Result<(), String> {
        match &self.store {
            Ok(store) => store.save().map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        }
    }

    /// Ouvre une session vers un hôte : vérifie l'empreinte approuvée, puis demande le secret
    /// si nécessaire (sauf s'il a été mémorisé pour cette session).
    fn connect(&mut self, host_id: u64) -> Task<Message> {
        let Some(host) = self.host(host_id).cloned() else {
            return Task::none();
        };
        // Lecture de la clé d'hôte AVANT tout : elle est vérifiée (et au besoin confirmée)
        // sans que le secret soit demandé ni envoyé. La session revérifie ensuite la clé.
        if !self.probing.insert(host_id) {
            return Task::none();
        }
        self.info(format!(
            "Vérification de la clé d'hôte de « {} »…",
            host.name
        ));
        let (address, port) = (host.address.clone(), host.port);
        Task::perform(
            async move {
                sshrust_core::probe_host_key(&address, port)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |result| Message::HostKeyProbed(host_id, result),
        )
    }

    /// Décide quoi faire de la clé lue : continuer, demander confirmation ou bloquer.
    fn on_host_key(&mut self, host_id: u64, result: Result<PublicKey, String>) -> Task<Message> {
        self.probing.remove(&host_id);
        let (Some(host), Some(paths)) = (self.host(host_id).cloned(), self.paths.clone()) else {
            return Task::none();
        };
        let key = match result {
            Ok(key) => key,
            Err(e) => {
                self.error(format!("« {} » : {e}", host.name));
                return Task::none();
            }
        };
        let known = paths.known_hosts();
        let fingerprint = known_hosts::fingerprint(&key);
        let status = match known.check(&host.address, host.port, &key) {
            Ok(status) => status,
            Err(e) => {
                self.error(e.to_string());
                return Task::none();
            }
        };
        match status {
            HostKeyStatus::Known => self.continue_connect(host_id),
            HostKeyStatus::Changed { file } => {
                self.notice = None;
                let replaceable = file.as_path() == known.own_file();
                self.modal = Some(Modal::HostKeyChanged {
                    host_id,
                    fingerprint,
                    removal: format!(
                        "Ancienne clé enregistrée dans {}. Pour la retirer :\n{}",
                        file.display(),
                        known_hosts::removal_command(&host.address, host.port, &file)
                    ),
                    replacement: replaceable.then_some(key),
                    confirm: String::new(),
                });
                Task::none()
            }
            // Migration de l'étape 4 : l'empreinte avait été approuvée dans `hosts.toml`.
            HostKeyStatus::Unknown { .. } if host.fingerprint.as_deref() == Some(&fingerprint) => {
                if let Err(e) = known.learn(&host.address, host.port, &key) {
                    self.error(e.to_string());
                    return Task::none();
                }
                self.clear_legacy_fingerprint(host_id);
                self.continue_connect(host_id)
            }
            HostKeyStatus::Unknown { .. } if host.fingerprint.is_some() => {
                self.notice = None;
                self.modal = Some(Modal::HostKeyChanged {
                    host_id,
                    fingerprint,
                    removal: "L'empreinte approuvée avant la mise à jour de SSHRUST (hosts.toml) \
                              est différente."
                        .into(),
                    replacement: Some(key),
                    confirm: String::new(),
                });
                Task::none()
            }
            HostKeyStatus::Unknown { other_types } => {
                self.notice = None;
                self.modal = Some(Modal::HostKeyUnknown {
                    host_id,
                    key_type: known_hosts::key_type(&key),
                    key,
                    fingerprint,
                    other_types,
                });
                Task::none()
            }
        }
    }

    /// Remplacement VOLONTAIRE d'une clé modifiée : seulement si l'ancienne clé est dans un
    /// fichier de SSHRUST et si le nom de l'hôte a été retapé exactement.
    fn replace_host_key(&mut self) -> Task<Message> {
        let Some(Modal::HostKeyChanged {
            host_id,
            replacement: Some(key),
            confirm,
            ..
        }) = &self.modal
        else {
            return Task::none();
        };
        let (host_id, key) = (*host_id, key.clone());
        let (Some(host), Some(paths)) = (self.host(host_id).cloned(), self.paths.clone()) else {
            return Task::none();
        };
        if !replace_confirmed(confirm, &host.name) {
            return Task::none();
        }
        self.modal = None;
        let known = paths.known_hosts();
        if let Err(e) = known.replace(&host.address, host.port, &key) {
            self.error(e.to_string());
            return Task::none();
        }
        self.clear_legacy_fingerprint(host_id);
        match known.check(&host.address, host.port, &key) {
            Ok(HostKeyStatus::Known) => self.continue_connect(host_id),
            Ok(_) => {
                self.error(format!(
                    "« {} » : une autre clé reste enregistrée (fichier en lecture seule) ; \
                     connexion toujours bloquée.",
                    host.name
                ));
                Task::none()
            }
            Err(e) => {
                self.error(e.to_string());
                Task::none()
            }
        }
    }

    /// L'ancienne empreinte (`hosts.toml`) est désormais dans `known_hosts` : on l'efface.
    fn clear_legacy_fingerprint(&mut self, host_id: u64) {
        let updated = self.host(host_id).cloned().map(|mut host| {
            host.fingerprint = None;
            host
        });
        if let (Some(host), Ok(store)) = (updated, &mut self.store) {
            store.upsert(host);
            if let Err(e) = self.save_store() {
                self.error(e);
            }
        }
    }

    /// Suite de la connexion une fois la clé d'hôte reconnue : secret éventuel, puis onglet.
    fn continue_connect(&mut self, host_id: u64) -> Task<Message> {
        let Some(host) = self.host(host_id).cloned() else {
            return Task::none();
        };
        self.notice = None;
        let kind = match &host.auth {
            HostAuth::Password => Some(SecretKind::Password),
            HostAuth::Key { path } => match sshrust_core::key_needs_passphrase(path) {
                Ok(true) => Some(SecretKind::Passphrase),
                Ok(false) => None,
                Err(e) => {
                    self.error(format!("« {} » : {e}", host.name));
                    return Task::none();
                }
            },
            // L'agent signe à notre place : aucun secret à demander.
            HostAuth::Agent => None,
        };
        match kind {
            None => self.open_tab(&host, None),
            Some(_) if self.vault_contains(host_id) => {
                let secret = self.vault_secret(host_id);
                self.open_tab(&host, secret);
            }
            Some(_) if self.remembered.contains_key(&host_id) => {
                let secret = self.remembered.get(&host_id).cloned();
                self.open_tab(&host, secret);
            }
            Some(kind) => {
                self.modal = Some(Modal::Secret(SecretPrompt {
                    host_id,
                    kind,
                    value: Zeroizing::new(String::new()),
                    remember: false,
                    save_to_vault: false,
                    reconnect_tab: None,
                }));
                return iced::widget::operation::focus(SECRET_INPUT);
            }
        }
        Task::none()
    }

    fn open_tab(&mut self, host: &Host, secret: Option<Zeroizing<String>>) {
        let Some(paths) = &self.paths else {
            return;
        };
        let target = host.target(HostKeyPolicy::KnownHosts(paths.known_hosts()));
        let connection = Connection {
            host_id: host.id,
            target,
            auth: host.auth.clone(),
        };
        let id = self.next_id;
        self.next_id += 1;
        self.active = Some(id);
        self.notice = None;
        if self.opening.remove(&host.id) == Some(TabKind::Sftp) {
            let home = paths.home.clone();
            self.sftp_tabs.push(SftpTab::new(
                id,
                format!("SFTP · {}", host.name),
                connection,
                SecretSlot::new(secret),
                &home,
            ));
            return;
        }
        self.tabs.push(Tab::new(
            id,
            host.name.clone(),
            connection,
            SecretSlot::new(secret),
            self.grid(),
            self.theme.terminal_palette(),
        ));
        self.active = Some(id);
        self.notice = None;
    }

    fn close(&mut self, id: TabId) {
        let ids = self.ids();
        if let Some(tab) = self.sftp_tabs.iter().find(|t| t.id == id) {
            tab.close();
            if tab.is_connected() {
                self.closing.push(Closing {
                    id,
                    kind: TabKind::Sftp,
                    connection: tab.connection.clone(),
                    secret: tab.secret.clone(),
                    deadline: Instant::now() + CLOSE_GRACE,
                });
            }
        }
        self.sftp_tabs.retain(|t| t.id != id);
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
            tab.close();
            // Session active : on garde son abonnement le temps de la déconnexion propre.
            if tab.is_connected() {
                self.closing.push(Closing {
                    id,
                    kind: TabKind::Terminal,
                    connection: tab.connection.clone(),
                    secret: tab.secret.clone(),
                    deadline: Instant::now() + CLOSE_GRACE,
                });
            }
        }
        if self.active == Some(id) {
            self.active = neighbour_after_close(&ids, id);
        }
        self.tabs.retain(|t| t.id != id);
    }

    /// Secret utilisable SANS rien demander (coffre ouvert, mémorisé pour la session, clé non
    /// chiffrée, agent) : `Some(secret)` ; `None` s'il faudrait demander à l'utilisateur.
    fn secret_without_prompt(&self, host_id: u64) -> Option<Option<Zeroizing<String>>> {
        let host = self.host(host_id)?;
        let stored = || {
            self.vault_secret(host_id)
                .or_else(|| self.remembered.get(&host_id).cloned())
        };
        match &host.auth {
            HostAuth::Password => stored().map(Some),
            HostAuth::Key { path } => match sshrust_core::key_needs_passphrase(path) {
                Ok(false) => Some(None),
                Ok(true) => stored().map(Some),
                Err(_) => None,
            },
            HostAuth::Agent => Some(None),
        }
    }

    /// « Reconnecter » (bandeau) : tout de suite si le secret est disponible, sinon on le
    /// demande, puis l'onglet est relancé sur place.
    fn reconnect(&mut self, id: TabId) -> Task<Message> {
        let Some(host_id) = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.connection.host_id)
            .or_else(|| {
                self.sftp_tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.connection.host_id)
            })
        else {
            return Task::none();
        };
        if let Some(secret) = self.secret_without_prompt(host_id) {
            self.restart_tab(id, secret);
            return Task::none();
        }
        let kind = match self.host(host_id).map(|h| &h.auth) {
            Some(HostAuth::Password) => SecretKind::Password,
            Some(HostAuth::Key { .. }) => SecretKind::Passphrase,
            _ => return Task::none(),
        };
        self.modal = Some(Modal::Secret(SecretPrompt {
            host_id,
            kind,
            value: Zeroizing::new(String::new()),
            remember: false,
            save_to_vault: false,
            reconnect_tab: Some(id),
        }));
        iced::widget::operation::focus(SECRET_INPUT)
    }

    /// Relance sur place un onglet de session ou SFTP.
    fn restart_tab(&mut self, id: TabId, secret: Option<Zeroizing<String>>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.restart(secret, false);
        } else if let Some(tab) = self.sftp_tab_mut(id) {
            tab.restart(secret);
        }
    }

    /// Essais automatiques arrivés à échéance, et déconnexions propres trop longues.
    fn retry_tick(&mut self, now: Instant) {
        self.closing.retain(|c| c.deadline > now);
        let due: Vec<(TabId, u64)> = self
            .tabs
            .iter()
            .filter(|t| t.retry.is_some_and(|r| r.at <= now))
            .map(|t| (t.id, t.connection.host_id))
            .collect();
        for (id, host_id) in due {
            let secret = self.secret_without_prompt(host_id);
            if let Some(tab) = self.tab_mut(id) {
                match secret {
                    Some(secret) => tab.restart(secret, true),
                    // Le secret n'est plus disponible (coffre verrouillé…) : reconnexion manuelle.
                    None => tab.retry = None,
                }
            }
        }
    }

    fn on_session(&mut self, id: TabId, event: SessionEvent) {
        // Onglet déjà fermé : on attend seulement l'accusé de la déconnexion propre.
        if self.closing.iter().any(|c| c.id == id) {
            if matches!(
                event,
                SessionEvent::Closed(..) | SessionEvent::Failed { .. }
            ) {
                self.closing.retain(|c| c.id != id);
            }
            return;
        }
        let ready = matches!(event, SessionEvent::Ready(_));
        let hard_failure = matches!(
            event,
            SessionEvent::Failed {
                retryable: false,
                ..
            }
        );
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let host_id = tab.connection.host_id;
        let auto = tab.wants_auto_reconnect(&event);
        let can_auto = auto && self.secret_without_prompt(host_id).is_some();
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.on_session(event);
        if can_auto {
            tab.schedule_retry(Instant::now());
        } else if auto {
            tab.retry = None;
        }
        if ready {
            if let Ok(store) = &mut self.store {
                store.touch(host_id, storage::now_secs());
            }
            if let Err(e) = self.save_store() {
                self.error(e);
            }
        }
        // Un secret mémorisé refusé ne doit pas être réessayé en boucle (une panne réseau,
        // elle, ne remet pas le secret en cause).
        if hard_failure {
            self.remembered.remove(&host_id);
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Session((id, event)) => self.on_session(id, event),
            Message::Terminal(id, event) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.terminal_event(event);
                }
            }
            Message::Key(keyboard::Event::KeyPressed {
                key,
                modified_key,
                location,
                modifiers,
                text,
                ..
            }) => return self.key(&key, &modified_key, location, modifiers, text.as_deref()),
            Message::Key(_) => {}
            Message::Paste(id, Some(text)) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.paste(&text);
                }
            }
            Message::Paste(_, None) => {}
            Message::Resized(size) => {
                self.window = size;
                let grid = self.grid();
                for tab in &mut self.tabs {
                    tab.resize(grid);
                }
            }
            Message::ShowHome => {
                self.active = None;
                self.show_settings = false;
            }
            Message::OpenSettings => return self.open_settings(),
            Message::Settings(message) => return self.settings_update(message),
            Message::Select(id) => self.active = Some(id),
            Message::Close(id) => self.close(id),
            // Seul effet : redessiner (durée de session dans la barre de statut).
            Message::Tick => {}
            Message::Search(value) => self.search = value,
            Message::SelectHost(id) => {
                self.selected = Some(id);
                self.menu = None;
            }
            Message::OpenHost(id) => {
                self.selected = Some(id);
                self.menu = None;
                return self.connect_as(id, TabKind::Terminal);
            }
            Message::OpenSftp(id) => {
                self.menu = None;
                return self.connect_as(id, TabKind::Sftp);
            }
            Message::SftpSession((id, event)) => {
                if self.closing.iter().any(|c| c.id == id) {
                    if matches!(event, SftpEvent::Closed | SftpEvent::Failed { .. }) {
                        self.closing.retain(|c| c.id != id);
                    }
                    return Task::none();
                }
                if let Some(tab) = self.sftp_tab_mut(id) {
                    let action = tab.on_event(event);
                    self.sftp_action(id, action);
                }
            }
            Message::Sftp(id, message) => {
                if let Some(tab) = self.sftp_tab_mut(id) {
                    let action = tab.update(message);
                    self.sftp_action(id, action);
                }
            }
            Message::ConfirmOverwrite => {
                if let Some(Modal::ConfirmOverwrite {
                    tab,
                    direction,
                    local,
                    remote,
                }) = self.modal.take()
                    && let Some(tab) = self.sftp_tab_mut(tab)
                {
                    tab.start_transfer(direction, local, remote, true);
                }
            }
            Message::HostMenu(id) => {
                self.selected = Some(id);
                self.menu = Some(id);
            }
            Message::CloseMenu => self.menu = None,
            Message::NewHost => {
                if let Some(paths) = &self.paths {
                    self.form = Some(HostForm::new(
                        paths.home.clone(),
                        &storage::default_user(),
                        paths.known_hosts(),
                    ));
                }
                self.menu = None;
            }
            Message::EditHost(id) => {
                if let (Some(host), Some(paths)) = (self.host(id), &self.paths) {
                    self.form = Some(HostForm::edit(
                        host,
                        paths.home.clone(),
                        paths.known_hosts(),
                    ));
                }
                self.menu = None;
            }
            Message::DuplicateHost(id) => {
                self.menu = None;
                let copy = self.store.as_mut().ok().and_then(|s| s.duplicate(id));
                if let Some(copy) = copy {
                    self.selected = Some(copy);
                    match self.save_store() {
                        Ok(()) => self.info("Hôte dupliqué."),
                        Err(e) => self.error(e),
                    }
                }
            }
            Message::AskDelete(id) => {
                self.menu = None;
                self.modal = Some(Modal::ConfirmDelete(id));
            }
            Message::ConfirmDelete => {
                if let Some(Modal::ConfirmDelete(id)) = self.modal.take() {
                    let removed = self.store.as_mut().ok().and_then(|s| s.remove(id));
                    if let Some(host) = removed {
                        self.selected = None;
                        match self.save_store() {
                            Ok(()) => self.info(format!("« {} » supprimé.", host.name)),
                            Err(e) => self.error(e),
                        }
                        return self.forget_secret(id);
                    }
                }
            }
            Message::ImportSshConfig => self.import_ssh_config(),
            Message::ToggleGroup(group) => {
                if !self.collapsed.remove(&group) {
                    self.collapsed.insert(group);
                }
            }
            Message::DismissNotice => self.notice = None,
            Message::Form(message) => return self.form_message(message),
            Message::SecretInput(value) => {
                if let Some(Modal::Secret(prompt)) = &mut self.modal {
                    prompt.value = Zeroizing::new(value);
                }
            }
            Message::SecretRemember(remember) => {
                if let Some(Modal::Secret(prompt)) = &mut self.modal {
                    prompt.remember = remember;
                }
            }
            Message::SecretSubmit => {
                if let Some(Modal::Secret(prompt)) = self.modal.take() {
                    let SecretPrompt {
                        host_id,
                        value,
                        remember,
                        save_to_vault,
                        reconnect_tab,
                        ..
                    } = prompt;
                    if remember {
                        self.remembered.insert(host_id, value.clone());
                    }
                    let saved = if save_to_vault {
                        self.store_secret(host_id, value.clone())
                    } else {
                        Task::none()
                    };
                    match reconnect_tab {
                        Some(id) => self.restart_tab(id, Some(value)),
                        None => {
                            if let Some(host) = self.host(host_id).cloned() {
                                self.open_tab(&host, Some(value));
                            }
                        }
                    }
                    return saved;
                }
            }
            Message::CancelModal => self.modal = None,
            Message::HostKeyProbed(host_id, result) => return self.on_host_key(host_id, result),
            Message::ReplaceConfirm(value) => {
                if let Some(Modal::HostKeyChanged { confirm, .. }) = &mut self.modal {
                    *confirm = value;
                }
            }
            Message::ReplaceHostKey => return self.replace_host_key(),
            Message::Vault(message) => return self.vault_update(message),
            Message::Activity => self.last_activity = Instant::now(),
            Message::Reconnect(id) => return self.reconnect(id),
            Message::RetryTick(now) => self.retry_tick(now),
            Message::Captured(index, shot) => {
                if let Some(dir) = crate::capture::requested_dir() {
                    return self.captured(index, shot, &dir);
                }
            }
            Message::LockTick(now) => {
                if self.can_lock()
                    && let Some(after) = self.auto_lock_after
                    && locking::should_lock(self.last_activity, now, after)
                {
                    return self.lock();
                }
            }
            Message::SecretSaveToVault(save) => {
                if let Some(Modal::Secret(prompt)) = &mut self.modal {
                    prompt.save_to_vault = save;
                }
            }
            Message::AcceptHostKey => {
                if let Some(Modal::HostKeyUnknown { host_id, key, .. }) = self.modal.take() {
                    let (Some(host), Some(paths)) = (self.host(host_id), &self.paths) else {
                        return Task::none();
                    };
                    let learned = paths.known_hosts().learn(&host.address, host.port, &key);
                    return match learned {
                        Ok(()) => self.continue_connect(host_id),
                        Err(e) => {
                            self.error(e.to_string());
                            Task::none()
                        }
                    };
                }
            }
        }
        Task::none()
    }

    fn form_message(&mut self, message: FormMessage) -> Task<Message> {
        let Some(form) = &mut self.form else {
            return Task::none();
        };
        match form.update(message) {
            FormAction::None => {}
            FormAction::Run(task) => return task.map(Message::Form),
            FormAction::Cancel => self.form = None,
            FormAction::Save(host) => {
                let Ok(store) = &mut self.store else {
                    return Task::none();
                };
                let name = host.name.clone();
                let id = store.upsert(host);
                match self.save_store() {
                    Ok(()) => {
                        self.form = None;
                        self.selected = Some(id);
                        self.info(format!("« {name} » enregistré."));
                    }
                    Err(e) => {
                        if let Some(form) = &mut self.form {
                            form.save_error = Some(e);
                        }
                    }
                }
            }
        }
        Task::none()
    }

    fn import_ssh_config(&mut self) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        // Cas courant (pas de configuration SSH) : un message clair, pas une erreur système.
        if !paths.ssh_config.is_file() {
            return self.info(format!(
                "Aucun fichier {} : rien à importer.",
                paths.ssh_config.display()
            ));
        }
        let hosts = match sshrust_core::import_ssh_config(
            &paths.ssh_config,
            &paths.home,
            &storage::default_user(),
        ) {
            Ok(hosts) => hosts,
            Err(e) => return self.error(e.to_string()),
        };
        let Ok(store) = &mut self.store else {
            return;
        };
        let found = hosts.len();
        let added = store.import(hosts);
        match self.save_store() {
            Ok(()) => self.info(format!(
                "{added} hôte(s) importé(s) depuis ~/.ssh/config ({found} trouvé(s)). \
                 Testez la connexion de chacun pour approuver son empreinte."
            )),
            Err(e) => self.error(e),
        }
    }

    fn key(
        &mut self,
        key: &Key,
        modified_key: &Key,
        location: keyboard::Location,
        modifiers: keyboard::Modifiers,
        text: Option<&str>,
    ) -> Task<Message> {
        let is = |c: &str| matches!(key, Key::Character(k) if k.eq_ignore_ascii_case(c));
        let ctrl_shift = modifiers.control() && modifiers.shift();

        // Verrouillé : AUCUNE touche n'atteint les sessions ni les raccourcis.
        if self.lock_screen.is_some() {
            return Task::none();
        }
        if self.create_vault.is_some() {
            if *key == Key::Named(Named::Escape) {
                return self.vault_update(VaultMessage::CancelCreate);
            }
            return Task::none();
        }
        // Modale ouverte : seul Échap est traité (le champ capte le reste).
        if self.modal.is_some() {
            if *key == Key::Named(Named::Escape) {
                self.modal = None;
            }
            return Task::none();
        }
        // Raccourcis de la coque, choisis pour ne rien prendre au shell.
        if ctrl_shift && is("l") {
            if self.can_lock() {
                return self.lock();
            }
            self.error("Créez d'abord un coffre (barre du bas) pour pouvoir verrouiller.");
            return Task::none();
        }
        if ctrl_shift && is("t") {
            // Nouvel onglet = choisir un hôte sur l'accueil.
            self.active = None;
            self.show_settings = false;
            return Task::none();
        }
        if ctrl_shift && is("w") {
            if let Some(id) = self.active {
                self.close(id);
            }
            return Task::none();
        }
        if modifiers.control() && *key == Key::Named(Named::Tab) {
            self.active = cycle(self.active, &self.ids(), !modifiers.shift());
            return Task::none();
        }

        let Some(id) = self.active else {
            return self.home_key(key);
        };
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        match tab.key(key, modified_key, location, modifiers, text) {
            KeyOutcome::Handled => Task::none(),
            KeyOutcome::Copy(text) => clipboard::write(text),
            KeyOutcome::Paste => clipboard::read().map(move |text| Message::Paste(id, text)),
        }
    }

    /// Navigation au clavier dans la liste d'hôtes.
    fn home_key(&mut self, key: &Key) -> Task<Message> {
        if self.form.is_some() {
            return Task::none();
        }
        let visible: Vec<u64> = self.visible_hosts().iter().map(|h| h.id).collect();
        let index = self
            .selected
            .and_then(|id| visible.iter().position(|&v| v == id));
        match key {
            Key::Named(Named::ArrowDown) => {
                let next = index.map_or(0, |i| (i + 1).min(visible.len().saturating_sub(1)));
                self.selected = visible.get(next).copied();
            }
            Key::Named(Named::ArrowUp) => {
                let next = index.map_or(0, |i| i.saturating_sub(1));
                self.selected = visible.get(next).copied();
            }
            Key::Named(Named::Enter) => {
                if let Some(id) = self.selected {
                    return self.connect(id);
                }
            }
            Key::Named(Named::Delete) => {
                if let Some(id) = self.selected {
                    self.modal = Some(Modal::ConfirmDelete(id));
                }
            }
            Key::Named(Named::Escape) => self.menu = None,
            _ => {}
        }
        Task::none()
    }

    /// Enregistre les réglages (erreur affichée en bandeau, jamais bloquante).
    pub(crate) fn save_settings(&mut self) {
        if let Some(path) = &self.settings_path
            && let Err(e) = self.settings.save(path)
        {
            self.error(format!("réglages non enregistrés : {e}"));
        }
    }

    /// Applique une police de terminal mesurée : grille recalculée, onglets redimensionnés
    /// (et nouvelle taille envoyée aux serveurs), réglage enregistré.
    pub(crate) fn apply_terminal_font(&mut self, family: &str, size: u16, metrics: CellMetrics) {
        self.settings.terminal_font = family.to_owned();
        self.settings.terminal_font_size = size;
        self.terminal_font = fonts::font_for(family);
        self.metrics = metrics;
        let grid = self.grid();
        for tab in &mut self.tabs {
            tab.resize(grid);
        }
        self.save_settings();
    }

    /// Change de thème immédiatement, terminaux ouverts compris.
    pub(crate) fn set_theme(&mut self, choice: ThemeChoice) {
        self.settings.theme = choice;
        self.theme = Theme::from_choice(choice);
        let palette = self.theme.terminal_palette();
        for tab in &mut self.tabs {
            tab.set_palette(palette);
        }
        self.save_settings();
    }

    /// Suite d'une action d'onglet SFTP (confirmation d'écrasement).
    fn sftp_action(&mut self, tab: TabId, action: SftpAction) {
        if let SftpAction::ConfirmOverwrite {
            direction,
            local,
            remote,
        } = action
        {
            self.modal = Some(Modal::ConfirmOverwrite {
                tab,
                direction,
                local,
                remote,
            });
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let body = match (self.active_tab(), self.active_sftp()) {
            (Some(tab), _) => self.session_view(tab),
            (None, Some(tab)) => self.sftp_view(tab),
            (None, None) if self.show_settings => self.settings_view(),
            (None, None) => self.home_view(),
        };
        let base: Element<'_, Message> = column![self.tab_bar(), body, self.status_bar()].into();
        let base = match &self.modal {
            Some(modal) => self.modal_view(base, modal),
            None => base,
        };
        self.vault_overlays(base)
    }

    /// Démarrage : focus sur le mot de passe maître si l'écran de verrouillage est affiché.
    pub fn boot() -> (Self, Task<Message>) {
        // Mode capture : démonstration sans aucun fichier réel, puis sortie.
        if crate::capture::requested_dir().is_some()
            && let Some(mut app) = Self::demo()
        {
            let task = app.capture_step(0);
            return (app, task);
        }
        let app = Self::new();
        let focus = if app.lock_screen.is_some() {
            iced::widget::operation::focus(UNLOCK_INPUT)
        } else {
            Task::none()
        };
        // Police système choisie précédemment : mesurée en arrière-plan au démarrage.
        let font = if app.settings.terminal_font == settings::DEFAULT_FONT {
            Task::none()
        } else {
            app.measure_font(
                app.settings.terminal_font.clone(),
                app.settings.terminal_font_size,
            )
        };
        (app, Task::batch([focus, font]))
    }

    fn tab_bar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let mut tabs = row![ui::tab(
            t,
            "Hôtes".into(),
            None,
            self.active.is_none() && !self.show_settings,
            Message::ShowHome,
            None,
        )]
        .spacing(t.spacing.x(0.5))
        .height(Length::Fill);
        for tab in &self.tabs {
            tabs = tabs.push(ui::tab(
                t,
                tab.title.clone(),
                Some(tab.status()),
                self.active == Some(tab.id),
                Message::Select(tab.id),
                Some(Message::Close(tab.id)),
            ));
        }
        for tab in &self.sftp_tabs {
            tabs = tabs.push(ui::tab(
                t,
                tab.title.clone(),
                Some(tab.status()),
                self.active == Some(tab.id),
                Message::Select(tab.id),
                Some(Message::Close(tab.id)),
            ));
        }
        tabs = tabs.push(
            container(ui::ghost_button(t, "+", Some(Message::ShowHome)))
                .height(Length::Fill)
                .align_y(Alignment::Center),
        );
        tabs = tabs.push(iced::widget::Space::new().width(Length::Fill));
        tabs = tabs.push(ui::tab(
            t,
            "Réglages".into(),
            None,
            self.active.is_none() && self.show_settings,
            Message::OpenSettings,
            None,
        ));
        container(tabs)
            .height(t.layout.tab_bar_height)
            .width(Length::Fill)
            .padding(iced::Padding {
                top: t.spacing.x(0.5),
                left: t.spacing.x(1.0),
                ..iced::Padding::ZERO
            })
            .style(move |_| ui::surface(t.colors.sidebar, None))
            .into()
    }

    fn session_view<'a>(&'a self, tab: &'a Tab) -> Element<'a, Message> {
        let t = &self.theme;
        let id = tab.id;
        let terminal = TerminalView::new(&tab.screen, self.metrics)
            .font(self.terminal_font)
            .on_event(move |event| Message::Terminal(id, event));
        let terminal = container(
            Canvas::new(terminal)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(t.layout.terminal_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| ui::surface(t.colors.terminal, None));
        match self.connection_banner(tab) {
            // Superposé : la grille du terminal (et sa taille côté serveur) ne bouge pas.
            Some(banner) => iced::widget::stack![terminal, banner].into(),
            None => terminal.into(),
        }
    }

    /// Onglet SFTP, avec un bandeau « Reconnecter » si la connexion a échoué.
    fn sftp_view<'a>(&'a self, tab: &'a SftpTab) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let id = tab.id;
        let content: Element<'a, Message> = tab.view(t).map(move |m| Message::Sftp(id, m));
        let SftpState::Failed(why) = &tab.state else {
            return content;
        };
        let radius = t.radius.md;
        let banner = container(
            row![
                ui::status_dot(t, ui::Status::Error),
                container(
                    iced::widget::column![
                        iced::widget::text("Connexion SFTP impossible")
                            .size(t.text.base)
                            .color(c.text),
                        iced::widget::text(why.as_str())
                            .size(t.text.sm)
                            .color(c.text_muted),
                    ]
                    .spacing(t.spacing.x(0.25))
                )
                .width(Length::Fill),
                ui::primary_button(t, "Reconnecter", Some(Message::Reconnect(id))),
                ui::ghost_button(t, "Fermer", Some(Message::Close(id))),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        )
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(c.error_tint)),
            border: iced::Border {
                color: c.error,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        iced::widget::stack![
            content,
            container(banner)
                .padding(t.spacing.x(2.0))
                .width(Length::Fill)
        ]
        .into()
    }

    /// Bandeau « connexion perdue » (écran 3 de la spécification) : raison, compte à rebours
    /// de la reconnexion automatique, « Reconnecter » et « Fermer ».
    fn connection_banner<'a>(&'a self, tab: &'a Tab) -> Option<Element<'a, Message>> {
        let t = &self.theme;
        let c = t.colors;
        let (title, detail) = match &tab.state {
            TabState::Lost(why) => ("Connexion perdue", why.as_str()),
            TabState::Failed(why) => ("Connexion impossible", why.as_str()),
            _ => return None,
        };
        let countdown = tab.retry.map(|retry| {
            let left = retry.at.saturating_duration_since(Instant::now()).as_secs() + 1;
            format!("Nouvel essai dans {left} s (essai {} sur 3)", retry.attempt)
        });
        let mut text_col = iced::widget::column![
            iced::widget::text(title).size(t.text.base).color(c.text),
            iced::widget::text(detail)
                .size(t.text.sm)
                .color(c.text_muted),
        ]
        .spacing(t.spacing.x(0.25));
        if let Some(countdown) = countdown {
            text_col = text_col.push(
                iced::widget::text(countdown)
                    .size(t.text.sm)
                    .color(c.warning),
            );
        }
        let radius = t.radius.md;
        let banner = container(
            row![
                ui::status_dot(t, ui::Status::Error),
                container(text_col).width(Length::Fill),
                ui::primary_button(t, "Reconnecter", Some(Message::Reconnect(tab.id))),
                ui::ghost_button(t, "Fermer", Some(Message::Close(tab.id))),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        )
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(c.error_tint)),
            border: iced::Border {
                color: c.error,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        Some(
            container(banner)
                .padding(t.spacing.x(2.0))
                .width(Length::Fill)
                .into(),
        )
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let left: Element<'_, Message> = match self.active_tab() {
            Some(tab) => {
                let detail = match (&tab.state, tab.uptime()) {
                    (_, Some(uptime)) => format_duration(uptime),
                    (TabState::Connecting, _) => "connexion…".into(),
                    (TabState::Exited(code), _) => format!("terminée ({code:?})"),
                    (TabState::Lost(_), _) => "connexion perdue".into(),
                    (TabState::Failed(_), _) => "erreur".into(),
                    _ => String::new(),
                };
                let sftp = Message::OpenSftp(tab.connection.host_id);
                row![
                    ui::status_dot(t, tab.status()),
                    ui::caption(t, tab.connection.label()),
                    ui::caption(t, detail),
                    ui::ghost_button(t, "Ouvrir SFTP", Some(sftp)),
                ]
                .spacing(t.spacing.x(1.0))
                .align_y(Alignment::Center)
                .into()
            }
            None if self.active_sftp().is_some() => {
                let tab = self.active_sftp().expect("vérifié");
                row![
                    ui::status_dot(t, tab.status()),
                    ui::caption(t, format!("SFTP · {}", tab.connection.label())),
                ]
                .spacing(t.spacing.x(1.0))
                .align_y(Alignment::Center)
                .into()
            }
            None => ui::caption(
                t,
                match self.tabs.len() {
                    0 => "Aucune session ouverte".to_owned(),
                    1 => "1 session ouverte".to_owned(),
                    n => format!("{n} sessions ouvertes"),
                },
            ),
        };
        let shortcuts = if self.active.is_some() {
            "Ctrl+Maj+T nouvel onglet · Ctrl+Maj+W fermer · Ctrl+Tab onglet suivant · Ctrl+Maj+L verrouiller"
        } else {
            "↑↓ choisir · Entrée se connecter · Suppr supprimer · Ctrl+Tab onglet suivant"
        };
        let right = row![self.vault_status(), ui::caption(t, shortcuts)]
            .spacing(t.spacing.x(2.0))
            .align_y(Alignment::Center);
        ui::status_bar(t, left, right.into())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions: Vec<_> = self
            .tabs
            .iter()
            // Onglets de démonstration (mode capture) : aucune connexion.
            .filter(|tab| !tab.demo)
            .map(|tab| {
                session::subscription(tab.id, tab.connection.clone(), tab.secret.clone())
                    .map(Message::Session)
            })
            .collect();
        subscriptions.push(keyboard::listen().map(Message::Key));
        subscriptions.push(window::resize_events().map(|(_, size)| Message::Resized(size)));
        // Verrouillage automatique : seulement si un coffre existe et que l'écran n'est pas
        // déjà verrouillé.
        if self.can_lock()
            && let Some(after) = self.auto_lock_after
        {
            subscriptions.push(iced::event::listen_with(locking::activity));
            subscriptions.push(time::every(locking::check_interval(after)).map(Message::LockTick));
        }
        // Horloge seulement quand une durée de session est affichée.
        if self.active_tab().is_some_and(|tab| tab.uptime().is_some()) {
            subscriptions.push(time::every(Duration::from_secs(1)).map(|_| Message::Tick));
        }
        // Déconnexions propres en cours : leurs abonnements restent vivants.
        for closing in &self.closing {
            let (id, connection, secret) = (
                closing.id,
                closing.connection.clone(),
                closing.secret.clone(),
            );
            subscriptions.push(match closing.kind {
                TabKind::Terminal => {
                    session::subscription(id, connection, secret).map(Message::Session)
                }
                TabKind::Sftp => {
                    sftp_session::subscription(id, connection, secret).map(Message::SftpSession)
                }
            });
        }
        for tab in self.sftp_tabs.iter().filter(|tab| !tab.demo) {
            subscriptions.push(
                sftp_session::subscription(tab.id, tab.connection.clone(), tab.secret.clone())
                    .map(Message::SftpSession),
            );
        }
        // Compte à rebours des reconnexions et délai des déconnexions propres.
        if !self.closing.is_empty() || self.tabs.iter().any(|t| t.retry.is_some()) {
            subscriptions.push(time::every(Duration::from_secs(1)).map(Message::RetryTick));
        }
        Subscription::batch(subscriptions)
    }

    pub fn title(&self) -> String {
        match self.active_tab() {
            Some(tab) => format!("SSHRUST · {}", tab.title),
            None => "SSHRUST".into(),
        }
    }

    pub fn iced_theme(&self) -> iced::Theme {
        self.theme.iced_theme()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

/// Grille du terminal pour une fenêtre donnée (barre d'onglets, barre de statut et marges ôtées).
/// Grille du terminal pour une fenêtre donnée : barre latérale (+ sa bordure), barre
/// d'onglets, en-tête de session, barre d'état et marges ôtées.
pub(crate) fn terminal_grid(window: Size, theme: &Theme, metrics: &CellMetrics) -> (usize, usize) {
    let l = &theme.layout;
    let area = Size::new(
        (window.width - l.sidebar_width - 1.0 - 2.0 * l.terminal_padding).max(0.0),
        (window.height
            - l.tab_bar_height
            - l.session_header_height
            - l.status_bar_height
            - 2.0 * l.terminal_padding)
            .max(0.0),
    );
    metrics.grid_size(area)
}

/// Onglet suivant (ou précédent) en incluant l'accueil (`None`) en tête de liste.
fn cycle(active: Option<TabId>, ids: &[TabId], forward: bool) -> Option<TabId> {
    let order: Vec<Option<TabId>> = std::iter::once(None)
        .chain(ids.iter().copied().map(Some))
        .collect();
    let current = order.iter().position(|&x| x == active).unwrap_or(0);
    let len = order.len();
    let next = if forward {
        (current + 1) % len
    } else {
        (current + len - 1) % len
    };
    order[next]
}

/// Onglet à afficher après fermeture de `closed` : le suivant, sinon le précédent, sinon l'accueil.
fn neighbour_after_close(ids: &[TabId], closed: TabId) -> Option<TabId> {
    let index = ids.iter().position(|&id| id == closed)?;
    ids.get(index + 1)
        .or_else(|| index.checked_sub(1).and_then(|i| ids.get(i)))
        .copied()
}

/// Confirmation du remplacement d'une clé modifiée : nom de l'hôte retapé exactement
/// (espaces de bord ignorés), jamais un nom vide.
pub(crate) fn replace_confirmed(typed: &str, host_name: &str) -> bool {
    let name = host_name.trim();
    !name.is_empty() && typed.trim() == name
}

/// `mm:ss`, ou `h:mm:ss` au-delà d'une heure.
fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_leaves_room_for_bars_and_padding() {
        let theme = Theme::dark();
        let metrics = CellMetrics {
            width: 8.4,
            height: 18.0,
            font_size: 14.0,
        };
        // 1440 − 232 − 1 − 40 = 1167 → 138 colonnes ; 900 − 52 − 36 − 40 − 40 = 732 → 40 lignes.
        assert_eq!(terminal_grid(WINDOW, &theme, &metrics), (138, 40));
        assert_eq!(terminal_grid(Size::ZERO, &theme, &metrics), (1, 1));
    }

    #[test]
    fn cycle_wraps_through_home() {
        let ids = [3, 5];
        assert_eq!(cycle(None, &ids, true), Some(3));
        assert_eq!(cycle(Some(3), &ids, true), Some(5));
        assert_eq!(cycle(Some(5), &ids, true), None);
        assert_eq!(cycle(None, &ids, false), Some(5));
        assert_eq!(cycle(None, &[], true), None);
    }

    #[test]
    fn closing_selects_a_neighbour() {
        assert_eq!(neighbour_after_close(&[1, 2, 3], 2), Some(3));
        assert_eq!(neighbour_after_close(&[1, 2, 3], 3), Some(2));
        assert_eq!(neighbour_after_close(&[1], 1), None);
    }

    #[test]
    fn replacing_a_changed_key_needs_the_exact_host_name() {
        assert!(replace_confirmed("Docker", "Docker"));
        assert!(replace_confirmed(" Docker ", "Docker"));
        assert!(!replace_confirmed("docker", "Docker"), "casse comprise");
        assert!(!replace_confirmed("Dock", "Docker"));
        assert!(!replace_confirmed("", ""), "jamais de nom vide");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }
}
