//! Coque de l'application : onglet d'accueil (hôtes), onglets de session, barre de statut.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::keyboard::{self, Key, key::Named};
use iced::widget::canvas::Canvas;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Size, Subscription, Task, clipboard, time, window};
use sshrust_core::known_hosts::{self, HostKeyStatus};
use sshrust_core::{Host, HostAuth, HostStore, Protocol, PublicKey, Zeroizing};
use sshrust_terminal::{CellMetrics, TerminalEvent, TerminalView};

use crate::chain::{Chain, Step};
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
use crate::{errors, fonts, t, ui};

/// Taille initiale de la fenêtre.
pub const WINDOW: Size = Size::new(1440.0, 900.0);

/// Identifiant du champ de la modale de secret (pour lui donner le focus).
pub(crate) const SECRET_INPUT: &str = "secret-input";
const SEARCH_INPUT: &str = "terminal-search";

/// Secret demandé à la connexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Password,
    Passphrase,
    /// Secret d'une action à la connexion, pour la session `tab` seulement.
    Action {
        tab: TabId,
        action: u64,
    },
    /// Mot de passe à la demande (étape 25), tapé dans la session `tab` seulement.
    SessionPassword {
        tab: TabId,
        password: u64,
    },
    /// Mot de passe sudo pour la connexion Docker de l'hôte (étape 28c) : donné à `sudo`
    /// sur le serveur, jamais au plugin. `retry` = le précédent a été refusé ; `files` = pour
    /// ouvrir les fichiers d'une stack (étape 33), pas pour Docker.
    DockerSudo {
        retry: bool,
        files: bool,
    },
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
    /// Un plugin demande un shell dans un conteneur : SSHRUST demande confirmation.
    ConfirmDockerShell {
        host_id: u64,
        container: String,
        plugin: String,
    },
    /// Un plugin propose des hôtes (API 0.4) : SSHRUST demande confirmation.
    ConfirmProposedHosts(crate::plugin_tailscale::Proposal),
    /// SFTP : la destination existe, l'écraser ?
    ConfirmOverwrite {
        tab: TabId,
        direction: Direction,
        local_dir: PathBuf,
        remote_dir: String,
        names: Vec<String>,
        conflicts: Vec<String>,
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
        /// Type de la clé reçue.
        key_type: String,
        /// Empreinte et type de la clé enregistrée.
        recorded: (String, String),
        /// Précision sur l'ancienne clé (fichier OpenSSH conservé, ancienne empreinte) ; vide si
        /// rien à ajouter.
        removal: String,
        /// Nouvelle clé, enregistrée dans le fichier de SSHRUST seulement après confirmation
        /// (nom de l'hôte retapé). Elle y fait foi ensuite, même si l'ancienne reste ailleurs.
        replacement: PublicKey,
        /// Nom de l'hôte retapé par l'utilisateur pour confirmer le remplacement.
        confirm: String,
    },
}

/// Onglet terminal qui lance une commande au lieu du shell (plugin Docker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecTab {
    pub command: String,
    pub title: String,
}

/// Page choisie dans la barre latérale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Terminal,
    Sftp,
    Keychain,
    Tunnels,
    Snippets,
    Settings,
    /// Gestion des plugins (installation, accords, mises à jour), en tête du groupe
    /// « Plugins » de la barre latérale.
    Plugins,
    /// Section d'un plugin (barre latérale, groupe « Plugins »).
    Plugin(crate::plugins::PluginPage),
}

pub struct App {
    pub(crate) theme: Theme,
    pub(crate) metrics: CellMetrics,
    /// Police du terminal choisie dans les réglages.
    pub(crate) terminal_font: iced::Font,
    pub(crate) settings_page: Option<SettingsPage>,
    /// Page affichée (barre latérale). Terminal / SFTP : l'onglet actif de ce type, ou un
    /// état vide s'il n'y en a aucun.
    pub(crate) page: Page,
    pub(crate) window: Size,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) sftp_tabs: Vec<SftpTab>,
    /// Type d'onglet à ouvrir à la fin du parcours de connexion de chaque hôte.
    pub(crate) opening: HashMap<u64, TabKind>,
    /// Onglet « Shell dans le conteneur » attendu au terme du parcours de connexion.
    pub(crate) exec_opening: HashMap<u64, ExecTab>,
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
    /// Filtre « En ligne » de la page Hôtes.
    pub(crate) online_only: bool,
    /// Hôtes de `~/.ssh/config` absents de la liste (bandeau d'import).
    pub(crate) ssh_config_new: usize,
    /// Hôte dont le menu contextuel est ouvert.
    pub(crate) menu: Option<u64>,
    pub(crate) form: Option<HostForm>,
    pub(crate) modal: Option<Modal>,
    /// Message affiché en haut de l'accueil (texte, erreur ?).
    pub(crate) notice: Option<(String, bool)>,
    /// Mise à jour : recherche, annonce, téléchargement, installation.
    pub(crate) update: crate::update_view::UpdateState,
    /// Secrets mémorisés « pour cette session » (en mémoire seulement, effacés à la sortie).
    pub(crate) remembered: HashMap<u64, Zeroizing<String>>,
    /// Secrets d'actions « mémorisés pour cette session », par identifiant d'action.
    pub(crate) remembered_actions: HashMap<u64, Zeroizing<String>>,
    /// Mots de passe sudo pour Docker mémorisés pour cette session de SSHRUST, par hôte.
    pub(crate) remembered_sudo: HashMap<u64, Zeroizing<String>>,
    /// Hôtes dont la clé est en cours de vérification (évite les doubles connexions).
    pub(crate) probing: HashSet<u64>,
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
    pub(crate) settings_path: Option<PathBuf>,
    /// Modificateurs tenus (Maj+Entrée dans la barre de recherche, que le champ ne distingue
    /// pas d'Entrée).
    modifiers: keyboard::Modifiers,
    /// Tunnels : connexions dédiées par hôte, états, formulaire.
    pub(crate) tunnels: crate::tunnels::TunnelsState,
    /// Page Snippets : recherche, snippet en cours d'édition, sessions cibles.
    pub(crate) snippets: crate::snippets::SnippetsState,
    /// Palette de commandes ouverte (Ctrl+K / Ctrl+Maj+K).
    pub(crate) palette: Option<crate::palette::PaletteState>,
    /// Hôtes dont le parcours de connexion a été lancé pour leurs tunnels.
    pub(crate) tunnel_opening: HashSet<u64>,
    /// Connexions Docker des plugins (une par hôte).
    pub(crate) docker: crate::plugin_docker::DockerLinks,
    /// Connexion en cours à travers des rebonds (étape courante, secrets des sauts franchis).
    pub(crate) chain: Option<Chain>,
    /// Page Terminal divisée en volets (`None` = une seule session affichée).
    pub(crate) panes: Option<crate::panes::Panes>,
    /// Plugins trouvés, accords et fils lancés.
    pub(crate) plugins: crate::plugins::PluginsState,
    /// Section de plugin ouverte en fenêtre surgissante, au-dessus de la page affichée.
    pub(crate) plugin_popup: Option<crate::plugins::PluginPage>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Session((TabId, SessionEvent)),
    Terminal(TabId, TerminalEvent),
    Key(keyboard::Event),
    Paste(TabId, Option<String>),
    Resized(Size),
    ShowHome,
    ShowPage(Page),
    OpenSettings,
    OpenSettingsAt(crate::settings_view::Section),
    Update(crate::update_view::UpdateMsg),
    Settings(SettingsMsg),
    Plugin(crate::plugins::PluginMsg),
    /// Connexion Docker d'un hôte (plugins).
    Docker((u64, crate::docker_link::DockerEvent)),
    DockerTick,
    PluginTimerTick(Instant),
    Select(TabId),
    Close(TabId),
    /// Recherche dans l'historique d'un onglet de terminal.
    SearchInput(TabId, String),
    /// Entrée dans le champ : plus ancienne, ou plus récente avec Maj.
    SearchSubmit(TabId),
    /// Flèches de la barre : `true` = plus ancienne (vers le haut).
    SearchStep(TabId, bool),
    SearchClose(TabId),
    /// Le navigateur n'a pas pu être lancé.
    LinkFailed(String),
    Tunnels(crate::tunnels::TunnelMsg),
    Snippets(crate::snippets::SnippetMsg),
    Palette(crate::palette::PaletteMsg),
    /// Clic hors de la palette.
    ClosePalette,
    Tick,
    /// Nouvelle image pendant un flot de sortie : écrans en retard recopiés.
    Frame,
    /// Barre de boutons : snippet envoyé à cette session (celle affichée).
    ButtonPressed(TabId, u64),
    /// « ⋯ » de la barre : fenêtre des snippets sur les boutons de cette session.
    ButtonsMore(TabId),
    /// Afficher ou masquer la barre de boutons (Ctrl+Maj+B).
    ToggleButtonBar,
    /// Ouvrir le formulaire de l'hôte sur la section Boutons.
    EditButtons(u64),
    // Volets (étape 21)
    SplitPane(iced::widget::pane_grid::Axis),
    ClosePane,
    PaneFocus(iced::widget::pane_grid::Pane),
    PaneResized(iced::widget::pane_grid::ResizeEvent),
    /// Saisie envoyée à tous les volets (Ctrl+Maj+I).
    ToggleBroadcast,
    /// Terminal local (Ctrl+Maj+N, étape 30).
    OpenLocal,
    /// Bouton enfoncé sur un onglet (début possible d'un glisser vers un volet).
    TabPressed(TabId),
    TabDragMoved(iced::Point),
    TabDragEnd,
    // Accueil
    Search(String),
    SelectHost(u64),
    OpenHost(u64),
    HostMenu(u64),
    CloseMenu,
    NewHost,
    EditHost(u64),
    /// Réglages hérités d'un dossier (chemin normalisé).
    EditFolder(String),
    DuplicateHost(u64),
    AskDelete(u64),
    ConfirmDelete,
    ConfirmDockerShell,
    ConfirmProposedHosts,
    ImportSshConfig,
    ToggleGroup(String),
    OnlineOnly(bool),
    ClearFilters,
    DismissNotice,
    Form(FormMessage),
    // Modale de secret
    SecretInput(String),
    SecretRemember(bool),
    SecretSubmit,
    CancelModal,
    /// Mot de passe enregistré de l'hôte (étape 25) utilisé pour sudo Docker.
    DockerSudoSaved(u64),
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
    /// Délais des actions à la connexion.
    LogonTick(Instant),
    /// Arrêter les actions à la connexion d'une session.
    StopLogon(TabId),
    /// Étape 25 : taper le mot de passe à la demande `u64` dans la session (geste de
    /// l'utilisateur : bouton, proposition, palette, Ctrl+Maj+P).
    TypePassword(TabId, u64),
    /// Écarter la proposition de mot de passe de la ligne en cours.
    DismissPasswordPrompt(TabId),
    /// Bouton « Mot de passe » de l'en-tête : comme Ctrl+Maj+P pour cette session.
    PasswordButton(TabId),
    /// « Autre… » : la palette sur les mots de passe de cette session.
    ChoosePassword(TabId),
    /// Ouvre le formulaire de l'hôte sur la section Mots de passe.
    EditPasswords(u64),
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
        // Langue fixée ici et non dans `with` : la démonstration et les tests gardent la leur.
        crate::i18n::set(settings.language.resolve());
        let mut app = Self::with(paths, settings, settings_path);
        app.count_ssh_config_hosts();
        app.plugins = crate::plugins::PluginsState::detect(app.paths.as_ref());
        app.refresh_plugin_hosts();
        app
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
            Some(paths) => HostStore::load(&paths.hosts_file).map_err(|e| errors::store(&e)),
            None => Err(t!("app-no-home")),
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
            page: Page::Hosts,
            window: WINDOW,
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            search: String::new(),
            paths,
            store,
            selected: None,
            collapsed: HashSet::new(),
            online_only: false,
            ssh_config_new: 0,
            menu: None,
            form: None,
            modal: None,
            notice: None,
            update: Default::default(),
            remembered: HashMap::new(),
            remembered_actions: HashMap::new(),
            remembered_sudo: HashMap::new(),
            probing: HashSet::new(),
            vault,
            lock_screen,
            create_vault: None,
            save_queue: SaveQueue::default(),
            last_activity: Instant::now(),
            closing: Vec::new(),
            sftp_tabs: Vec::new(),
            opening: HashMap::new(),
            exec_opening: HashMap::new(),
            auto_lock_after: locking::auto_lock_after(settings.auto_lock()),
            settings,
            settings_path,
            modifiers: keyboard::Modifiers::default(),
            tunnels: Default::default(),
            snippets: Default::default(),
            palette: None,
            tunnel_opening: HashSet::new(),
            docker: Default::default(),
            chain: None,
            panes: None,
            plugins: crate::plugins::PluginsState::empty(),
            plugin_popup: None,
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

    /// Lance le parcours de connexion (clé d'hôte, secret) pour la connexion des tunnels.
    pub(crate) fn connect_for_tunnels(&mut self, host_id: u64) -> Task<Message> {
        self.opening.remove(&host_id);
        self.exec_opening.remove(&host_id);
        self.tunnel_opening.insert(host_id);
        self.connect(host_id)
    }

    /// Ouvre un onglet du type demandé au terme du parcours de connexion.
    fn connect_as(&mut self, host_id: u64, kind: TabKind) -> Task<Message> {
        self.exec_opening.remove(&host_id);
        self.opening.insert(host_id, kind);
        self.connect(host_id)
    }

    pub(crate) fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Type de l'onglet `id`, s'il existe.
    pub(crate) fn kind_of(&self, id: TabId) -> Option<TabKind> {
        if self.tabs.iter().any(|t| t.id == id) {
            Some(TabKind::Terminal)
        } else if self.sftp_tabs.iter().any(|t| t.id == id) {
            Some(TabKind::Sftp)
        } else {
            None
        }
    }

    /// Affiche l'onglet `id` (et la page de son type), ou l'accueil pour `None`.
    pub(crate) fn set_active(&mut self, active: Option<TabId>) {
        self.active = active;
        self.page = match active.and_then(|id| self.kind_of(id)) {
            Some(TabKind::Terminal) => Page::Terminal,
            Some(TabKind::Sftp) => Page::Sftp,
            None => Page::Hosts,
        };
        // Volets : la session va dans le volet actif (ou son volet devient actif).
        if self.page == Page::Terminal
            && let (Some(id), Some(panes)) = (active, self.panes.as_mut())
        {
            panes.show(id);
            self.resize_tabs();
        }
    }

    /// Page affichée par une entrée de la barre latérale.
    pub(crate) fn show_page(&mut self, page: Page) -> Task<Message> {
        let last = match page {
            Page::Hosts => {
                self.set_active(None);
                return Task::none();
            }
            Page::Settings => return self.open_settings(),
            Page::Keychain | Page::Tunnels | Page::Snippets | Page::Plugins => {
                if page == Page::Snippets {
                    let last = self.active.or(self.tabs.last().map(|t| t.id));
                    self.snippets_opened(last.filter(|id| self.tabs.iter().any(|t| t.id == *id)));
                }
                self.active = None;
                self.page = page;
                return Task::none();
            }
            Page::Plugin(plugin) => {
                // Fenêtre surgissante : la page affichée reste derrière.
                if self.section_display(plugin) == sshrust_plugin::SectionDisplay::Popup {
                    // Un plugin ne dessine qu’une page à la fois (API 0.1) : sa propre page
                    // derrière la fenêtre montrerait la même chose.
                    if let Page::Plugin(behind) = self.page
                        && behind.entry == plugin.entry
                    {
                        self.page = Page::Plugins;
                    }
                    self.plugin_popup = Some(plugin);
                    self.plugin_opened(plugin);
                    return Task::none();
                }
                self.plugin_popup = None;
                self.active = None;
                self.page = page;
                self.plugin_opened(plugin);
                return Task::none();
            }
            Page::Terminal => self.tabs.last().map(|t| t.id),
            Page::Sftp => self.sftp_tabs.last().map(|t| t.id),
        };
        // L'onglet déjà affiché reste affiché ; sinon le dernier ouvert de ce type (volets :
        // la session du volet actif).
        if self.page != page {
            self.active = match (&self.panes, page) {
                (Some(panes), Page::Terminal) => panes.focused_tab(),
                _ => last,
            };
        }
        self.page = page;
        Task::none()
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.active
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
    }

    /// Grille d'une session de cet hôte : la barre de boutons, quand elle est affichée,
    /// prend de la hauteur au terminal ; une session affichée dans un volet prend la taille
    /// de ce volet.
    fn grid_for(&self, tab: Option<TabId>, host_id: u64) -> (usize, usize) {
        let bar = self.bar_shown(host_id);
        let page = page_area(self.window, &self.theme);
        match (tab, &self.panes) {
            (Some(tab), Some(panes)) => match panes.session_area(page, tab) {
                Some(area) => session_grid(area, &self.theme, &self.metrics, bar),
                None => session_grid(page, &self.theme, &self.metrics, bar),
            },
            _ => session_grid(page, &self.theme, &self.metrics, bar),
        }
    }

    /// Snippets de la barre de cet hôte (vide si la barre est masquée).
    fn bar_snippets(&self, host_id: u64) -> Vec<&sshrust_core::Snippet> {
        match (&self.store, self.host(host_id)) {
            (Ok(store), Some(host)) if self.settings.show_button_bar => {
                crate::buttons::bar_snippets(store, &host.buttons)
            }
            _ => Vec::new(),
        }
    }

    fn bar_shown(&self, host_id: u64) -> bool {
        !self.bar_snippets(host_id).is_empty()
    }

    /// Snippets proposés dans la section Boutons du formulaire d'hôte.
    fn snippet_choices(&self) -> Vec<crate::buttons::SnippetChoice> {
        self.store
            .as_ref()
            .map(crate::buttons::choices)
            .unwrap_or_default()
    }

    /// Clic sur un bouton : la commande part dans CETTE session seulement, et seulement si
    /// le snippet fait bien partie de la barre affichée pour son hôte.
    fn press_button(&mut self, id: TabId, snippet: u64) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let Some(snippet) = self
            .bar_snippets(tab.connection.host_id)
            .into_iter()
            .find(|s| s.id == snippet)
            .cloned()
        else {
            return;
        };
        if let Some(tab) = self.tab_mut(id)
            && tab.is_connected()
        {
            tab.send_snippet(&snippet.command, snippet.run);
        }
    }

    /// Affiche ou masque la barre de boutons partout (réglage enregistré).
    pub(crate) fn toggle_button_bar(&mut self) {
        self.settings.show_button_bar = !self.settings.show_button_bar;
        self.resize_tabs();
        self.save_settings();
    }

    /// Chaque session reprend la taille de sa grille (fenêtre, police, barre de boutons) ;
    /// une taille changée part au serveur.
    pub(crate) fn resize_tabs(&mut self) {
        let grids: Vec<_> = self
            .tabs
            .iter()
            .map(|tab| self.grid_for(Some(tab.id), tab.connection.host_id))
            .collect();
        for (tab, grid) in self.tabs.iter_mut().zip(grids) {
            tab.resize(grid);
        }
    }

    pub(crate) fn host(&self, id: u64) -> Option<&Host> {
        self.store.as_ref().ok()?.get(id)
    }

    /// Règles de surlignage d'une session de cet hôte (hôte, puis globales, puis préréglages).
    fn highlights_for(&self, host_id: u64) -> Vec<sshrust_terminal::Highlight> {
        let host_rules = self.host(host_id).map_or(&[][..], |h| &h.highlights[..]);
        crate::highlights::engine_rules(host_rules, &self.settings, &self.theme.terminal_palette())
    }

    /// Réapplique le surlignage à tous les terminaux (règles, préréglages ou thème changés).
    pub(crate) fn refresh_highlights(&mut self) {
        let rules: Vec<_> = self
            .tabs
            .iter()
            .map(|tab| self.highlights_for(tab.connection.host_id))
            .collect();
        for (tab, rules) in self.tabs.iter_mut().zip(rules) {
            tab.set_highlights(&rules);
        }
    }

    /// Vrai si une session connectée existe pour cet hôte (pastille verte).
    pub(crate) fn host_online(&self, id: u64) -> bool {
        self.tabs
            .iter()
            .any(|t| t.connection.host_id == id && t.is_connected())
    }

    pub(crate) fn info(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), false));
    }

    pub(crate) fn error(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), true));
    }

    /// Enregistre la liste d'hôtes ; renvoie l'erreur lisible en cas d'échec.
    pub(crate) fn save_store(&mut self) -> Result<(), String> {
        match &self.store {
            Ok(store) => {
                store.save().map_err(|e| errors::store(&e))?;
                self.refresh_plugin_hosts();
                Ok(())
            }
            Err(e) => Err(e.clone()),
        }
    }

    /// Ouvre une session vers un hôte : vérifie l'empreinte approuvée, puis demande le secret
    /// si nécessaire (sauf s'il a été mémorisé pour cette session). Avec des rebonds, chaque
    /// saut passe par ce même parcours, dans l'ordre (`chain.rs`).
    pub(crate) fn connect(&mut self, host_id: u64) -> Task<Message> {
        if self.host(host_id).is_none() || self.probing.contains(&host_id) {
            return Task::none();
        }
        // Telnet et série : ni clé d'hôte, ni secret, ni rebond ; ni SFTP ni tunnels (SSH
        // seulement).
        if let Some(host) = self.host(host_id).filter(|h| !h.protocol.is_ssh()).cloned() {
            let tunnels = self.tunnel_opening.remove(&host_id);
            if tunnels || self.opening.get(&host_id) == Some(&TabKind::Sftp) {
                self.opening.remove(&host_id);
                self.error(t!("transport-ssh-only", name = host.name.as_str()));
                return Task::none();
            }
            return self.open_tab(&host, None);
        }
        // Un parcours par rebonds en cours garde la main : un nouveau départ effacerait ses
        // étapes et une clé lue en retard ouvrirait une session vers le rebond lui-même.
        if let Some(chain) = &self.chain
            && self.chain_pending(chain.target)
        {
            self.info(t!("app-jump-in-progress"));
            return Task::none();
        }
        // Lecture de la clé d'hôte AVANT tout : elle est vérifiée (et au besoin confirmée)
        // sans que le secret soit demandé ni envoyé. La session revérifie ensuite la clé.
        match self.start_chain(host_id) {
            Ok(first) => self.probe(first),
            Err(e) => {
                self.error(e);
                Task::none()
            }
        }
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
                self.error(errors::core(&e));
                return Task::none();
            }
        };
        match status {
            HostKeyStatus::Known => self.continue_connect(host_id),
            HostKeyStatus::Changed { file, recorded } => {
                self.notice = None;
                // L'ancienne clé peut être dans `~/.ssh/known_hosts`, que SSHRUST ne modifie
                // jamais : le remplacement l'écrira dans SON fichier, qui fera foi.
                let read_only = file.as_path() != known.own_file();
                self.modal = Some(Modal::HostKeyChanged {
                    host_id,
                    fingerprint,
                    key_type: known_hosts::key_type(&key),
                    recorded: (
                        known_hosts::fingerprint(&recorded),
                        known_hosts::key_type(&recorded),
                    ),
                    removal: if read_only {
                        format!(
                            "{}\n{}",
                            t!("app-old-key-read-only", file = file.display().to_string()),
                            known_hosts::removal_command(&host.address, host.port, &file)
                        )
                    } else {
                        String::new()
                    },
                    replacement: key,
                    confirm: String::new(),
                });
                Task::none()
            }
            // Migration de l'étape 4 : l'empreinte avait été approuvée dans `hosts.toml`.
            HostKeyStatus::Unknown { .. } if host.fingerprint.as_deref() == Some(&fingerprint) => {
                if let Err(e) = known.learn(&host.address, host.port, &key) {
                    self.error(errors::core(&e));
                    return Task::none();
                }
                self.clear_legacy_fingerprint(host_id);
                self.continue_connect(host_id)
            }
            HostKeyStatus::Unknown { .. } if host.fingerprint.is_some() => {
                self.notice = None;
                self.modal = Some(Modal::HostKeyChanged {
                    host_id,
                    key_type: known_hosts::key_type(&key),
                    recorded: (
                        host.fingerprint.clone().unwrap_or_default(),
                        t!("app-approved-before-update"),
                    ),
                    fingerprint,
                    removal: t!("app-legacy-fingerprint-differs"),
                    replacement: key,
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

    /// Remplacement VOLONTAIRE d'une clé modifiée : seulement si le nom de l'hôte a été retapé
    /// exactement. La clé est écrite dans le fichier de SSHRUST (jamais dans celui d'OpenSSH).
    fn replace_host_key(&mut self) -> Task<Message> {
        let Some(Modal::HostKeyChanged {
            host_id,
            replacement: key,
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
            self.error(errors::core(&e));
            return Task::none();
        }
        self.clear_legacy_fingerprint(host_id);
        match known.check(&host.address, host.port, &key) {
            Ok(HostKeyStatus::Known) => self.continue_connect(host_id),
            Ok(_) => {
                self.error(t!("app-new-key-not-saved", name = host.name.as_str()));
                Task::none()
            }
            Err(e) => {
                self.error(errors::core(&e));
                Task::none()
            }
        }
    }

    /// L'ancienne empreinte (`hosts.toml`) est désormais dans `known_hosts` : on l'efface.
    fn clear_legacy_fingerprint(&mut self, host_id: u64) {
        // Sur l'hôte enregistré : une copie résolue figerait les valeurs héritées.
        if let Ok(store) = &mut self.store
            && store.update(host_id, |host| host.fingerprint = None)
            && let Err(e) = self.save_store()
        {
            self.error(e);
        }
    }

    /// Suite de la connexion une fois la clé d'hôte reconnue : secret éventuel, puis onglet.
    fn continue_connect(&mut self, host_id: u64) -> Task<Message> {
        let Some(host) = self.host(host_id).cloned() else {
            return Task::none();
        };
        self.notice = None;
        let kind = match &host.auth {
            // `Inherit` n'existe que dans l'hôte enregistré : résolu, il vaut le mot de passe.
            HostAuth::Password | HostAuth::Inherit => Some(SecretKind::Password),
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
                self.open_tab(&host, secret)
            }
            Some(_) if self.remembered.contains_key(&host_id) => {
                let secret = self.remembered.get(&host_id).cloned();
                self.open_tab(&host, secret)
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
                iced::widget::operation::focus(SECRET_INPUT)
            }
        }
    }

    /// Fin du parcours d'un hôte (clé reconnue, secret obtenu) : saut suivant d'un rebond,
    /// ou ouverture de l'onglet (ou de la connexion des tunnels).
    fn open_tab(&mut self, host: &Host, secret: Option<Zeroizing<String>>) -> Task<Message> {
        let step = if !host.protocol.is_ssh() {
            Step::Open(Box::new(direct_connection(host)), SecretSlot::default())
        } else {
            self.chain_step(host, secret)
        };
        let (connection, secret) = match step {
            Step::Next(task) => return task,
            Step::Open(connection, secret) => (*connection, secret),
            Step::Blocked(message) => {
                self.error(message);
                return Task::none();
            }
        };
        if self.tunnel_opening.remove(&host.id) {
            self.open_tunnel_link(host, connection, secret);
            return Task::none();
        }
        if self.docker.opening.remove(&host.id) {
            self.open_docker_link(host, connection, secret);
            return Task::none();
        }
        let Some(paths) = &self.paths else {
            return Task::none();
        };
        let id = self.next_id;
        self.next_id += 1;
        self.notice = None;
        if self.opening.remove(&host.id) == Some(TabKind::Sftp) {
            let home = paths.home.clone();
            self.sftp_tabs.push(SftpTab::new(
                id,
                format!("SFTP · {}", host.name),
                connection,
                secret,
                &home,
            ));
            self.set_active(Some(id));
            return Task::none();
        }
        let rules = self.highlights_for(host.id);
        let mut connection = connection;
        let mut title = host.name.clone();
        if let Some(exec) = self.exec_opening.remove(&host.id) {
            connection.exec = Some(exec.command);
            title = exec.title;
        }
        connection.log = crate::session_log::spec(
            &self.settings,
            host,
            &paths.home,
            &jiff::ZonedDateTime::now(),
        )
        .map(Box::new);
        self.tabs.push(Tab::new(
            id,
            title,
            connection,
            secret,
            self.grid_for(Some(id), host.id),
            self.theme.terminal_palette(),
        ));
        if let Some(tab) = self.tabs.last_mut() {
            tab.set_cursor(self.settings.cursor.shape());
            tab.set_highlights(&rules);
        }
        self.set_active(Some(id));
        Task::none()
    }

    /// Terminal local (étape 30) : shell de cette machine, dans le dossier personnel. Ni
    /// hôte, ni secret, ni réseau ; le shell vient de Réglages › Terminal (vide = système).
    pub(crate) fn open_local(&mut self) -> Task<Message> {
        // Sans dossier personnel connu (démo, tests) : dossier courant, et pas de journal.
        let home = self.paths.as_ref().map(|p| p.home.clone());
        let spec = sshrust_core::local_shell::LocalSpec::from_command_line(
            &self.settings.local_shell,
            home.clone(),
        );
        let mut connection = crate::session::Connection::local(spec.clone());
        connection.log = home
            .and_then(|home| {
                crate::session_log::local_spec(
                    &self.settings,
                    &spec.shell_name(),
                    &home,
                    &jiff::ZonedDateTime::now(),
                )
            })
            .map(Box::new);
        let id = self.next_id;
        self.next_id += 1;
        self.notice = None;
        let rules = self.highlights_for(0);
        self.tabs.push(Tab::new(
            id,
            spec.shell_name(),
            connection,
            SecretSlot::default(),
            self.grid_for(Some(id), 0),
            self.theme.terminal_palette(),
        ));
        if let Some(tab) = self.tabs.last_mut() {
            tab.set_cursor(self.settings.cursor.shape());
            tab.set_highlights(&rules);
        }
        self.set_active(Some(id));
        Task::none()
    }

    fn close(&mut self, id: TabId) {
        // Voisin du même type : fermer un terminal laisse sur la page Terminal.
        let ids: Vec<TabId> = match self.kind_of(id) {
            Some(TabKind::Sftp) => self.sftp_tabs.iter().map(|t| t.id).collect(),
            _ => self.tabs.iter().map(|t| t.id).collect(),
        };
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
        if let Some(panes) = self.panes.as_mut()
            && let Some(pane) = panes.pane_of(id)
        {
            // Volet libéré : il reprend la dernière session ouverte qui n'est affichée nulle part.
            panes.forget(id);
            let shown = panes.displayed();
            let next = self
                .tabs
                .iter()
                .map(|t| t.id)
                .filter(|t| *t != id && !shown.contains(t))
                .last();
            if let Some(next) = next {
                panes.put(pane, next);
            }
            if self.active == Some(id) {
                self.active = panes.focused_tab();
            }
            self.tabs.retain(|t| t.id != id);
            if self.tabs.is_empty() {
                self.panes = None;
            }
            self.resize_tabs();
            return;
        }
        if self.active == Some(id) {
            self.active = neighbour_after_close(&ids, id);
        }
        self.tabs.retain(|t| t.id != id);
    }

    /// Secret utilisable SANS rien demander (coffre ouvert, mémorisé pour la session, clé non
    /// chiffrée, agent) : `Some(secret)` ; `None` s'il faudrait demander à l'utilisateur.
    pub(crate) fn secret_without_prompt(&self, host_id: u64) -> Option<Option<Zeroizing<String>>> {
        let host = self.host(host_id)?;
        let stored = || {
            self.vault_secret(host_id)
                .or_else(|| self.remembered.get(&host_id).cloned())
        };
        match &host.auth {
            HostAuth::Password | HostAuth::Inherit => stored().map(Some),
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
        // Telnet et série : aucun secret de connexion, relance directe.
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == id && !t.connection.is_ssh())
        {
            tab.restart(SecretSlot::default(), false);
            return Task::none();
        }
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
        let connection = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.connection.clone())
            .or_else(|| {
                self.sftp_tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.connection.clone())
            });
        let Some(connection) = connection else {
            return;
        };
        let secret = match self.restart_secrets(&connection, secret) {
            Ok(secret) => secret,
            Err(e) => {
                self.error(e);
                return;
            }
        };
        if let Some(tab) = self.tab_mut(id) {
            tab.restart(secret, false);
        } else if let Some(tab) = self.sftp_tab_mut(id) {
            tab.restart(secret);
        }
    }

    /// Essais automatiques arrivés à échéance, et déconnexions propres trop longues.
    fn retry_tick(&mut self, now: Instant) {
        self.closing.retain(|c| c.deadline > now);
        let due: Vec<(TabId, Connection)> = self
            .tabs
            .iter()
            .filter(|t| t.retry.is_some_and(|r| r.at <= now))
            .map(|t| (t.id, t.connection.clone()))
            .collect();
        for (id, connection) in due {
            // Rebonds compris : tous les secrets doivent être disponibles sans invite.
            let secret = self
                .secret_without_prompt(connection.host_id)
                .and_then(|secret| self.restart_secrets(&connection, secret).ok());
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
        let ready = matches!(event, SessionEvent::Ready(..));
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
        // Actions à la connexion : celles de l'hôte (ou de son dossier), à chaque session
        // ouverte, reconnexion comprise.
        let actions = ready
            .then(|| self.host(host_id).map(|h| h.actions.clone()))
            .flatten()
            .unwrap_or_default();
        let Some(tab) = self.tab_mut(id) else {
            return;
        };
        tab.on_session(event);
        if ready {
            tab.start_logon(actions);
        }
        let secret_request = tab.take_secret_request();
        if can_auto {
            tab.schedule_retry(Instant::now());
        } else if auto {
            tab.retry = None;
        }
        if let Some(action) = secret_request {
            self.action_secret(id, host_id, action);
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
                let link = self.tab_mut(id).and_then(|tab| tab.terminal_event(event));
                if let Some(uri) = link {
                    return open_link(uri);
                }
            }
            Message::LinkFailed(why) => self.error(why),
            Message::Tunnels(message) => return self.tunnels_update(message),
            Message::Snippets(message) => return self.snippets_update(message),
            Message::Palette(message) => return self.palette_update(message),
            Message::ClosePalette => self.palette = None,
            Message::Key(keyboard::Event::KeyPressed {
                key,
                modified_key,
                location,
                modifiers,
                text,
                ..
            }) => return self.key(&key, &modified_key, location, modifiers, text.as_deref()),
            Message::Key(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers = modifiers;
            }
            Message::Key(_) => {}
            Message::SearchInput(id, text) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.set_search_text(text);
                }
            }
            Message::SearchSubmit(id) => {
                let older = !self.modifiers.shift();
                if let Some(tab) = self.tab_mut(id) {
                    tab.search_step(older);
                }
            }
            Message::SearchStep(id, older) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.search_step(older);
                }
            }
            Message::SearchClose(id) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.close_search();
                }
            }
            Message::Paste(id, Some(text)) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.paste(&text);
                }
                self.broadcast_paste(id, &text);
            }
            Message::Paste(_, None) => {}
            Message::Resized(size) => {
                self.window = size;
                self.resize_tabs();
            }
            Message::ShowHome => self.set_active(None),
            Message::ShowPage(page) => return self.show_page(page),
            Message::OpenSettings => return self.open_settings(),
            Message::OpenSettingsAt(section) => {
                let task = self.open_settings();
                if let Some(page) = &mut self.settings_page {
                    page.section = section;
                }
                return task;
            }
            Message::Settings(message) => return self.settings_update(message),
            Message::Plugin(message) => return self.plugin_update(message),
            Message::Docker((host_id, event)) => {
                let asked = matches!(event, crate::docker_link::DockerEvent::NeedSudo { .. });
                self.on_docker_event(host_id, event);
                // Question sudo ouverte : le champ du mot de passe reçoit la saisie.
                if asked && matches!(self.modal, Some(Modal::Secret(_))) {
                    return iced::widget::operation::focus(SECRET_INPUT);
                }
            }
            Message::DockerTick => self.docker_tick(),
            Message::PluginTimerTick(now) => {
                self.plugin_timer_tick(now);
            }
            Message::Update(message) => return self.update_msg(message),
            Message::Select(id) => self.set_active(Some(id)),
            Message::Close(id) => self.close(id),
            // Seul effet : redessiner (durée de session dans la barre de statut).
            Message::Tick => {}
            Message::Frame => {
                for tab in &mut self.tabs {
                    tab.refresh_if_stale();
                }
            }
            Message::ButtonPressed(id, snippet) => self.press_button(id, snippet),
            Message::ButtonsMore(id) => {
                let buttons = self
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|tab| self.bar_snippets(tab.connection.host_id))
                    .unwrap_or_default()
                    .iter()
                    .map(|s| s.id)
                    .collect();
                self.set_active(Some(id));
                return self.open_snippets(Some(id), Some(buttons));
            }
            Message::ToggleButtonBar => self.toggle_button_bar(),
            Message::SplitPane(axis) => self.split_pane(axis),
            Message::ClosePane => self.close_pane(),
            Message::PaneFocus(pane) => self.focus_pane(pane),
            Message::PaneResized(event) => self.resize_pane(event),
            Message::ToggleBroadcast => self.toggle_broadcast(),
            Message::OpenLocal => return self.open_local(),
            Message::TabPressed(id) => self.tab_pressed(id),
            Message::TabDragMoved(at) => self.drag_moved(at),
            Message::TabDragEnd => self.drag_ended(),
            Message::EditPasswords(host_id) => {
                let task = self.update(Message::EditHost(host_id));
                if let Some(form) = &mut self.form {
                    form.section = crate::form::FormSection::Passwords;
                }
                return task;
            }
            Message::PasswordButton(id) => {
                self.set_active(Some(id));
                return self.password_shortcut();
            }
            Message::ChoosePassword(id) => {
                self.set_active(Some(id));
                return self.open_palette_with(crate::palette::Filter::Passwords);
            }
            Message::EditButtons(host_id) => {
                let task = self.update(Message::EditHost(host_id));
                if let Some(form) = &mut self.form {
                    form.section = crate::form::FormSection::Buttons;
                }
                return task;
            }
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
                let modifiers = self.modifiers;
                if let Some(tab) = self.sftp_tab_mut(id) {
                    let action = tab.update(message, modifiers);
                    self.sftp_action(id, action);
                }
            }
            Message::ConfirmOverwrite => {
                if let Some(Modal::ConfirmOverwrite {
                    tab,
                    direction,
                    local_dir,
                    remote_dir,
                    names,
                    ..
                }) = self.modal.take()
                    && let Some(tab) = self.sftp_tab_mut(tab)
                {
                    tab.start_transfer(direction, local_dir, remote_dir, names, true);
                }
            }
            Message::HostMenu(id) => {
                self.selected = Some(id);
                self.menu = Some(id);
            }
            Message::CloseMenu => self.menu = None,
            Message::NewHost => {
                if let Some(paths) = &self.paths {
                    let mut form = HostForm::new(
                        paths.home.clone(),
                        &storage::default_user(),
                        paths.known_hosts(),
                    );
                    form.jump_choices = self.jump_choices(0);
                    form.snippet_choices = self.snippet_choices();
                    form.log_all = self.settings.log_all;
                    form.stored_secrets = self
                        .vault
                        .vault()
                        .map(|v| v.action_ids().into_iter().collect())
                        .unwrap_or_default();
                    self.form = Some(form);
                    self.refresh_form_inherited();
                }
                self.menu = None;
            }
            Message::EditHost(id) => {
                // Valeurs PROPRES de l'hôte : les champs hérités restent vides.
                let raw = self.store.as_ref().ok().and_then(|s| s.raw(id));
                if let (Some(host), Some(paths)) = (raw, &self.paths) {
                    let mut form = HostForm::edit(host, paths.home.clone(), paths.known_hosts());
                    form.jump_choices = self.jump_choices(id);
                    form.snippet_choices = self.snippet_choices();
                    form.log_all = self.settings.log_all;
                    form.stored_secrets = self
                        .vault
                        .vault()
                        .map(|v| v.action_ids().into_iter().collect())
                        .unwrap_or_default();
                    self.form = Some(form);
                    self.refresh_form_inherited();
                }
                self.menu = None;
            }
            Message::EditFolder(path) => {
                let folder = self
                    .store
                    .as_ref()
                    .ok()
                    .and_then(|s| s.folder(&path).cloned())
                    .unwrap_or(sshrust_core::Folder {
                        path,
                        ..Default::default()
                    });
                if let Some(paths) = &self.paths {
                    let mut form =
                        HostForm::folder(&folder, paths.home.clone(), paths.known_hosts());
                    form.jump_choices = self.jump_choices(0);
                    form.snippet_choices = self.snippet_choices();
                    form.log_all = self.settings.log_all;
                    form.stored_secrets = self
                        .vault
                        .vault()
                        .map(|v| v.action_ids().into_iter().collect())
                        .unwrap_or_default();
                    self.form = Some(form);
                    self.refresh_form_inherited();
                }
                self.menu = None;
            }
            Message::DuplicateHost(id) => {
                self.menu = None;
                let copy = self.store.as_mut().ok().and_then(|s| s.duplicate(id));
                if let Some(copy) = copy {
                    self.selected = Some(copy);
                    match self.save_store() {
                        Ok(()) => self.info(t!("app-host-duplicated")),
                        Err(e) => self.error(e),
                    }
                }
            }
            Message::AskDelete(id) => {
                self.menu = None;
                self.modal = Some(Modal::ConfirmDelete(id));
            }
            Message::ConfirmDockerShell => return self.confirm_docker_shell(),
            Message::ConfirmProposedHosts => self.confirm_proposed_hosts(),
            Message::ConfirmDelete => {
                if let Some(Modal::ConfirmDelete(id)) = self.modal.take() {
                    let removed = self.store.as_mut().ok().and_then(|s| s.remove(id));
                    if let Some(host) = removed {
                        self.selected = None;
                        match self.save_store() {
                            Ok(()) => self.info(format!("« {} » supprimé.", host.name)),
                            Err(e) => self.error(e),
                        }
                        let pruned = self.prune_action_secrets();
                        return Task::batch([self.forget_secret(id), pruned]);
                    }
                }
            }
            Message::ImportSshConfig => self.import_ssh_config(),
            Message::OnlineOnly(value) => self.online_only = value,
            Message::ClearFilters => {
                self.online_only = false;
                self.search.clear();
            }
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
                        kind,
                        value,
                        remember,
                        save_to_vault,
                        reconnect_tab,
                    } = prompt;
                    if let SecretKind::DockerSudo { .. } = kind {
                        if remember {
                            self.remembered_sudo.insert(host_id, value.clone());
                        }
                        self.docker_sudo_answer(host_id, Some(value));
                        return Task::none();
                    }
                    if let SecretKind::SessionPassword { tab, password } = kind {
                        return self.password_submitted(
                            tab,
                            password,
                            value,
                            remember,
                            save_to_vault,
                        );
                    }
                    if let SecretKind::Action { tab, action } = kind {
                        // Telnet : jamais mémorisé ni enregistré, même si demandé.
                        let telnet = self.tab_is_telnet(tab);
                        let (remember, save_to_vault) =
                            (remember && !telnet, save_to_vault && !telnet);
                        if remember {
                            self.remembered_actions.insert(action, value.clone());
                        }
                        if let Some(tab) = self.tab_mut(tab) {
                            tab.logon_secret(&value);
                        }
                        return if save_to_vault {
                            self.store_action_secret(action, value)
                        } else {
                            Task::none()
                        };
                    }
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
                                let next = self.open_tab(&host, Some(value));
                                return Task::batch([saved, next]);
                            }
                        }
                    }
                    return saved;
                }
            }
            Message::CancelModal => match self.modal.take() {
                Some(Modal::Secret(SecretPrompt {
                    kind: SecretKind::Action { tab, .. },
                    ..
                })) => {
                    if let Some(tab) = self.tab_mut(tab) {
                        let index = tab.logon.as_ref().map_or(0, |run| run.progress().0);
                        tab.stop_logon(&t!("logon-no-secret", index = index));
                    }
                }
                Some(Modal::Secret(SecretPrompt {
                    kind: SecretKind::DockerSudo { .. },
                    host_id,
                    ..
                })) => self.docker_sudo_answer(host_id, None),
                // Parcours abandonné : un onglet du conteneur ne doit pas s'ouvrir plus tard.
                Some(Modal::Secret(SecretPrompt { host_id, .. })) => {
                    self.exec_opening.remove(&host_id);
                }
                Some(Modal::ConfirmProposedHosts(proposal)) => self.cancel_proposed_hosts(proposal),
                _ => {}
            },
            Message::DockerSudoSaved(password) => {
                if let Some(Modal::Secret(SecretPrompt {
                    kind: SecretKind::DockerSudo { .. },
                    host_id,
                    ..
                })) = &self.modal
                {
                    let host_id = *host_id;
                    if let Some(secret) = self.known_password(password) {
                        self.modal = None;
                        self.docker_sudo_answer(host_id, Some(secret));
                    }
                }
            }
            Message::LogonTick(now) => {
                for tab in &mut self.tabs {
                    tab.logon_tick(now);
                }
            }
            Message::StopLogon(id) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.stop_logon(&t!("logon-stopped"));
                }
            }
            Message::TypePassword(tab, password) => return self.type_password(tab, password),
            Message::DismissPasswordPrompt(id) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.dismiss_password_prompt();
                }
            }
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
                            self.error(errors::core(&e));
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
        let action = form.update(message);
        // Dossier peut-être changé : indications « hérité : … » à jour.
        self.refresh_form_inherited();
        match action {
            FormAction::None => {}
            FormAction::Run(task) => return task.map(Message::Form),
            FormAction::Cancel => self.form = None,
            FormAction::SaveFolder(folder) => return self.save_folder(*folder),
            FormAction::Save(host) => {
                let Ok(store) = &mut self.store else {
                    return Task::none();
                };
                // Revérifié ici : la liste ne propose déjà que des rebonds sans boucle.
                if host
                    .jump
                    .is_some_and(|jump| store.would_loop(host.id, jump))
                {
                    if let Some(form) = &mut self.form {
                        form.save_error = Some(t!("app-jump-loop"));
                    }
                    return Task::none();
                }
                let name = host.name.clone();
                // Telnet : jamais de secret dans le trousseau (étape 24).
                let telnet = host.protocol == sshrust_core::Protocol::Telnet;
                let id = store.upsert(*host);
                match self.save_store() {
                    Ok(()) => {
                        let ids = self
                            .store
                            .as_ref()
                            .ok()
                            .and_then(|s| s.raw(id))
                            .map(|h| h.passwords.iter().map(|p| p.id).collect::<Vec<_>>());
                        let pending = self.form.take().map(|f| f.password_secrets);
                        self.selected = Some(id);
                        self.info(t!("app-host-saved", name = name.as_str()));
                        // Règles propres à l'hôte peut-être changées : sessions ouvertes à jour.
                        self.refresh_highlights();
                        self.resize_tabs();
                        let stored = match (ids, pending) {
                            (Some(ids), Some(pending)) if !telnet => {
                                self.store_password_secrets(&ids, pending)
                            }
                            _ => Task::none(),
                        };
                        return Task::batch([stored, self.prune_action_secrets()]);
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

    /// Le texte d'une action à secret est apparu : secret mémorisé ou du trousseau, sinon
    /// invite masquée. Une autre invite déjà ouverte arrête la chaîne (pas de file d'invites).
    fn action_secret(&mut self, tab_id: TabId, host_id: u64, action: u64) {
        // Telnet : le secret part en clair sur le réseau ; il est demandé à CHAQUE fois,
        // jamais pris dans le trousseau ni mémorisé (décision de l'étape 24).
        let telnet = self.tab_is_telnet(tab_id);
        let known = self
            .remembered_actions
            .get(&action)
            .cloned()
            .or_else(|| self.vault.vault().and_then(|v| v.action(action)))
            .filter(|_| !telnet);
        let busy = self.modal.is_some() || self.lock_screen.is_some();
        let Some(tab) = self.tab_mut(tab_id) else {
            return;
        };
        if let Some(secret) = known {
            tab.logon_secret(&secret);
            return;
        }
        if busy {
            let index = tab.logon.as_ref().map_or(0, |run| run.progress().0);
            tab.stop_logon(&t!("logon-no-secret", index = index));
            return;
        }
        self.modal = Some(Modal::Secret(SecretPrompt {
            host_id,
            kind: SecretKind::Action {
                tab: tab_id,
                action,
            },
            value: Zeroizing::new(String::new()),
            remember: false,
            save_to_vault: self.vault.vault().is_some() && !telnet,
            reconnect_tab: None,
        }));
    }

    /// Vrai si l'onglet `id` est une session Telnet (non chiffrée).
    pub(crate) fn tab_is_telnet(&self, id: TabId) -> bool {
        self.tabs
            .iter()
            .any(|t| t.id == id && t.connection.is_telnet())
    }

    /// Valeurs que les dossiers transmettent à l'hôte ou au dossier du formulaire.
    fn refresh_form_inherited(&mut self) {
        let (Some(form), Ok(store)) = (&mut self.form, &self.store) else {
            return;
        };
        form.inherited = store.inherited(form.inherit_from().as_deref());
    }

    /// Enregistre les réglages d'un dossier. Refusé s'ils créent une boucle de rebonds
    /// (un rebond hérité qui passe par un hôte du même dossier, par exemple).
    fn save_folder(&mut self, folder: sshrust_core::Folder) -> Task<Message> {
        let Ok(store) = &mut self.store else {
            return Task::none();
        };
        let before = store
            .folder(&folder.path)
            .cloned()
            .unwrap_or(sshrust_core::Folder {
                path: folder.path.clone(),
                ..Default::default()
            });
        let label = crate::form::folder_label(&folder.path);
        let path = folder.path.clone();
        store.set_folder(folder);
        if store.first_jump_error().is_some() {
            store.set_folder(before);
            if let Some(form) = &mut self.form {
                form.save_error = Some(t!("app-jump-loop"));
            }
            return Task::none();
        }
        match self.save_store() {
            Ok(()) => {
                let ids = self
                    .store
                    .as_ref()
                    .ok()
                    .and_then(|s| s.folder(&path))
                    .map(|f| f.passwords.iter().map(|p| p.id).collect::<Vec<_>>())
                    .unwrap_or_default();
                let pending = self.form.take().map(|f| f.password_secrets);
                self.info(t!("app-folder-saved", name = label.as_str()));
                // Surlignage, boutons, journal hérités : sessions ouvertes à jour.
                self.refresh_highlights();
                self.resize_tabs();
                let stored = pending.map_or_else(Task::none, |pending| {
                    self.store_password_secrets(&ids, pending)
                });
                return Task::batch([stored, self.prune_action_secrets()]);
            }
            Err(e) => {
                if let Some(form) = &mut self.form {
                    form.save_error = Some(e);
                }
            }
        }
        Task::none()
    }

    /// Compte les hôtes de `~/.ssh/config` pas encore importés (bandeau de la page Hôtes).
    /// Silencieux : sans fichier, ou fichier illisible, aucun bandeau.
    pub(crate) fn count_ssh_config_hosts(&mut self) {
        let (Some(paths), Ok(store)) = (&self.paths, &self.store) else {
            return;
        };
        self.ssh_config_new = sshrust_core::import_ssh_config(
            &paths.ssh_config,
            &paths.home,
            &storage::default_user(),
        )
        .map(|hosts| {
            hosts
                .iter()
                .filter(|h| !store.hosts().iter().any(|known| known.name == h.name))
                .count()
        })
        .unwrap_or(0);
    }

    fn import_ssh_config(&mut self) {
        let Some(paths) = self.paths.clone() else {
            return;
        };
        // Cas courant (pas de configuration SSH) : un message clair, pas une erreur système.
        if !paths.ssh_config.is_file() {
            return self.info(t!(
                "app-import-no-file",
                file = paths.ssh_config.display().to_string()
            ));
        }
        let hosts = match sshrust_core::import_ssh_config(
            &paths.ssh_config,
            &paths.home,
            &storage::default_user(),
        ) {
            Ok(hosts) => hosts,
            Err(e) => return self.error(errors::import(&e)),
        };
        let Ok(store) = &mut self.store else {
            return;
        };
        let found = hosts.len();
        let report = store.import(hosts);
        self.ssh_config_new = 0;
        let jumps = if report.unresolved_jumps.is_empty() {
            String::new()
        } else {
            format!(
                " {}",
                t!(
                    "app-import-unresolved-jumps",
                    hosts = report.unresolved_jumps.join(", ")
                )
            )
        };
        match self.save_store() {
            Ok(()) => self.info(format!(
                "{}{jumps}",
                t!("app-imported", added = report.added, found = found)
            )),
            Err(e) => self.error(e),
        }
    }

    pub(crate) fn key(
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
        // Palette ouverte : elle reçoit les touches de navigation, rien d'autre ne passe.
        if self.palette.is_some() {
            return self.palette_key(key, modifiers.shift());
        }
        // Fenêtre d’un plugin : Échap la ferme ; aucune touche n’atteint la session derrière.
        if self.plugin_popup.is_some() {
            if *key == Key::Named(Named::Escape) {
                self.plugin_popup = None;
            }
            return Task::none();
        }
        // Palette : Ctrl+Maj+K partout ; Ctrl+K seul hors terminal (il efface la fin de
        // ligne dans bash et emacs).
        if is("k")
            && modifiers.control()
            && !modifiers.alt()
            && self.form.is_none()
            && (modifiers.shift() || self.current_page() != Page::Terminal)
        {
            return self.open_palette();
        }
        // Raccourcis de la coque, choisis pour ne rien prendre au shell.
        if ctrl_shift && is("l") {
            if self.can_lock() {
                return self.lock();
            }
            self.error(t!("app-lock-needs-vault"));
            return Task::none();
        }
        // Barre de boutons (Ctrl+Maj+B : le préfixe Ctrl+B de tmux reste libre).
        if ctrl_shift && is("b") {
            self.toggle_button_bar();
            return Task::none();
        }
        // Fenêtre des snippets (étape 26), vers la session affichée.
        if ctrl_shift && is("s") && self.form.is_none() {
            return self.open_snippets(self.active, None);
        }
        // Mot de passe à la demande (Ctrl+P seul reste au shell : historique).
        if ctrl_shift && is("p") && self.current_page() == Page::Terminal && self.form.is_none() {
            return self.password_shortcut();
        }
        if ctrl_shift && is("t") {
            // Nouvel onglet = choisir un hôte sur l'accueil.
            self.set_active(None);
            return Task::none();
        }
        // Terminal local (Ctrl+N seul reste au shell : ligne suivante de l'historique).
        if ctrl_shift && is("n") && self.form.is_none() {
            return self.open_local();
        }
        if ctrl_shift && is("w") {
            if let Some(id) = self.active {
                self.close(id);
            }
            return Task::none();
        }
        if modifiers.control() && *key == Key::Named(Named::Tab) {
            self.set_active(cycle(self.active, &self.ids(), !modifiers.shift()));
            return Task::none();
        }
        // Volets de la page Terminal (lettres libres dans bash, vim et tmux avec Ctrl+Maj).
        if ctrl_shift && self.current_page() == Page::Terminal && self.form.is_none() {
            if is("d") {
                self.split_pane(iced::widget::pane_grid::Axis::Vertical);
                return Task::none();
            }
            if is("e") {
                self.split_pane(iced::widget::pane_grid::Axis::Horizontal);
                return Task::none();
            }
            if is("x") {
                self.close_pane();
                return Task::none();
            }
            if is("i") {
                self.toggle_broadcast();
                return Task::none();
            }
        }

        // Page Tunnels : Échap ferme le formulaire ; aucune autre touche n'agit sur la liste
        // d'hôtes cachée (Entrée y lancerait une connexion).
        if self.current_page() == Page::Tunnels {
            if *key == Key::Named(Named::Escape) {
                self.tunnels.form = None;
            }
            return Task::none();
        }
        // Page Snippets : la saisie va à l'éditeur ; Échap annule une confirmation d'envoi.
        if self.current_page() == Page::Snippets {
            if *key == Key::Named(Named::Escape) {
                self.snippets.confirm = None;
            }
            return Task::none();
        }
        let Some(id) = self.active else {
            // La liste d'hôtes ne reçoit les touches que si elle est affichée (sinon Entrée
            // connecterait, et Suppr proposerait de supprimer, un hôte caché).
            if self.current_page() != Page::Hosts {
                return Task::none();
            }
            return self.home_key(key);
        };
        let Some(tab) = self.tab_mut(id) else {
            return Task::none();
        };
        // Recherche dans l'historique (Ctrl+Maj+F, libre dans bash, vim et tmux).
        if ctrl_shift && is("f") {
            tab.open_search();
            return Task::batch([
                iced::widget::operation::focus(SEARCH_INPUT),
                iced::widget::operation::select_all(SEARCH_INPUT),
            ]);
        }
        // Barre ouverte mais champ quitté (le champ garde Échap pour lui) : Échap la ferme.
        if tab.search.is_some() && *key == Key::Named(Named::Escape) {
            tab.close_search();
            return Task::none();
        }
        match tab.key(key, modified_key, location, modifiers, text) {
            KeyOutcome::Handled => Task::none(),
            KeyOutcome::Typed => {
                self.broadcast_key(id, key, modified_key, location, modifiers, text);
                Task::none()
            }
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
            self.error(crate::t!("settings-not-saved", error = e.to_string()));
        }
    }

    /// Applique une police de terminal mesurée : grille recalculée, onglets redimensionnés
    /// (et nouvelle taille envoyée aux serveurs), réglage enregistré.
    pub(crate) fn apply_terminal_font(&mut self, family: &str, size: u16, metrics: CellMetrics) {
        self.settings.terminal_font = family.to_owned();
        self.settings.terminal_font_size = size;
        self.terminal_font = fonts::font_for(family);
        self.metrics = metrics;
        self.resize_tabs();
        self.save_settings();
    }

    /// Change de thème immédiatement, terminaux ouverts compris.
    /// Change la forme du curseur de tous les terminaux.
    pub(crate) fn set_cursor(&mut self, choice: settings::CursorChoice) {
        self.settings.cursor = choice;
        for tab in &mut self.tabs {
            tab.set_cursor(choice.shape());
        }
        self.save_settings();
    }

    pub(crate) fn set_theme(&mut self, choice: ThemeChoice) {
        self.settings.theme = choice;
        self.theme = Theme::from_choice(choice);
        let palette = self.theme.terminal_palette();
        for tab in &mut self.tabs {
            tab.set_palette(palette);
        }
        // Couleurs du surlignage prises dans la palette : à recalculer.
        self.refresh_highlights();
        self.save_settings();
    }

    /// Suite d'une action d'onglet SFTP (confirmation d'écrasement).
    fn sftp_action(&mut self, tab: TabId, action: SftpAction) {
        if let SftpAction::ConfirmOverwrite {
            direction,
            local_dir,
            remote_dir,
            names,
            conflicts,
        } = action
        {
            self.modal = Some(Modal::ConfirmOverwrite {
                tab,
                direction,
                local_dir,
                remote_dir,
                names,
                conflicts,
            });
        }
    }

    /// Page réellement affichée : celle de l'onglet actif, sinon celle choisie.
    pub(crate) fn current_page(&self) -> Page {
        match self.active.and_then(|id| self.kind_of(id)) {
            Some(TabKind::Terminal) => Page::Terminal,
            Some(TabKind::Sftp) => Page::Sftp,
            None => self.page,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let body = match self.current_page() {
            Page::Terminal => {
                let content = match (self.active_tab(), &self.panes) {
                    (_, Some(panes)) if !self.tabs.is_empty() => self.panes_view(panes),
                    (Some(tab), _) => self.session_view(tab),
                    (None, _) => self.no_tab_view(TabKind::Terminal),
                };
                column![self.tab_bar(TabKind::Terminal), content].into()
            }
            Page::Sftp => {
                let content = match self.active_sftp() {
                    Some(tab) => self.sftp_view(tab),
                    None => self.no_tab_view(TabKind::Sftp),
                };
                column![self.tab_bar(TabKind::Sftp), content].into()
            }
            Page::Settings => self.settings_view(),
            Page::Keychain => self.keychain_view(),
            Page::Tunnels => self.tunnels_view(),
            Page::Snippets => self.snippets_view(),
            Page::Plugin(page) => self.plugin_view(page),
            Page::Plugins => self.plugins_page_view(),
            Page::Hosts => self.home_view(),
        };
        let c = t.colors;
        let main = container(column![body, self.status_bar()])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| ui::surface(c.background, None));
        let divider = container(iced::widget::Space::new())
            .width(1)
            .height(Length::Fill)
            .style(move |_| ui::surface(c.border, None));
        let base = self.form_overlay(row![self.sidebar(), divider, main].into());
        // Fenêtre d’un plugin : sous les invites de SSHRUST (secret, palette, verrouillage).
        let base = self.plugin_popup_overlay(base);
        let base = match &self.modal {
            Some(modal) => self.modal_view(base, modal),
            None => base,
        };
        let base = self.palette_overlay(base);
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
        let mut app = Self::new();
        let check = app.startup_update_check();
        let plugins = app.startup_plugin_check();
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
        (app, Task::batch([focus, font, check, plugins]))
    }

    /// Onglets « pilules » des sessions d'un type (page Terminal ou SFTP).
    fn tab_bar(&self, kind: TabKind) -> Element<'_, Message> {
        let t = &self.theme;
        let mut tabs = row![].spacing(t.spacing.x(0.75)).align_y(Alignment::Center);
        // Couleur de repère de l'hôte (ou de son dossier) : cadre de l'onglet.
        let mark = |host_id: u64| {
            self.host(host_id)
                .and_then(|h| h.color)
                .map(|color| crate::highlights::mark_color(t, color))
        };
        let items: Vec<(TabId, String, ui::Status, Option<iced::Color>)> = match kind {
            TabKind::Terminal => self
                .tabs
                .iter()
                .map(|tab| {
                    let mark = mark(tab.connection.host_id);
                    (tab.id, tab.title.clone(), tab.status(), mark)
                })
                .collect(),
            TabKind::Sftp => self
                .sftp_tabs
                .iter()
                .map(|tab| {
                    let mark = mark(tab.connection.host_id);
                    (tab.id, tab.title.clone(), tab.status(), mark)
                })
                .collect(),
        };
        for (id, title, status, mark) in items {
            tabs = tabs.push(ui::tab(
                t,
                title,
                Some(status),
                self.active == Some(id),
                Message::Select(id),
                Some(Message::Close(id)),
                // Volets : un onglet de terminal se glisse sur un volet.
                (kind == TabKind::Terminal && self.panes.is_some())
                    .then_some(Message::TabPressed(id)),
                mark,
            ));
        }
        tabs = tabs.push(ui::ghost_button(t, "+", Some(Message::ShowHome)));
        if kind == TabKind::Terminal {
            tabs = tabs.push(ui::ghost_button(
                t,
                t!("local-open"),
                Some(Message::OpenLocal),
            ));
        }
        if kind == TabKind::Terminal && !self.tabs.is_empty() {
            let full = self
                .panes
                .as_ref()
                .is_some_and(|p| p.count() >= crate::panes::MAX_PANES);
            tabs = tabs.push(iced::widget::Space::new().width(Length::Fill));
            if let Some(controls) = self.panes_controls() {
                tabs = tabs.push(controls);
            }
            tabs = tabs.push(ui::ghost_button(
                t,
                t!("panes-split"),
                (!full).then_some(Message::SplitPane(iced::widget::pane_grid::Axis::Vertical)),
            ));
            if self.panes.is_some() {
                tabs = tabs.push(ui::ghost_button(
                    t,
                    t!("panes-close"),
                    Some(Message::ClosePane),
                ));
            }
        }
        let c = t.colors;
        container(tabs)
            .height(t.layout.tab_bar_height)
            .width(Length::Fill)
            .padding([0.0, t.spacing.x(2.0)])
            .align_y(Alignment::Center)
            .style(move |_| ui::surface(c.background, None))
            .into()
    }

    /// Page Terminal ou SFTP sans aucun onglet ouvert.
    fn no_tab_view(&self, kind: TabKind) -> Element<'_, Message> {
        let t = &self.theme;
        let (title, body) = match kind {
            TabKind::Terminal => (t!("app-no-session"), t!("app-no-session-hint")),
            TabKind::Sftp => (t!("app-no-sftp"), t!("app-no-sftp-hint")),
        };
        let hosts = ui::primary_button(t, t!("app-see-hosts"), Some(Message::ShowHome));
        let action: Element<'_, Message> = match kind {
            // Terminal local (étape 30) : aussi sans aucun hôte enregistré.
            TabKind::Terminal => row![
                hosts,
                ui::secondary_button(t, t!("local-open"), Some(Message::OpenLocal)),
            ]
            .spacing(t.spacing.x(1.5))
            .into(),
            TabKind::Sftp => hosts,
        };
        ui::empty_state(t, title, body, action)
    }

    pub(crate) fn session_view<'a>(&'a self, tab: &'a Tab) -> Element<'a, Message> {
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
        // Superposés : la grille du terminal (et sa taille côté serveur) ne bouge pas.
        let mut layers = iced::widget::Stack::new().push(terminal);
        if let Some(bar) = self.search_bar(tab) {
            layers = layers.push(bar);
        }
        if let Some(bar) = self.password_bar(tab) {
            layers = layers.push(bar);
        }
        if let Some(banner) = self.connection_banner(tab) {
            layers = layers.push(banner);
        }
        let terminal: Element<'a, Message> = layers.into();
        let mut page = column![self.session_header(tab), terminal];
        let snippets = self.bar_snippets(tab.connection.host_id);
        if !snippets.is_empty() {
            page = page.push(crate::buttons::bar(
                t,
                &snippets,
                tab.is_connected(),
                move |snippet| Message::ButtonPressed(id, snippet),
                Message::ButtonsMore(id),
                Message::EditButtons(tab.connection.host_id),
            ));
        }
        page.into()
    }

    /// Barre de recherche (Ctrl+Maj+F), en haut à droite du terminal : champ, compteur,
    /// plus ancienne / plus récente, fermer.
    fn search_bar<'a>(&'a self, tab: &'a Tab) -> Option<Element<'a, Message>> {
        let bar = tab.search.as_ref()?;
        let t = &self.theme;
        let c = t.colors;
        let id = tab.id;
        let s = bar.status;
        let count = match (s.current, s.total) {
            _ if bar.text.is_empty() => String::new(),
            (_, 0) => t!("home-no-result"),
            (Some(n), total) => format!("{n} / {total}{}", if s.truncated { "+" } else { "" }),
            (None, total) => format!("{total}{}", if s.truncated { "+" } else { "" }),
        };
        let found = s.total > 0;
        let radius = t.radius.md;
        let panel = container(
            row![
                container(ui::submit_field(
                    t,
                    &t!("app-search-history"),
                    &bar.text,
                    SEARCH_INPUT,
                    move |text| Message::SearchInput(id, text),
                    Message::SearchSubmit(id),
                ))
                .width(240),
                iced::widget::text(count)
                    .size(t.text.sm)
                    .color(if found || bar.text.is_empty() {
                        c.text_muted
                    } else {
                        c.error
                    }),
                ui::ghost_button(t, "↑", found.then_some(Message::SearchStep(id, true))),
                ui::ghost_button(t, "↓", found.then_some(Message::SearchStep(id, false))),
                ui::ghost_button(t, "×", Some(Message::SearchClose(id))),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        )
        .padding(t.spacing.x(1.0))
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(c.surface)),
            border: iced::Border {
                color: c.border_strong,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        Some(
            container(panel)
                .padding(t.spacing.x(1.5))
                .width(Length::Fill)
                .align_x(Alignment::End)
                .into(),
        )
    }

    /// En-tête du volet de session : pastille, nom, adresse, accès SFTP.
    fn session_header<'a>(&'a self, tab: &'a Tab) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let detail = match (&tab.state, tab.uptime()) {
            (_, Some(uptime)) => {
                format!("{} · {}", tab.connection.label(), format_duration(uptime))
            }
            (TabState::Connecting, _) => {
                format!("{} · {}", tab.connection.label(), t!("sftp-connecting"))
            }
            (TabState::Exited(code), _) => format!(
                "{} · {}",
                tab.connection.label(),
                t!("app-session-ended", code = format!("{code:?}"))
            ),
            (TabState::Lost(_), _) => {
                format!("{} · {}", tab.connection.label(), t!("app-session-lost"))
            }
            (TabState::Failed(_), _) => {
                format!("{} · {}", tab.connection.label(), t!("app-session-error"))
            }
            _ => tab.connection.label(),
        };
        let sftp = Message::OpenSftp(tab.connection.host_id);
        let mut header = row![
            ui::status_dot(t, tab.status()),
            iced::widget::text(tab.title.as_str())
                .size(t.text.md)
                .font(ui::SEMIBOLD)
                .color(c.text),
            ui::caption(t, detail),
        ];
        // Telnet : avertissement permanent, sans moyen de le masquer.
        if tab.connection.is_telnet() {
            header = header.push(ui::unencrypted_pill(t));
        }
        // Série : réglages de la ligne (`9600 8N1`).
        if let Some(line) = &tab.connection.serial {
            header = header.push(ui::serial_pill(t, line));
        }
        if tab.connection.is_local() {
            header = header.push(ui::local_pill(t));
        }
        // Journal en cours : pastille, chemin du fichier au survol.
        if let Some(path) = &tab.log {
            let pill = ui::pill(
                t,
                iced::widget::text(t!("log-pill"))
                    .size(t.text.xs)
                    .color(c.warning),
                c.warning_tint,
            );
            let tip = container(
                iced::widget::text(path.display().to_string())
                    .font(crate::fonts::MONO)
                    .size(t.text.sm)
                    .color(c.text),
            )
            .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
            .style(move |_| ui::surface(c.surface_2, Some(c.border_strong)));
            header = header.push(iced::widget::tooltip(
                pill,
                tip,
                iced::widget::tooltip::Position::Bottom,
            ));
        }
        // Actions à la connexion en cours : progression et arrêt.
        if let Some(run) = &tab.logon {
            let (current, total) = run.progress();
            header = header
                .push(ui::pill(
                    t,
                    iced::widget::text(t!("logon-pill", current = current, total = total))
                        .size(t.text.xs)
                        .color(c.accent),
                    c.accent_tint,
                ))
                .push(ui::link_button(
                    t,
                    t!("logon-stop"),
                    Some(Message::StopLogon(tab.id)),
                ));
        }
        let mut header = header.push(iced::widget::Space::new().width(Length::Fill));
        if let Some(button) = self.password_header_button(tab) {
            header = header.push(button);
        }
        // SFTP : SSH seulement.
        if tab.connection.is_ssh() {
            header = header.push(ui::link_button(t, t!("menu-open-sftp"), Some(sftp)));
        }
        container(header.spacing(t.spacing.x(1.25)).align_y(Alignment::Center))
            .height(t.layout.session_header_height)
            .width(Length::Fill)
            .padding([0.0, t.layout.terminal_padding])
            .align_y(Alignment::Center)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(c.terminal)),
                border: iced::Border {
                    color: c.border,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..container::Style::default()
            })
            .into()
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
                        iced::widget::text(t!("app-sftp-failed"))
                            .size(t.text.base)
                            .color(c.text),
                        iced::widget::text(why.as_str())
                            .size(t.text.sm)
                            .color(c.text_muted),
                    ]
                    .spacing(t.spacing.x(0.25))
                )
                .width(Length::Fill),
                ui::primary_button(t, t!("app-reconnect"), Some(Message::Reconnect(id))),
                ui::ghost_button(t, t!("app-close"), Some(Message::Close(id))),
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
        let local = tab.connection.is_local();
        // Terminal local terminé (`exit`) : bandeau neutre « Relancer » (étape 30).
        let ended = match &tab.state {
            TabState::Exited(code) if local => Some(match code {
                Some(code) => t!("local-ended-code", code = code.to_string()),
                None => t!("local-ended"),
            }),
            _ => None,
        };
        let (title, detail) = match (&tab.state, &ended) {
            (_, Some(ended)) => (t!("app-session-ended-title"), ended.clone()),
            (TabState::Lost(why), _) => (t!("app-connection-lost"), why.clone()),
            (TabState::Failed(why), _) => (t!("app-connection-failed"), why.clone()),
            _ => return None,
        };
        let restart = if local {
            t!("local-restart")
        } else {
            t!("app-reconnect")
        };
        let (fill, edge) = if ended.is_some() {
            (c.surface_2, c.border_strong)
        } else {
            (c.error_tint, c.error)
        };
        let countdown = tab.retry.map(|retry| {
            let left = retry.at.saturating_duration_since(Instant::now()).as_secs() + 1;
            t!("app-retry-in", seconds = left, attempt = retry.attempt)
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
                ui::status_dot(
                    t,
                    if ended.is_some() {
                        ui::Status::Idle
                    } else {
                        ui::Status::Error
                    }
                ),
                container(text_col).width(Length::Fill),
                ui::primary_button(t, restart, Some(Message::Reconnect(tab.id))),
                ui::ghost_button(t, t!("app-close"), Some(Message::Close(tab.id))),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        )
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(fill)),
            border: iced::Border {
                color: edge,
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

    /// Barre d'état : à gauche les détails de la session affichée (algorithmes, terminal,
    /// taille), à droite le nombre de sessions et l'état du trousseau.
    fn status_bar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let left: Element<'_, Message> = match self.current_page() {
            Page::Terminal => match self.active_tab() {
                Some(tab) => {
                    let (cols, rows) = tab.engine.size();
                    let c = t.colors;
                    let mut left = row![]
                        .spacing(t.spacing.x(1.0))
                        .align_y(iced::Alignment::Center);
                    let mut parts = Vec::new();
                    if tab.connection.is_telnet() {
                        left = left.push(ui::caption(t, "Telnet".to_owned()));
                        left = left.push(ui::unencrypted_pill(t));
                        parts.push(String::new());
                    }
                    if let Some(line) = &tab.connection.serial {
                        left = left.push(ui::caption(t, tab.connection.label()));
                        left = left.push(ui::serial_pill(t, line));
                        parts.push(String::new());
                    }
                    if tab.connection.is_local() {
                        left = left.push(ui::caption(t, tab.connection.label()));
                        left = left.push(ui::local_pill(t));
                        parts.push(String::new());
                    }
                    if let Some(algorithms) = &tab.algorithms {
                        // Échange de clés puis repère : post-quantique ou non (enregistrer
                        // maintenant, déchiffrer plus tard).
                        let (label, fg, bg) = if algorithms.post_quantum() {
                            (t!("status-post-quantum"), c.success, c.primary_tint)
                        } else {
                            (t!("status-not-post-quantum"), c.warning, c.warning_tint)
                        };
                        left = left.push(ui::caption(t, short_kex(&algorithms.kex).to_owned()));
                        left = left.push(ui::pill(
                            t,
                            iced::widget::text(label).size(t.text.xs).color(fg),
                            bg,
                        ));
                        parts.push(String::new());
                        parts.push(algorithms.host_key.clone());
                        parts.push(short_cipher(&algorithms.cipher).to_owned());
                    }
                    parts.extend(["UTF-8".into(), "xterm-256color".into()]);
                    parts.push(format!("{cols}×{rows}"));
                    left.push(ui::caption(t, parts.join(" · ").trim_start().to_owned()))
                        .into()
                }
                None => ui::caption(t, ""),
            },
            Page::Sftp => match self.active_sftp() {
                Some(tab) => ui::caption(t, format!("SFTP · {}", tab.connection.label())),
                None => ui::caption(t, ""),
            },
            Page::Hosts => ui::caption(t, t!("status-hosts")),
            Page::Settings => ui::caption(t, t!("status-settings")),
            Page::Plugins => ui::caption(t, t!("status-plugins")),
            Page::Keychain => ui::caption(t, t!("status-keychain")),
            Page::Snippets => ui::caption(t, t!("status-snippets")),
            Page::Plugin(page) => match self.plugins.page(page) {
                Some((entry, _)) => {
                    let name = entry.found.manifest.name.as_str();
                    ui::caption(
                        t,
                        if self.plugins.is_official(usize::from(page.entry)) {
                            t!("status-plugin-official", name = name)
                        } else {
                            t!("status-plugin", name = name)
                        },
                    )
                }
                None => ui::caption(t, ""),
            },
            Page::Tunnels => {
                let running = self
                    .tunnels
                    .runs
                    .keys()
                    .filter(|key| self.tunnels.is_on(**key))
                    .count();
                ui::caption(t, t!("status-tunnels", count = running))
            }
        };
        let sessions = t!(
            "status-sessions",
            count = self.tabs.len() + self.sftp_tabs.len()
        );
        let vault = match &self.vault {
            VaultState::Absent => t!("status-no-vault"),
            VaultState::Locked => t!("status-vault-locked"),
            VaultState::Unlocked(_) => t!("status-vault-unlocked"),
        };
        let right = ui::caption(t, format!("{sessions} · {vault}"));
        ui::status_bar(t, left, right)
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
        // Glisser d'un onglet vers un volet : pointeur suivi seulement pendant le glisser.
        if self.panes.as_ref().is_some_and(|p| p.drag.is_some()) {
            subscriptions.push(iced::event::listen_with(crate::panes::drag_event));
        }
        // Verrouillage automatique : seulement si un coffre existe et que l'écran n'est pas
        // déjà verrouillé.
        if self.can_lock()
            && let Some(after) = self.auto_lock_after
        {
            subscriptions.push(iced::event::listen_with(locking::activity));
            subscriptions.push(time::every(locking::check_interval(after)).map(Message::LockTick));
        }
        // Délais des actions à la connexion, tant qu'une chaîne attend un texte.
        if self.tabs.iter().any(|tab| tab.logon.is_some()) {
            subscriptions.push(time::every(Duration::from_millis(250)).map(Message::LogonTick));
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
        // Connexions dédiées aux tunnels (une par hôte qui en a en marche).
        for (host_id, link) in &self.tunnels.links {
            if let Some((connection, secret)) = &link.session {
                subscriptions.push(
                    crate::tunnel_session::subscription(
                        *host_id,
                        connection.clone(),
                        secret.clone(),
                    )
                    .map(tunnel_event),
                );
            }
        }
        // Compte à rebours des reconnexions et délai des déconnexions propres.
        if !self.closing.is_empty() || self.tabs.iter().any(|t| t.retry.is_some()) {
            subscriptions.push(time::every(Duration::from_secs(1)).map(Message::RetryTick));
        }
        // Flot de sortie : l'écran est recopié une fois par image, pas à chaque paquet.
        if self.tabs.iter().any(Tab::is_stale) {
            subscriptions.push(window::frames().map(|_| Message::Frame));
        }
        // Un fil par plugin accordé et activé.
        subscriptions.extend(self.plugins.subscriptions());
        // Connexions Docker des plugins (une par hôte) et leur minuterie.
        for (host_id, link) in &self.docker.links {
            if let Some((connection, secret)) = &link.session {
                subscriptions.push(
                    crate::docker_link::subscription(*host_id, connection.clone(), secret.clone())
                        .map(Message::Docker),
                );
            }
        }
        if self.docker.needs_tick() {
            subscriptions.push(time::every(Duration::from_secs(1)).map(|_| Message::DockerTick));
        }
        if self.plugin_timers_pending() {
            subscriptions.push(time::every(Duration::from_secs(1)).map(Message::PluginTimerTick));
        }
        // Progression d'un téléchargement de mise à jour (relue à chaque image).
        if self.update.is_downloading() {
            subscriptions.push(time::every(Duration::from_millis(200)).map(|_| Message::Tick));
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

/// Grille du terminal pour une fenêtre donnée, sans volets : voir [`page_area`] et
/// [`session_grid`].
pub(crate) fn terminal_grid(
    window: Size,
    theme: &Theme,
    metrics: &CellMetrics,
    button_bar: bool,
) -> (usize, usize) {
    session_grid(page_area(window, theme), theme, metrics, button_bar)
}

/// Page Terminal sous la barre d'onglets : fenêtre moins la barre latérale (+ sa bordure),
/// la barre d'onglets et la barre d'état. Les volets se partagent cette zone.
pub fn page_area(window: Size, theme: &Theme) -> Size {
    let l = &theme.layout;
    Size::new(
        (window.width - l.sidebar_width - 1.0).max(0.0),
        (window.height - l.tab_bar_height - l.status_bar_height).max(0.0),
    )
}

/// Grille d'une session affichée dans `area` : en-tête de session, barre de boutons et
/// marges ôtées.
pub fn session_grid(
    area: Size,
    theme: &Theme,
    metrics: &CellMetrics,
    button_bar: bool,
) -> (usize, usize) {
    let l = &theme.layout;
    let bar = if button_bar { l.button_bar_height } else { 0.0 };
    metrics.grid_size(Size::new(
        (area.width - 2.0 * l.terminal_padding).max(0.0),
        (area.height - l.session_header_height - bar - 2.0 * l.terminal_padding).max(0.0),
    ))
}

/// Nom court d'un chiffrement (`chacha20-poly1305@openssh.com` → `chacha20-poly1305`).
fn short_cipher(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

/// Connexion Telnet ou série de `host` : aucune clé d'hôte ni authentification SSH (champs
/// inutilisés), jamais de rebond.
fn direct_connection(host: &Host) -> Connection {
    Connection {
        host_id: host.id,
        target: host.target(sshrust_core::HostKeyPolicy::Fingerprint(String::new())),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: host.protocol,
        serial: (host.protocol == Protocol::Serial).then(|| host.serial_settings()),
        exec: None,
        local: None,
    }
}

/// Nom court d'un échange de clés : sans le domaine ni le hachage
/// (`mlkem768x25519-sha256` → `mlkem768x25519`).
fn short_kex(name: &str) -> &str {
    let name = short_cipher(name);
    name.rsplit_once("-sha").map_or(name, |(base, _)| base)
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
/// Événement d'une connexion de tunnels (fonction sans capture pour `Subscription::map`).
fn tunnel_event(event: (u64, crate::tunnel_session::TunnelEvent)) -> Message {
    Message::Tunnels(crate::tunnels::TunnelMsg::Event(event))
}

pub(crate) fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Ouvre un lien dans le navigateur par défaut, hors du fil de l'interface (lancer le
/// navigateur peut prendre un moment). Le lien a déjà été filtré (`is_openable`) ; on le
/// revérifie ici, juste avant l'appel.
pub(crate) fn open_link(uri: String) -> Task<Message> {
    if !sshrust_terminal::is_openable(&uri) {
        return Task::none();
    }
    Task::future(async move {
        let result = tokio::task::spawn_blocking(move || webbrowser::open(&uri)).await;
        match result {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(t!("app-browser-error", error = e.to_string())),
            Err(_) => Some(t!("app-browser-failed")),
        }
    })
    .and_then(|why| Task::done(Message::LinkFailed(why)))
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
        assert_eq!(terminal_grid(WINDOW, &theme, &metrics, false), (138, 40));
        assert_eq!(terminal_grid(Size::ZERO, &theme, &metrics, false), (1, 1));
        // Barre de boutons affichée : 732 − 44 = 688 → 38 lignes, même largeur.
        assert_eq!(terminal_grid(WINDOW, &theme, &metrics, true), (138, 38));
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
    fn cipher_names_lose_their_domain() {
        assert_eq!(
            short_cipher("chacha20-poly1305@openssh.com"),
            "chacha20-poly1305"
        );
        assert_eq!(short_cipher("aes256-ctr"), "aes256-ctr");
    }

    #[test]
    fn kex_names_lose_their_domain_and_hash() {
        assert_eq!(short_kex("mlkem768x25519-sha256"), "mlkem768x25519");
        assert_eq!(
            short_kex("sntrup761x25519-sha512@openssh.com"),
            "sntrup761x25519"
        );
        assert_eq!(short_kex("curve25519-sha256@libssh.org"), "curve25519");
        assert_eq!(
            short_kex("diffie-hellman-group14-sha256"),
            "diffie-hellman-group14"
        );
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }
}

#[cfg(test)]
mod local_terminal_tests {
    use iced::keyboard::{Key, Location, Modifiers};
    use sshrust_core::CloseReason;

    use super::*;
    use crate::session::SessionEvent;
    use crate::settings::Settings;

    fn ctrl_shift(app: &mut App, letter: &str) {
        let key = Key::Character(letter.into());
        let _ = app.key(
            &key,
            &key,
            Location::Standard,
            Modifiers::CTRL | Modifiers::SHIFT,
            None,
        );
    }

    #[test]
    fn ctrl_shift_n_opens_a_local_terminal_without_host_secret_or_network() {
        let settings = Settings {
            local_shell: "/bin/sh -i".into(),
            ..Settings::default()
        };
        let mut app = App::with(None, settings, None);
        ctrl_shift(&mut app, "n");
        assert_eq!(app.tabs.len(), 1);
        let tab = &app.tabs[0];
        assert_eq!(app.active, Some(tab.id));
        assert_eq!(app.current_page(), Page::Terminal);
        assert!(tab.connection.is_local() && !tab.connection.is_ssh());
        assert_eq!(tab.connection.host_id, 0);
        assert_eq!(tab.title, "sh");
        let spec = tab.connection.local.as_ref().unwrap();
        assert_eq!(spec.program.as_deref(), Some("/bin/sh"));
        assert_eq!(spec.args, ["-i"]);
        // Pas de journal sans « journaliser toutes les sessions ».
        assert!(tab.connection.log.is_none());
        // Ni barre de boutons ni mot de passe : rien n'est rattaché à un hôte.
        assert!(!app.bar_shown(0));
        // Le bouton de la barre d'onglets et la palette mènent au même endroit.
        let _ = app.update(Message::OpenLocal);
        assert_eq!(app.tabs.len(), 2);
        assert!(
            app.palette_items()
                .iter()
                .any(|i| i.action == crate::palette::Action::OpenLocal)
        );
    }

    #[test]
    fn an_ended_local_shell_is_never_relaunched_alone_but_restarts_on_demand() {
        let mut app = App::with(None, Settings::default(), None);
        let _ = app.update(Message::OpenLocal);
        let id = app.tabs[0].id;
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        app.tabs[0].on_session(SessionEvent::Ready(sender, None));
        let ended = SessionEvent::Closed(Some(0), CloseReason::Exited);
        assert!(!app.tabs[0].wants_auto_reconnect(&ended));
        let lost = SessionEvent::Closed(
            None,
            CloseReason::ConnectionLost(sshrust_core::LostReason::Cut),
        );
        assert!(!app.tabs[0].wants_auto_reconnect(&lost));
        app.tabs[0].on_session(ended);
        assert!(matches!(app.tabs[0].state, TabState::Exited(Some(0))));
        assert!(app.connection_banner(&app.tabs[0]).is_some());
        // « Relancer » : sans invite de secret, dans le même onglet.
        let _ = app.update(Message::Reconnect(id));
        assert!(app.modal.is_none());
        assert!(matches!(app.tabs[0].state, TabState::Connecting));
    }
}
