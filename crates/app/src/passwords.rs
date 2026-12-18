//! Mots de passe de serveur à la demande (étape 25) : `sudo`, `su`, `enable`… tapés dans la
//! session sans les recopier, TOUJOURS après un geste de l'utilisateur (raccourci, bouton,
//! palette ou clic sur la proposition). Ce module est pur : repérer une invite sur la ligne
//! du curseur, préparer les octets envoyés, éditer la liste dans le formulaire.

use std::collections::HashSet;

use iced::widget::{Space, checkbox, column, container, row, text};
use iced::{Alignment, Element, Length, Task};
use sshrust_core::{MAX_PASSWORDS, SessionPassword, Zeroizing};
use sshrust_terminal::Screen;

use crate::app::{App, Message, Modal, SecretKind, SecretPrompt};
use crate::palette::Filter;
use crate::session::TabId;
use crate::tab::Tab;
use crate::theme::Theme;
use crate::{t, ui};

/// Mots qui font d'une ligne terminée par « : » une invite de mot de passe (casse ignorée).
const PROMPT_WORDS: [&str; 4] = ["password", "passphrase", "mot de passe", "passcode"];

/// Longueur maximale d'une ligne examinée (une invite est courte).
const MAX_PROMPT_LEN: usize = 200;

/// Texte de la ligne du curseur, jusqu'au curseur : là où le serveur attend la saisie.
/// `None` si la vue n'est pas en bas de l'historique ou si le curseur est masqué.
pub fn cursor_line(screen: &Screen) -> Option<String> {
    let cursor = screen.cursor.as_ref()?;
    if screen.display_offset != 0 || cursor.row >= screen.rows {
        return None;
    }
    let line: String = screen
        .row(cursor.row)
        .iter()
        .take(cursor.col)
        .filter(|c| !c.spacer)
        .map(|c| c.c)
        .collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Invite habituelle : `[sudo] password for test:`, `Password:`, `Mot de passe :`,
/// `Enter passphrase for key …:`. Une ligne qui ne se termine pas par « : » (« password
/// changed », un message d'erreur) n'en est pas une.
pub fn is_password_prompt(line: &str) -> bool {
    let line = line.trim_end();
    if line.chars().count() > MAX_PROMPT_LEN || !line.ends_with(':') {
        return false;
    }
    let lower = line.to_lowercase();
    PROMPT_WORDS.iter().any(|w| lower.contains(w))
}

/// Mot de passe à proposer pour la ligne `line` : celui dont l'invite propre apparaît, sinon
/// (invite habituelle) le premier sans invite propre, sinon le premier.
pub fn proposal(line: &str, passwords: &[SessionPassword]) -> Option<usize> {
    if line.chars().count() > MAX_PROMPT_LEN {
        return None;
    }
    if let Some(i) = passwords
        .iter()
        .position(|p| !p.prompt.trim().is_empty() && line.contains(p.prompt.trim()))
    {
        return Some(i);
    }
    if passwords.is_empty() || !is_password_prompt(line) {
        return None;
    }
    Some(
        passwords
            .iter()
            .position(|p| p.prompt.trim().is_empty())
            .unwrap_or(0),
    )
}

/// Octets envoyés : le mot de passe comme une frappe (sans caractère de contrôle, donc sans
/// ESC ni saut de ligne caché), suivi d'Entrée si demandé. Effacés après usage.
pub fn encode(secret: &str, enter: bool) -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(secret.len() + 1));
    let mut buffer = [0u8; 4];
    for c in secret.chars().filter(|c| !c.is_control()) {
        bytes.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
    }
    buffer.fill(0);
    if enter {
        bytes.push(b'\r');
    }
    bytes
}

/// Modification de la liste dans le formulaire.
#[derive(Debug, Clone)]
pub enum PasswordEdit {
    Name(String),
    Prompt(String),
    Enter(bool),
    Secret(String),
    Add,
    Remove(usize),
    Raise(usize),
}

/// Mot de passe en cours de saisie. Le secret est facultatif : vide, il sera demandé (et
/// proposé à l'enregistrement dans le trousseau) au premier envoi.
#[derive(Debug, Clone)]
pub struct PasswordDraft {
    pub name: String,
    pub prompt: String,
    pub enter: bool,
    pub secret: Zeroizing<String>,
    pub error: Option<String>,
}

impl Default for PasswordDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            prompt: String::new(),
            enter: true,
            secret: Zeroizing::new(String::new()),
            error: None,
        }
    }
}

impl PasswordDraft {
    /// Applique une modification à la liste et aux secrets en attente (alignés sur elle).
    pub fn apply(
        &mut self,
        edit: PasswordEdit,
        passwords: &mut Vec<SessionPassword>,
        secrets: &mut Vec<Option<Zeroizing<String>>>,
    ) {
        secrets.resize(passwords.len(), None);
        match edit {
            PasswordEdit::Name(v) => self.name = v,
            PasswordEdit::Prompt(v) => self.prompt = v,
            PasswordEdit::Enter(v) => self.enter = v,
            PasswordEdit::Secret(v) => self.secret = Zeroizing::new(v),
            PasswordEdit::Add => {
                let name = self.name.trim().to_owned();
                if passwords.len() >= MAX_PASSWORDS {
                    self.error = Some(t!("passwords-error-too-many", max = MAX_PASSWORDS));
                    return;
                }
                if name.is_empty() {
                    self.error = Some(t!("passwords-error-name"));
                    return;
                }
                passwords.push(SessionPassword {
                    id: 0,
                    name,
                    prompt: self.prompt.trim_matches(['\r', '\n']).to_owned(),
                    enter: self.enter,
                });
                let secret = std::mem::take(&mut self.secret);
                secrets.push((!secret.is_empty()).then_some(secret));
                *self = Self::default();
                return;
            }
            PasswordEdit::Remove(i) if i < passwords.len() => {
                passwords.remove(i);
                secrets.remove(i);
            }
            PasswordEdit::Raise(i) if i > 0 && i < passwords.len() => {
                passwords.swap(i - 1, i);
                secrets.swap(i - 1, i);
            }
            PasswordEdit::Remove(_) | PasswordEdit::Raise(_) => return,
        }
        self.error = None;
    }
}

/// Éditeur de la liste (formulaire d'hôte et réglages de dossier). `stored` : identifiants
/// dont le secret est dans le trousseau.
pub fn editor<'a, M: Clone + 'a>(
    t: &Theme,
    passwords: &'a [SessionPassword],
    secrets: &'a [Option<Zeroizing<String>>],
    stored: &HashSet<u64>,
    draft: &'a PasswordDraft,
    on: impl Fn(PasswordEdit) -> M + Clone + 'a,
) -> Element<'a, M> {
    let c = t.colors;
    let mut list = column![].spacing(t.spacing.x(0.75));
    for (i, password) in passwords.iter().enumerate() {
        let status = if secrets.get(i).is_some_and(Option::is_some) {
            t!("passwords-secret-pending")
        } else if stored.contains(&password.id) {
            t!("passwords-secret-stored")
        } else {
            t!("passwords-secret-asked")
        };
        let prompt = if password.prompt.trim().is_empty() {
            t!("passwords-usual-prompts")
        } else {
            t!("passwords-own-prompt", prompt = password.prompt.as_str())
        };
        list = list.push(
            row![
                column![
                    text(password.name.as_str()).size(t.text.base).color(c.text),
                    text(format!("{prompt} · {status}"))
                        .size(t.text.sm)
                        .color(c.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                ui::ghost_button(t, "↑", (i > 0).then(|| on(PasswordEdit::Raise(i)))),
                ui::ghost_button(t, t!("common-delete"), Some(on(PasswordEdit::Remove(i)))),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        );
    }
    if passwords.is_empty() {
        list = list.push(ui::caption(t, t!("passwords-none")));
    }

    let label = |s: String| text(s).size(t.text.sm).color(c.text_muted).width(110);
    let name = ui::text_field(t, &t!("passwords-name-placeholder"), &draft.name, false, {
        let on = on.clone();
        move |v| on(PasswordEdit::Name(v))
    });
    let prompt = ui::text_field(
        t,
        &t!("passwords-prompt-placeholder"),
        &draft.prompt,
        false,
        {
            let on = on.clone();
            move |v| on(PasswordEdit::Prompt(v))
        },
    );
    let secret = ui::masked_field(
        t,
        &t!("passwords-secret-placeholder"),
        draft.secret.as_str(),
        {
            let on = on.clone();
            move |v| on(PasswordEdit::Secret(v))
        },
    );
    let mut add = column![
        row![
            label(t!("passwords-name")),
            container(name).width(Length::Fill)
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            label(t!("passwords-prompt")),
            container(prompt).width(Length::Fill)
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            label(t!("passwords-secret")),
            container(secret).width(Length::Fill)
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            checkbox(draft.enter)
                .label(t!("passwords-enter"))
                .on_toggle({
                    let on = on.clone();
                    move |v| on(PasswordEdit::Enter(v))
                })
                .size(t.text.base)
                .text_size(t.text.md),
            iced::widget::Space::new().width(Length::Fill),
            ui::secondary_button(t, t!("passwords-add"), Some(on(PasswordEdit::Add))),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
    ]
    .spacing(t.spacing.x(1.0));
    if let Some(error) = &draft.error {
        add = add.push(text(error.as_str()).size(t.text.sm).color(c.error));
    }
    add = add.push(ui::caption(t, t!("passwords-hint")));
    column![list, add].spacing(t.spacing.x(2.0)).into()
}

// ---------------------------------------------------------------------------------------
// Dans l'app : envoi après un geste, à la SEULE session concernée.

impl App {
    /// Mots de passe (résolus : ceux du dossier si l'hôte n'en a pas) de l'hôte de l'onglet.
    pub(crate) fn tab_passwords(&self, tab: TabId) -> Vec<SessionPassword> {
        self.tabs
            .iter()
            .find(|t| t.id == tab)
            .and_then(|t| self.host(t.connection.host_id))
            .map(|h| h.passwords.clone())
            .unwrap_or_default()
    }

    /// Proposition à afficher pour cet onglet : (mot de passe proposé, tous ceux de l'hôte).
    pub(crate) fn password_proposal(&self, tab: &Tab) -> Option<(usize, Vec<SessionPassword>)> {
        if !self.settings.password_prompts {
            return None;
        }
        let line = tab.password_prompt()?;
        let passwords = self.tab_passwords(tab.id);
        let index = proposal(line, &passwords)?;
        Some((index, passwords))
    }

    /// Tape le mot de passe `id` dans la session `tab` : mémorisé, sinon trousseau, sinon
    /// invite masquée. Telnet : demandé À CHAQUE fois (il part en clair), jamais conservé.
    pub(crate) fn type_password(&mut self, tab: TabId, id: u64) -> Task<Message> {
        let Some(entry) = self.tab_passwords(tab).into_iter().find(|p| p.id == id) else {
            return Task::none();
        };
        let Some(host_id) = self
            .tabs
            .iter()
            .find(|t| t.id == tab && t.is_connected())
            .map(|t| t.connection.host_id)
        else {
            return Task::none();
        };
        let telnet = self.tab_is_telnet(tab);
        let known = self
            .remembered_actions
            .get(&id)
            .cloned()
            .or_else(|| self.vault.vault().and_then(|v| v.action(id)))
            .filter(|_| !telnet);
        if let Some(secret) = known {
            if let Some(tab) = self.tab_mut(tab) {
                tab.send_password(&secret, entry.enter);
            }
            return Task::none();
        }
        // Une autre fenêtre est ouverte (ou l'écran de verrouillage) : rien n'est envoyé.
        if self.modal.is_some() || self.lock_screen.is_some() {
            return Task::none();
        }
        self.modal = Some(Modal::Secret(SecretPrompt {
            host_id,
            kind: SecretKind::SessionPassword { tab, password: id },
            value: Zeroizing::new(String::new()),
            remember: false,
            save_to_vault: self.vault.vault().is_some() && !telnet,
            reconnect_tab: None,
        }));
        iced::widget::operation::focus(crate::app::SECRET_INPUT)
    }

    /// Mot de passe saisi dans l'invite : envoyé à SA session, puis mémorisé ou enregistré
    /// si demandé (jamais pour Telnet).
    pub(crate) fn password_submitted(
        &mut self,
        tab: TabId,
        id: u64,
        value: Zeroizing<String>,
        remember: bool,
        save_to_vault: bool,
    ) -> Task<Message> {
        let telnet = self.tab_is_telnet(tab);
        let enter = self
            .tab_passwords(tab)
            .iter()
            .find(|p| p.id == id)
            .is_none_or(|p| p.enter);
        if let Some(tab) = self.tab_mut(tab).filter(|t| t.is_connected()) {
            tab.send_password(&value, enter);
        }
        if telnet {
            return Task::none();
        }
        if remember {
            self.remembered_actions.insert(id, value.clone());
        }
        if save_to_vault {
            self.store_action_secret(id, value)
        } else {
            Task::none()
        }
    }

    /// Ctrl+Maj+P : le mot de passe proposé pour l'invite affichée, sinon le seul de l'hôte,
    /// sinon la palette sur « Mots de passe ». Aucun : la section du formulaire s'ouvre.
    pub(crate) fn password_shortcut(&mut self) -> Task<Message> {
        let Some(tab) = self
            .active
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
        else {
            return Task::none();
        };
        let (id, host_id) = (tab.id, tab.connection.host_id);
        let passwords = self.tab_passwords(id);
        if passwords.is_empty() {
            return self.update(Message::EditPasswords(host_id));
        }
        let proposed = tab
            .password_prompt()
            .and_then(|line| proposal(line, &passwords));
        match (proposed, passwords.len()) {
            (Some(i), _) => self.type_password(id, passwords[i].id),
            (None, 1) => self.type_password(id, passwords[0].id),
            _ => self.open_palette_with(Filter::Passwords),
        }
    }

    /// Bouton « Mot de passe » de l'en-tête de session (si l'hôte en a).
    pub(crate) fn password_header_button<'a>(&self, tab: &Tab) -> Option<Element<'a, Message>> {
        if !tab.is_connected() || self.tab_passwords(tab.id).is_empty() {
            return None;
        }
        Some(ui::link_button(
            &self.theme,
            t!("passwords-type"),
            Some(Message::PasswordButton(tab.id)),
        ))
    }

    /// Barre de proposition, superposée en haut à droite du terminal (la grille ne change
    /// pas, et l'invite, en bas le plus souvent, reste visible) : rien ne part sans un clic.
    pub(crate) fn password_bar<'a>(&'a self, tab: &'a Tab) -> Option<Element<'a, Message>> {
        let (index, passwords) = self.password_proposal(tab)?;
        let t = &self.theme;
        let c = t.colors;
        let id = tab.id;
        let entry = &passwords[index];
        let mut actions = row![
            text(t!("passwords-bar")).size(t.text.md).color(c.text),
            Space::new().width(t.spacing.x(1.0)),
            ui::primary_button(
                t,
                t!("passwords-bar-type", name = entry.name.as_str()),
                Some(Message::TypePassword(id, entry.id)),
            ),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center);
        if passwords.len() > 1 {
            actions = actions.push(ui::ghost_button(
                t,
                t!("passwords-bar-other"),
                Some(Message::ChoosePassword(id)),
            ));
        }
        actions = actions.push(ui::ghost_button(
            t,
            t!("passwords-bar-dismiss"),
            Some(Message::DismissPasswordPrompt(id)),
        ));
        let radius = t.radius.md;
        let panel = container(actions)
            .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(c.surface)),
                border: iced::Border {
                    color: c.accent,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..Default::default()
            });
        // Sous la barre de recherche si elle est ouverte.
        let top = if tab.search.is_some() {
            t.spacing.x(8.0)
        } else {
            t.spacing.x(1.5)
        };
        Some(
            container(panel)
                .padding(iced::Padding {
                    top,
                    ..iced::Padding::new(t.spacing.x(1.5))
                })
                .width(Length::Fill)
                .align_x(Alignment::End)
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn password(name: &str, prompt: &str) -> SessionPassword {
        SessionPassword {
            id: 1,
            name: name.into(),
            prompt: prompt.into(),
            enter: true,
        }
    }

    #[test]
    fn usual_prompts_are_recognized_without_false_alarms() {
        for line in [
            "[sudo] password for test:",
            "Password:",
            "test@web-01's password:",
            "Mot de passe :",
            "Enter passphrase for key '/home/u/.ssh/id_ed25519':",
            "Old Password:",
        ] {
            assert!(is_password_prompt(line), "{line}");
        }
        for line in [
            "passwd: password updated successfully",
            "Password changed",
            "Sorry, try again.",
            "test@web-01:~$",
            "Switch#",
            "",
        ] {
            assert!(!is_password_prompt(line), "{line}");
        }
        assert!(!is_password_prompt(&format!(
            "{}password:",
            "x".repeat(300)
        )));
    }

    #[test]
    fn the_proposed_password_follows_its_own_prompt() {
        let list = [password("enable", "Enable secret:"), password("sudo", "")];
        assert_eq!(proposal("[sudo] password for test:", &list), Some(1));
        assert_eq!(proposal("Enable secret:", &list), Some(0));
        assert_eq!(proposal("test@web-01:~$", &list), None);
        assert_eq!(proposal("Password:", &[]), None);
        // Seulement des invites propres : l'invite habituelle propose le premier.
        assert_eq!(proposal("Password:", &[password("root", "Root:")]), Some(0));
    }

    #[test]
    fn the_secret_is_sent_as_typed_text_without_control_characters() {
        assert_eq!(
            encode("s3cr\u{e9}t", true).as_slice(),
            "s3crét\r".as_bytes()
        );
        assert_eq!(encode("a\u{1b}[31m\nb", false).as_slice(), b"a[31mb");
    }

    #[test]
    fn the_draft_adds_named_passwords_with_aligned_secrets() {
        let (mut list, mut secrets) = (Vec::new(), Vec::new());
        let mut draft = PasswordDraft::default();
        draft.apply(PasswordEdit::Add, &mut list, &mut secrets);
        assert!(draft.error.is_some(), "nom exigé");
        for edit in [
            PasswordEdit::Name(" sudo ".into()),
            PasswordEdit::Secret("pw".into()),
            PasswordEdit::Add,
            PasswordEdit::Name("enable".into()),
            PasswordEdit::Enter(false),
            PasswordEdit::Add,
        ] {
            draft.apply(edit, &mut list, &mut secrets);
        }
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].enter), ("sudo", true));
        assert!(!list[1].enter);
        assert_eq!(secrets[0].as_ref().map(|s| s.as_str()), Some("pw"));
        assert!(secrets[1].is_none(), "secret demandé au premier envoi");
        draft.apply(PasswordEdit::Raise(1), &mut list, &mut secrets);
        assert_eq!(list[0].name, "enable");
        assert!(secrets[0].is_none() && secrets[1].is_some());
        draft.apply(PasswordEdit::Remove(1), &mut list, &mut secrets);
        assert_eq!((list.len(), secrets.len()), (1, 1));
        assert!(draft.secret.is_empty(), "brouillon vidé après l'ajout");
    }

    /// Dans l'app : deux sessions, seul l'hôte `web` a des mots de passe.
    mod in_the_app {
        use sshrust_core::{Host, HostAuth, HostStore};
        use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

        use super::*;
        use crate::app::{App, Message, Modal, SecretKind};
        use crate::session::{Command, SessionEvent};
        use crate::settings::Settings;

        fn host(name: &str, passwords: Vec<SessionPassword>) -> Host {
            Host {
                passwords,
                id: 0,
                name: name.into(),
                address: format!("{name}.example"),
                port: 22,
                user: "admin".into(),
                auth: HostAuth::Agent,
                group: None,
                tags: Vec::new(),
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
                protocol: Default::default(),
                serial: None,
            }
        }

        fn app(web: Vec<SessionPassword>) -> (App, Vec<UnboundedReceiver<Command>>) {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "sshrust-passwords-{}-{}",
                std::process::id(),
                N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut store = HostStore::load(dir.join("hosts.toml")).unwrap();
            let ids: Vec<u64> = [host("web", web), host("db", Vec::new())]
                .into_iter()
                .map(|h| store.upsert(h))
                .collect();
            // Chemins nécessaires au formulaire d'hôte (Ctrl+Maj+P sans mot de passe).
            let paths = crate::storage::Paths {
                hosts_file: dir.join("hosts.toml"),
                home: dir.join("home"),
                ssh_config: dir.join("ssh_config"),
                known_hosts: dir.join("known_hosts"),
                ssh_known_hosts: dir.join("openssh_known_hosts"),
                vault_file: dir.join("vault.age"),
            };
            let mut app = App::with(Some(paths), Settings::default(), None);
            app.store = Ok(store);
            let mut receivers = Vec::new();
            for (tab_id, host_id) in [(1, ids[0]), (2, ids[1])] {
                let mut tab = crate::tab::tests::tab();
                tab.id = tab_id;
                tab.connection.host_id = host_id;
                app.tabs.push(tab);
                let (sender, receiver) = unbounded_channel();
                let _ = app.update(Message::Session((
                    tab_id,
                    SessionEvent::Ready(sender, None),
                )));
                receivers.push(receiver);
            }
            app.active = Some(1);
            (app, receivers)
        }

        fn output(app: &mut App, tab: u64, text: &str) {
            let _ = app.update(Message::Session((
                tab,
                SessionEvent::Output(text.as_bytes().to_vec()),
            )));
            if let Some(tab) = app.tab_mut(tab) {
                tab.refresh_if_stale();
            }
        }

        /// Octets envoyés ; `secret` = au moins un envoi marqué secret (effacé après usage).
        fn written(receiver: &mut UnboundedReceiver<Command>) -> (Vec<Vec<u8>>, bool) {
            let (mut out, mut secret) = (Vec::new(), false);
            while let Ok(command) = receiver.try_recv() {
                match command {
                    Command::Write(bytes) => out.push(bytes),
                    Command::WriteSecret(bytes) => {
                        secret = true;
                        out.push(bytes.to_vec());
                    }
                    _ => {}
                }
            }
            (out, secret)
        }

        fn sudo() -> SessionPassword {
            SessionPassword {
                id: 0,
                ..password("sudo", "")
            }
        }

        #[test]
        fn a_password_is_only_sent_after_a_gesture_and_to_its_session() {
            let (mut app, mut rx) = app(vec![sudo()]);
            let id = app.tab_passwords(1)[0].id;
            assert_ne!(id, 0, "identifiant donné par le fichier");
            output(
                &mut app,
                1,
                "web$ sudo -k; sudo true\r\n[sudo] password for admin: ",
            );
            output(&mut app, 2, "[sudo] password for admin: ");
            // Proposé, jamais envoyé tout seul ; rien pour l'hôte sans mot de passe.
            assert!(app.password_proposal(&app.tabs[0]).is_some());
            assert!(app.password_proposal(&app.tabs[1]).is_none());
            assert!(written(&mut rx[0]).0.is_empty() && written(&mut rx[1]).0.is_empty());

            // Clic sur la proposition : invite masquée (ni mémorisé ni trousseau ouvert).
            let _ = app.update(Message::TypePassword(1, id));
            let Some(Modal::Secret(prompt)) = &app.modal else {
                panic!("invite attendue");
            };
            assert!(matches!(
                prompt.kind,
                SecretKind::SessionPassword { tab: 1, password } if password == id
            ));
            let _ = app.update(Message::SecretInput("sudo-pw".into()));
            let _ = app.update(Message::SecretRemember(true));
            let _ = app.update(Message::SecretSubmit);
            assert_eq!(written(&mut rx[0]), (vec![b"sudo-pw\r".to_vec()], true));
            assert!(written(&mut rx[1]).0.is_empty(), "autre session");
            assert!(
                app.password_proposal(&app.tabs[0]).is_none(),
                "plus proposé"
            );

            // Un mot de passe d'un autre hôte n'est jamais tapé dans cette session.
            let _ = app.update(Message::TypePassword(2, id));
            assert!(app.modal.is_none() && written(&mut rx[1]).0.is_empty());

            // Nouvelle invite (mauvais mot de passe) : Ctrl+Maj+P = mémorisé, sans invite.
            output(
                &mut app,
                1,
                "\r\nSorry, try again.\r\n[sudo] password for admin: ",
            );
            assert!(app.password_proposal(&app.tabs[0]).is_some());
            let _ = app.update(Message::PasswordButton(1));
            assert!(app.modal.is_none());
            assert_eq!(written(&mut rx[0]).0, [b"sudo-pw\r".to_vec()]);

            // Session déconnectée : rien.
            app.tabs[0].state = crate::tab::TabState::Exited(Some(0));
            let _ = app.update(Message::TypePassword(1, id));
            assert!(app.modal.is_none() && written(&mut rx[0]).0.is_empty());
        }

        #[test]
        fn telnet_always_asks_and_never_keeps_the_password() {
            let (mut app, mut rx) = app(vec![sudo()]);
            let id = app.tab_passwords(1)[0].id;
            app.remembered_actions
                .insert(id, Zeroizing::new("remembered".into()));
            app.tabs[0].connection.protocol = sshrust_core::Protocol::Telnet;
            let _ = app.update(Message::TypePassword(1, id));
            let Some(Modal::Secret(prompt)) = &app.modal else {
                panic!("invite attendue malgré le mot de passe mémorisé");
            };
            assert!(!prompt.save_to_vault);
            let _ = app.update(Message::SecretInput("telnet-pw".into()));
            let _ = app.update(Message::SecretRemember(true));
            let _ = app.update(Message::SecretSubmit);
            assert_eq!(written(&mut rx[0]).0, [b"telnet-pw\r".to_vec()]);
            assert_eq!(app.remembered_actions[&id].as_str(), "remembered");
        }

        #[test]
        fn the_shortcut_picks_the_proposal_the_only_one_or_the_palette() {
            // Aucun mot de passe : la section du formulaire s'ouvre.
            let (mut empty, _rx) = app(Vec::new());
            let _ = empty.update(Message::PasswordButton(1));
            assert_eq!(
                empty.form.as_ref().map(|f| f.section),
                Some(crate::form::FormSection::Passwords)
            );

            // Deux mots de passe, pas d'invite : la palette sur « Mots de passe ».
            let enable = SessionPassword {
                id: 0,
                ..password("enable", "Enable secret:")
            };
            let (mut app, mut rx) = app(vec![sudo(), enable]);
            let ids: Vec<u64> = app.tab_passwords(1).iter().map(|p| p.id).collect();
            for &id in &ids {
                app.remembered_actions
                    .insert(id, Zeroizing::new(format!("pw-{id}")));
            }
            let _ = app.update(Message::PasswordButton(1));
            let palette = app.palette.as_ref().expect("palette");
            assert_eq!(palette.filter, crate::palette::Filter::Passwords);
            assert_eq!(app.palette_results().len(), 2);
            app.palette = None;
            assert!(written(&mut rx[0]).0.is_empty());

            // Invite propre à « enable » : c'est lui, même s'il est 2e.
            output(&mut app, 1, "Enable secret:");
            let _ = app.update(Message::PasswordButton(1));
            assert_eq!(
                written(&mut rx[0]).0,
                [format!("pw-{}\r", ids[1]).into_bytes()]
            );

            // Proposition coupée dans les réglages : plus de barre.
            output(&mut app, 1, "\r\nPassword:");
            assert!(app.password_proposal(&app.tabs[0]).is_some());
            app.settings.password_prompts = false;
            assert!(app.password_proposal(&app.tabs[0]).is_none());
        }
    }
}
