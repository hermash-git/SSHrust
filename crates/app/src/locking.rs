//! Coffre dans l'application : création, déverrouillage (écran 12), verrouillage, écritures.
//!
//! Les opérations du coffre coûtent ~1 s (scrypt) : elles tournent dans `spawn_blocking` et
//! reviennent par message. Les écritures passent par une file ([`SaveQueue`]) pour qu'une
//! ancienne sauvegarde ne puisse jamais écraser une plus récente.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::widget::{Space, column, container, opaque, row, stack, text, text_input};
use iced::{Alignment, Background, Border, Element, Length, Task};
use sshrust_core::Zeroizing;
use sshrust_vault::secrecy::SecretString;
use sshrust_vault::{MIN_MASTER_LEN, SaveJob, Vault, check_master};

use crate::app::{App, Message, Modal, SecretKind, SecretPrompt};
use crate::{t, ui};

/// Verrouillage automatique après cette durée sans clavier, clic ni molette (réglable à
/// l'étape 8 ; `SSHRUST_AUTO_LOCK_SECS` pour les essais).
pub const AUTO_LOCK_AFTER: Duration = Duration::from_secs(15 * 60);

/// Délai d'inactivité effectif : `SSHRUST_AUTO_LOCK_SECS` (essais, minimum 5 s) l'emporte
/// sur le réglage ; `None` = jamais.
pub fn auto_lock_after(setting: Option<Duration>) -> Option<Duration> {
    std::env::var("SSHRUST_AUTO_LOCK_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.max(5)))
        .or(setting)
}

/// Faut-il verrouiller ? (`now` peut précéder `last` si l'horloge recule : pas de verrou.)
pub fn should_lock(last_activity: Instant, now: Instant, after: Duration) -> bool {
    now.saturating_duration_since(last_activity) >= after
}

/// Intervalle de vérification : assez fin pour le délai choisi, sans réveils inutiles.
pub fn check_interval(after: Duration) -> Duration {
    (after / 4).clamp(Duration::from_secs(1), Duration::from_secs(30))
}

/// Activité de l'utilisateur : touches, clics, molette (pas les mouvements de souris, trop
/// fréquents ; ni la sortie des sessions, qui n'est pas une présence humaine). Inclut les
/// événements captés par un widget (saisie dans un champ).
pub fn activity(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    use iced::{keyboard, mouse};
    match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed { .. })
        | iced::Event::Mouse(mouse::Event::ButtonPressed(_))
        | iced::Event::Mouse(mouse::Event::WheelScrolled { .. }) => Some(Message::Activity),
        _ => None,
    }
}

/// Identifiants des champs (pour leur donner le focus).
pub(crate) const UNLOCK_INPUT: &str = "unlock-input";
pub(crate) const CREATE_INPUT: &str = "create-vault-input";
const CREATE_CONFIRM_INPUT: &str = "create-vault-confirm";

pub enum VaultState {
    /// Aucun coffre créé.
    Absent,
    /// Coffre présent, secrets non déchiffrés.
    Locked,
    /// Secrets déchiffrés en mémoire (effacés quand la valeur est détruite).
    Unlocked(Vault),
}

impl VaultState {
    pub fn vault(&self) -> Option<&Vault> {
        match self {
            Self::Unlocked(vault) => Some(vault),
            _ => None,
        }
    }
}

/// Écran de verrouillage (au-dessus de tout, sessions comprises).
pub struct LockScreen {
    pub value: Zeroizing<String>,
    pub error: Option<String>,
    pub busy: bool,
    /// Au démarrage on peut continuer sans coffre ; après un verrouillage, non.
    pub can_skip: bool,
    /// Mot de passe affiché en clair (« Afficher », choix volontaire ; masqué à chaque
    /// nouveau verrouillage).
    pub show: bool,
}

impl LockScreen {
    pub fn new(can_skip: bool) -> Self {
        Self {
            value: Zeroizing::new(String::new()),
            error: None,
            busy: false,
            can_skip,
            show: false,
        }
    }
}

/// Modale de création du coffre.
#[derive(Default)]
pub struct CreateVault {
    pub password: Zeroizing<String>,
    pub confirm: Zeroizing<String>,
    pub error: Option<String>,
    pub busy: bool,
}

/// Transmet un `Vault` (ni `Clone` ni `Debug` exposant) à travers un message, une seule fois.
#[derive(Clone)]
pub struct VaultHandoff(Arc<Mutex<Option<Vault>>>);

impl VaultHandoff {
    fn new(vault: Vault) -> Self {
        Self(Arc::new(Mutex::new(Some(vault))))
    }

    fn take(&self) -> Option<Vault> {
        self.0.lock().ok().and_then(|mut v| v.take())
    }
}

impl fmt::Debug for VaultHandoff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultHandoff(***)")
    }
}

/// File d'écritures : une seule à la fois ; une demande pendant une écriture en relance une
/// (avec l'état le plus récent) à la fin.
#[derive(Debug, Default)]
pub struct SaveQueue {
    saving: bool,
    again: bool,
}

impl SaveQueue {
    /// Vrai s'il faut lancer une écriture maintenant.
    pub fn request(&mut self) -> bool {
        if self.saving {
            self.again = true;
            false
        } else {
            self.saving = true;
            true
        }
    }

    /// Fin d'une écriture ; vrai s'il faut en relancer une.
    pub fn finished(&mut self) -> bool {
        self.saving = false;
        std::mem::take(&mut self.again) && self.request()
    }
}

#[derive(Debug, Clone)]
pub enum VaultMessage {
    StatusClicked,
    UnlockInput(String),
    ToggleShow,
    Unlock,
    Unlocked(Result<VaultHandoff, String>),
    Skip,
    CreatePassword(String),
    CreateConfirm(String),
    Create,
    Created(Result<VaultHandoff, String>),
    CancelCreate,
    Saved(Result<(), String>),
    Forget(u64),
    /// Oublier le secret d'une action à la connexion.
    ForgetAction(u64),
}

/// Exécute une opération lente du coffre hors du fil de l'interface.
async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> sshrust_vault::Result<T> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(job).await {
        Ok(result) => result.map_err(|e| crate::errors::vault(&e)),
        Err(e) => Err(e.to_string()),
    }
}

fn run_save(job: SaveJob) -> Task<Message> {
    Task::perform(blocking(move || job.write()), |result| {
        Message::Vault(VaultMessage::Saved(result))
    })
}

fn master(value: &Zeroizing<String>) -> SecretString {
    SecretString::from(value.as_str().to_owned())
}

impl App {
    /// Secret enregistré pour un hôte, si le coffre est ouvert.
    pub(crate) fn vault_secret(&self, host_id: u64) -> Option<Zeroizing<String>> {
        self.vault.vault()?.get(host_id)
    }

    pub(crate) fn vault_contains(&self, host_id: u64) -> bool {
        self.vault.vault().is_some_and(|v| v.contains(host_id))
    }

    /// Enregistre un secret dans le coffre ouvert (écriture en arrière-plan).
    pub(crate) fn store_secret(
        &mut self,
        host_id: u64,
        secret: Zeroizing<String>,
    ) -> Task<Message> {
        let VaultState::Unlocked(vault) = &mut self.vault else {
            return Task::none();
        };
        match vault.set(host_id, secret) {
            Ok(_) => self.request_vault_save(),
            Err(e) => {
                self.notice = Some((crate::errors::vault(&e), true));
                Task::none()
            }
        }
    }

    /// Enregistre le secret d'une action à la connexion (écriture en arrière-plan).
    pub(crate) fn store_action_secret(
        &mut self,
        action: u64,
        secret: Zeroizing<String>,
    ) -> Task<Message> {
        let VaultState::Unlocked(vault) = &mut self.vault else {
            return Task::none();
        };
        match vault.set_action(action, secret) {
            Ok(_) => self.request_vault_save(),
            Err(e) => {
                self.notice = Some((crate::errors::vault(&e), true));
                Task::none()
            }
        }
    }

    /// Secrets saisis dans le formulaire pour les mots de passe à la demande (alignés sur
    /// `ids`) : dans le trousseau s'il est ouvert, sinon ils seront demandés au premier envoi.
    pub(crate) fn store_password_secrets(
        &mut self,
        ids: &[u64],
        pending: Vec<Option<Zeroizing<String>>>,
    ) -> Task<Message> {
        let secrets: Vec<(u64, Zeroizing<String>)> = ids
            .iter()
            .zip(pending)
            .filter_map(|(&id, secret)| secret.map(|s| (id, s)))
            .collect();
        if secrets.is_empty() {
            return Task::none();
        }
        let VaultState::Unlocked(vault) = &mut self.vault else {
            self.notice = Some((t!("passwords-vault-closed"), false));
            return Task::none();
        };
        for (id, secret) in secrets {
            if let Err(e) = vault.set_action(id, secret) {
                self.notice = Some((crate::errors::vault(&e), true));
                return Task::none();
            }
        }
        self.request_vault_save()
    }

    /// Oublie les secrets des actions qui n'existent plus (action, hôte ou dossier
    /// supprimés). Un coffre verrouillé garde les siens jusqu'à la prochaine fois.
    pub(crate) fn prune_action_secrets(&mut self) -> Task<Message> {
        let Ok(store) = &self.store else {
            return Task::none();
        };
        let alive = store.secret_ids();
        self.remembered_actions.retain(|id, _| alive.contains(id));
        let VaultState::Unlocked(vault) = &mut self.vault else {
            return Task::none();
        };
        let orphans: Vec<u64> = vault
            .action_ids()
            .into_iter()
            .filter(|id| !alive.contains(id))
            .collect();
        if orphans.is_empty() {
            return Task::none();
        }
        for id in orphans {
            if let Err(e) = vault.remove_action(id) {
                self.notice = Some((crate::errors::vault(&e), true));
                return Task::none();
            }
        }
        self.request_vault_save()
    }

    /// Hôte supprimé : rien ne reste sous son identifiant (accès Docker des plugins, secrets
    /// en mémoire et dans le trousseau). Trousseau fermé : son secret est oublié au prochain
    /// déverrouillage.
    pub(crate) fn forget_deleted_host(&mut self, host_id: u64) -> Task<Message> {
        self.remembered_sudo.remove(&host_id);
        self.docker.links.remove(&host_id);
        self.docker.opening.remove(&host_id);
        if let Err(e) = self.plugins.forget_docker_host(host_id) {
            self.error(t!("plugins-save-failed", error = e.to_string()));
        }
        if matches!(self.vault, VaultState::Locked) {
            self.settings.secrets_to_forget.push(host_id);
            self.save_settings();
        }
        let secret = self.forget_secret(host_id);
        Task::batch([secret, self.prune_action_secrets()])
    }

    /// Trousseau déverrouillé : oublie les secrets des hôtes supprimés pendant qu'il était
    /// fermé. Une liste d'hôtes illisible ne fait rien perdre.
    fn forget_pending_secrets(&mut self) -> Task<Message> {
        let Ok(store) = &self.store else {
            return Task::none();
        };
        if self.settings.secrets_to_forget.is_empty() {
            return Task::none();
        }
        let mut deleted = std::mem::take(&mut self.settings.secrets_to_forget);
        // Un hôte revenu entre-temps (fichier restauré) garde son secret.
        deleted.retain(|&id| store.raw(id).is_none());
        self.save_settings();
        let mut tasks: Vec<_> = deleted
            .into_iter()
            .map(|id| self.forget_secret(id))
            .collect();
        tasks.push(self.prune_action_secrets());
        Task::batch(tasks)
    }

    /// Oublie le secret d'un hôte (hôte supprimé, ou secret devenu faux).
    pub(crate) fn forget_secret(&mut self, host_id: u64) -> Task<Message> {
        self.remembered.remove(&host_id);
        let VaultState::Unlocked(vault) = &mut self.vault else {
            return Task::none();
        };
        if !vault.contains(host_id) {
            return Task::none();
        }
        match vault.remove(host_id) {
            Ok(_) => self.request_vault_save(),
            Err(e) => {
                self.notice = Some((crate::errors::vault(&e), true));
                Task::none()
            }
        }
    }

    pub(crate) fn request_vault_save(&mut self) -> Task<Message> {
        if !self.save_queue.request() {
            return Task::none();
        }
        match self.vault.vault().map(Vault::save_job) {
            Some(Ok(job)) => run_save(job),
            Some(Err(e)) => {
                self.save_queue.finished();
                self.notice = Some((crate::errors::vault(&e), true));
                Task::none()
            }
            None => {
                self.save_queue.finished();
                Task::none()
            }
        }
    }

    /// Le verrouillage (manuel ou automatique) n'a de sens que si un coffre existe : c'est
    /// son mot de passe maître qui déverrouille.
    pub(crate) fn can_lock(&self) -> bool {
        !matches!(self.vault, VaultState::Absent) && self.lock_screen.is_none()
    }

    /// Verrouille : les secrets déchiffrés et ceux « mémorisés pour la session » sont
    /// détruits (effacés), l'écran de verrouillage recouvre tout.
    pub(crate) fn lock(&mut self) -> Task<Message> {
        if matches!(self.vault, VaultState::Unlocked(_)) {
            self.vault = VaultState::Locked;
        }
        self.remembered.clear();
        self.remembered_actions.clear();
        self.remembered_sudo.clear();
        // Une invite de secret d'action fermée par le verrouillage arrête sa chaîne.
        if let Some(Modal::Secret(SecretPrompt {
            kind: SecretKind::Action { tab, .. },
            ..
        })) = self.modal.take()
            && let Some(tab) = self.tab_mut(tab)
        {
            tab.stop_logon(&t!("logon-stopped"));
        }
        self.lock_screen = Some(LockScreen::new(false));
        iced::widget::operation::focus(UNLOCK_INPUT)
    }

    pub(crate) fn vault_update(&mut self, message: VaultMessage) -> Task<Message> {
        match message {
            VaultMessage::StatusClicked => match &self.vault {
                VaultState::Absent => {
                    self.create_vault = Some(CreateVault::default());
                    return iced::widget::operation::focus(CREATE_INPUT);
                }
                VaultState::Locked => {
                    self.lock_screen = Some(LockScreen::new(true));
                    return iced::widget::operation::focus(UNLOCK_INPUT);
                }
                VaultState::Unlocked(_) => return self.lock(),
            },
            VaultMessage::ToggleShow => {
                if let Some(screen) = &mut self.lock_screen {
                    screen.show = !screen.show;
                }
            }
            VaultMessage::UnlockInput(value) => {
                if let Some(screen) = &mut self.lock_screen {
                    screen.value = Zeroizing::new(value);
                }
            }
            VaultMessage::Unlock => {
                let Some(paths) = &self.paths else {
                    return Task::none();
                };
                let Some(screen) = &mut self.lock_screen else {
                    return Task::none();
                };
                if screen.busy || screen.value.is_empty() {
                    return Task::none();
                }
                screen.busy = true;
                screen.error = None;
                let (path, secret) = (paths.vault_file.clone(), master(&screen.value));
                return Task::perform(
                    blocking(move || Vault::unlock(path, secret).map(VaultHandoff::new)),
                    |result| Message::Vault(VaultMessage::Unlocked(result)),
                );
            }
            VaultMessage::Unlocked(Ok(handoff)) => {
                if let Some(vault) = handoff.take() {
                    self.vault = VaultState::Unlocked(vault);
                    self.lock_screen = None;
                    // L'activité n'est pas suivie sous l'écran de verrouillage : on repart de
                    // maintenant, sinon le coffre se reverrouillerait aussitôt.
                    self.last_activity = Instant::now();
                    return self.forget_pending_secrets();
                }
            }
            VaultMessage::Unlocked(Err(error)) => {
                if let Some(screen) = &mut self.lock_screen {
                    screen.busy = false;
                    screen.error = Some(error);
                    screen.value = Zeroizing::new(String::new());
                }
                return iced::widget::operation::focus(UNLOCK_INPUT);
            }
            VaultMessage::Skip => {
                if self.lock_screen.as_ref().is_some_and(|s| s.can_skip) {
                    self.lock_screen = None;
                    self.last_activity = Instant::now();
                }
            }
            VaultMessage::CreatePassword(value) => {
                if let Some(create) = &mut self.create_vault {
                    create.password = Zeroizing::new(value);
                }
            }
            VaultMessage::CreateConfirm(value) => {
                if let Some(create) = &mut self.create_vault {
                    create.confirm = Zeroizing::new(value);
                }
            }
            VaultMessage::Create => {
                let Some(paths) = &self.paths else {
                    return Task::none();
                };
                let Some(create) = &mut self.create_vault else {
                    return Task::none();
                };
                if create.busy {
                    return Task::none();
                }
                if let Err(problem) = check_master(&create.password, &create.confirm) {
                    create.error = Some(crate::errors::master(problem));
                    return Task::none();
                }
                create.busy = true;
                create.error = None;
                let (path, secret) = (paths.vault_file.clone(), master(&create.password));
                return Task::perform(
                    blocking(move || Vault::create(path, secret).map(VaultHandoff::new)),
                    |result| Message::Vault(VaultMessage::Created(result)),
                );
            }
            VaultMessage::Created(Ok(handoff)) => {
                if let Some(vault) = handoff.take() {
                    self.vault = VaultState::Unlocked(vault);
                    self.create_vault = None;
                    self.notice = Some((t!("vault-created"), false));
                }
            }
            VaultMessage::Created(Err(error)) => {
                if let Some(create) = &mut self.create_vault {
                    create.busy = false;
                    create.error = Some(error);
                }
            }
            VaultMessage::CancelCreate => {
                if !self.create_vault.as_ref().is_some_and(|c| c.busy) {
                    self.create_vault = None;
                }
            }
            VaultMessage::Saved(result) => {
                if let Err(error) = result {
                    self.notice = Some((t!("vault-not-saved", error = error.to_string()), true));
                }
                if self.save_queue.finished() {
                    return match self.vault.vault().map(Vault::save_job) {
                        Some(Ok(job)) => run_save(job),
                        _ => {
                            self.save_queue.finished();
                            Task::none()
                        }
                    };
                }
            }
            VaultMessage::Forget(host_id) => {
                self.menu = None;
                return self.forget_secret(host_id);
            }
            VaultMessage::ForgetAction(action) => {
                self.remembered_actions.remove(&action);
                let VaultState::Unlocked(vault) = &mut self.vault else {
                    return Task::none();
                };
                return match vault.remove_action(action) {
                    Ok(_) => self.request_vault_save(),
                    Err(e) => {
                        self.notice = Some((crate::errors::vault(&e), true));
                        Task::none()
                    }
                };
            }
        }
        Task::none()
    }

    /// Superpose la modale de création et l'écran de verrouillage à `base`.
    pub(crate) fn vault_overlays<'a>(&'a self, base: Element<'a, Message>) -> Element<'a, Message> {
        let mut layers = stack![base];
        if let Some(create) = &self.create_vault {
            layers = layers.push(self.create_vault_view(create));
        }
        if let Some(screen) = &self.lock_screen {
            layers = layers.push(self.lock_screen_view(screen));
        }
        layers.into()
    }

    fn create_vault_view<'a>(&'a self, create: &'a CreateVault) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let submit = (!create.busy).then_some(Message::Vault(VaultMessage::Create));
        let mut content = column![
            text(t!("vault-create-title")).size(t.text.h4).color(c.text),
            text(t!("vault-create-hint", min = MIN_MASTER_LEN))
                .size(t.text.md)
                .color(c.text_muted),
            ui::secret_field(
                t,
                &t!("settings-master"),
                &create.password,
                CREATE_INPUT,
                |v| Message::Vault(VaultMessage::CreatePassword(v)),
                Message::Vault(VaultMessage::Create),
            ),
            ui::secret_field(
                t,
                &t!("settings-master-confirm"),
                &create.confirm,
                CREATE_CONFIRM_INPUT,
                |v| Message::Vault(VaultMessage::CreateConfirm(v)),
                Message::Vault(VaultMessage::Create),
            ),
        ]
        .spacing(t.spacing.x(1.5));
        if let Some(error) = &create.error {
            content = content.push(text(error.as_str()).size(t.text.sm).color(c.error));
        }
        content = content.push(
            row![
                Space::new().width(Length::Fill),
                ui::ghost_button(
                    t,
                    t!("common-cancel"),
                    (!create.busy).then_some(Message::Vault(VaultMessage::CancelCreate))
                ),
                ui::primary_button(
                    t,
                    if create.busy {
                        t!("vault-creating")
                    } else {
                        t!("vault-create")
                    },
                    submit
                ),
            ]
            .spacing(t.spacing.x(1.0)),
        );
        self.overlay_card(content.into(), true)
    }

    fn lock_screen_view<'a>(&'a self, screen: &'a LockScreen) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let submit = (!screen.busy).then_some(Message::Vault(VaultMessage::Unlock));
        // Champ du mot de passe maître avec « Afficher » intégré à droite.
        let input = text_input(&t!("settings-master"), &screen.value)
            .id(UNLOCK_INPUT)
            .secure(!screen.show)
            .on_input(|v| Message::Vault(VaultMessage::UnlockInput(v)))
            .on_submit_maybe(submit.clone())
            .size(t.text.base)
            .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
            .style(move |_, _| text_input::Style {
                background: Background::Color(iced::Color::TRANSPARENT),
                border: Border::default(),
                icon: c.text_muted,
                placeholder: c.text_subtle,
                value: c.text,
                selection: c.primary_tint,
            });
        let radius = t.radius.md;
        let error = screen.error.is_some();
        let field = container(
            row![
                input,
                ui::ghost_button(
                    t,
                    if screen.show {
                        t!("common-hide")
                    } else {
                        t!("common-show")
                    },
                    Some(Message::Vault(VaultMessage::ToggleShow))
                ),
            ]
            .align_y(Alignment::Center),
        )
        .padding(iced::Padding {
            right: t.spacing.x(0.5),
            ..iced::Padding::ZERO
        })
        .style(move |_| container::Style {
            background: Some(Background::Color(c.background)),
            border: Border {
                color: if error { c.error } else { c.primary },
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        });
        let unlock = container(ui::primary_button(
            t,
            if screen.busy {
                t!("vault-unlocking")
            } else {
                t!("vault-unlock")
            },
            submit,
        ))
        .center_x(Length::Fill);
        let mut content = column![
            ui::logo(t, 40.0, false),
            text(t!("vault-card-locked"))
                .size(t.text.lock)
                .color(c.text),
            text(t!("vault-lock-prompt"))
                .size(t.text.md)
                .color(c.text_muted),
            Space::new().height(t.spacing.x(1.0)),
            field,
        ]
        .spacing(t.spacing.x(1.5))
        .align_x(Alignment::Center);
        if let Some(error) = &screen.error {
            content = content.push(text(error.as_str()).size(t.text.sm).color(c.error));
        }
        content = content.push(unlock);
        if screen.can_skip {
            content = content.push(ui::link_button(
                t,
                t!("vault-skip"),
                (!screen.busy).then_some(Message::Vault(VaultMessage::Skip)),
            ));
        }
        let delay = t!(
            "auto-lock-status",
            minutes = self.settings.auto_lock_minutes
        );
        content = content
            .push(
                container(Space::new())
                    .width(Length::Fill)
                    .height(1)
                    .style(move |_| ui::surface(c.border, None)),
            )
            .push(text(delay).size(t.text.sm).color(c.text_subtle));
        let card = container(content)
            .width(400)
            .padding([t.spacing.x(3.5), t.spacing.x(3.5)])
            .style(move |_| ui::modal(t));
        // Fond OPAQUE : rien de l'application (sessions comprises) n'est visible dessous.
        opaque(
            container(
                column![
                    Space::new().height(Length::Fill),
                    card,
                    Space::new().height(Length::Fill),
                    text(t!("vault-local-only"))
                        .size(t.text.sm)
                        .color(c.text_subtle),
                ]
                .width(Length::Fill)
                .align_x(Alignment::Center)
                .padding(t.spacing.x(4.0)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| ui::surface(c.background, None)),
        )
    }

    /// Carte centrée sur un fond semi-transparent (`see_through`) ou opaque.
    fn overlay_card<'a>(
        &'a self,
        content: Element<'a, Message>,
        see_through: bool,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let radius = t.radius.lg;
        let card = container(content)
            .width(440)
            .padding(t.spacing.x(3.0))
            .style(move |_| container::Style {
                background: Some(Background::Color(c.modal_nav)),
                border: Border {
                    color: c.border_strong,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            });
        let backdrop = if see_through {
            iced::Color {
                a: 0.7,
                ..c.background
            }
        } else {
            c.background
        };
        opaque(
            container(container(card).align_x(Alignment::Center))
                .center(Length::Fill)
                .style(move |_| ui::surface(backdrop, None)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locks_only_after_the_full_idle_delay() {
        let t0 = Instant::now();
        let after = Duration::from_secs(15 * 60);
        assert!(!should_lock(t0, t0, after));
        assert!(!should_lock(t0, t0 + Duration::from_secs(899), after));
        assert!(should_lock(t0, t0 + Duration::from_secs(900), after));
        assert!(should_lock(t0, t0 + Duration::from_secs(5000), after));
        // Horloge qui « recule » (activité plus récente que `now`) : pas de verrouillage.
        assert!(!should_lock(t0 + Duration::from_secs(10), t0, after));
    }

    #[test]
    fn check_interval_is_bounded() {
        assert_eq!(check_interval(AUTO_LOCK_AFTER), Duration::from_secs(30));
        assert_eq!(
            check_interval(Duration::from_secs(20)),
            Duration::from_secs(5)
        );
        assert_eq!(
            check_interval(Duration::from_secs(2)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn save_queue_never_runs_two_writes_and_replays_the_latest() {
        let mut q = SaveQueue::default();
        assert!(q.request(), "première écriture lancée");
        assert!(!q.request(), "pas de seconde écriture en parallèle");
        assert!(!q.request());
        assert!(
            q.finished(),
            "une écriture de rattrapage (état le plus récent)"
        );
        assert!(!q.finished(), "puis plus rien");
        assert!(q.request());
    }

    /// Un hôte supprimé trousseau fermé ne laisse rien : ni accès Docker, ni secret une fois
    /// le trousseau ouvert ; l'hôte créé ensuite n'hérite de rien, les autres gardent tout.
    #[test]
    fn a_deleted_host_leaves_nothing_behind() {
        let root = crate::plugins::tests::temp_dir();
        let paths = crate::storage::Paths {
            hosts_file: root.join("hosts.toml"),
            home: root.join("home"),
            ssh_config: root.join("ssh_config"),
            known_hosts: root.join("known_hosts"),
            ssh_known_hosts: root.join("openssh_known_hosts"),
            vault_file: root.join("vault.age"),
        };
        // Fichier d'une version précédente : petits identifiants.
        std::fs::write(
            &paths.hosts_file,
            "version = 1\n\
             [[hosts]]\nid = 1\nname = \"garde\"\naddress = \"a\"\nport = 22\nuser = \"u\"\n\
             auth = { method = \"password\" }\n\
             [[hosts]]\nid = 2\nname = \"retire\"\naddress = \"b\"\nport = 22\nuser = \"u\"\n\
             auth = { method = \"password\" }\n",
        )
        .unwrap();
        let mut vault = Vault::create(
            paths.vault_file.clone(),
            SecretString::from("maitre-de-test"),
        )
        .unwrap();
        for id in [1, 2] {
            let _ = vault
                .set(id, Zeroizing::new(format!("secret-{id}")))
                .unwrap();
        }
        let settings_path = root.join("settings.toml");
        let mut app = App::with(
            Some(paths),
            crate::settings::Settings::default(),
            Some(settings_path.clone()),
        );
        app.plugins = crate::plugins::tests::install(&root, "\"docker\"");
        let found = app.plugins.entries[0].found.clone();
        let approvals = app.plugins.approvals.as_mut().unwrap();
        approvals
            .approve(&found, &[sshrust_plugin::api::Permission::Docker])
            .unwrap();
        for id in [1, 2] {
            approvals.set_docker_host("hello", id, true).unwrap();
        }
        let docker_hosts = |app: &App| {
            let approvals = app.plugins.approvals.as_ref().unwrap();
            approvals.get("hello").unwrap().docker_hosts.clone()
        };

        assert!(matches!(app.vault, VaultState::Locked));
        let _ = app.update(Message::Vault(VaultMessage::Skip));
        app.modal = Some(Modal::ConfirmDelete(2));
        let _ = app.update(Message::ConfirmDelete);
        assert_eq!(docker_hosts(&app), [1]);
        // Retenu sur le disque : l'app peut être fermée avant le déverrouillage.
        let saved = crate::settings::Settings::load(&settings_path);
        assert_eq!(saved.secrets_to_forget, [2]);

        let _ = app.update(Message::Vault(VaultMessage::Unlocked(Ok(
            VaultHandoff::new(vault),
        ))));
        assert!(app.vault_contains(1), "le secret d'un autre hôte reste");
        assert!(!app.vault_contains(2));
        let saved = crate::settings::Settings::load(&settings_path);
        assert!(saved.secrets_to_forget.is_empty());

        let store = app.store.as_mut().unwrap();
        let mut new = store.raw(1).unwrap().clone();
        new.id = 0;
        new.name = "nouveau".into();
        let new = store.upsert(new);
        assert!(!app.vault_contains(new));
        assert!(!docker_hosts(&app).contains(&new));
    }

    #[test]
    fn handoff_gives_the_vault_once_and_hides_it() {
        let dir = std::env::temp_dir().join(format!("sshrust-handoff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("absent.age");
        // Un coffre réel coûterait ~1 s : on vérifie seulement le masquage du Debug.
        let empty = VaultHandoff(Arc::new(Mutex::new(None)));
        assert!(empty.take().is_none());
        assert_eq!(format!("{empty:?}"), "VaultHandoff(***)");
        assert!(!Vault::exists(&path));
    }
}
