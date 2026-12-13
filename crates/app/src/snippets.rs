//! Page Snippets (cadre 229 de la maquette) : commandes enregistrées, envoyées comme si
//! elles étaient tapées dans une ou plusieurs sessions ouvertes. Plusieurs sessions =
//! confirmation d'abord. Hors périmètre (masqués) : variables `{{…}}`, filtres par
//! catégorie, exécution sans session et résultats par hôte.

use std::collections::BTreeSet;

use iced::widget::{
    Space, button, column, container, mouse_area, opaque, row, scrollable, stack, text, text_editor,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Task};
use sshrust_core::Snippet;

use crate::app::{App, Message};
use crate::session::TabId;
use crate::ui;

/// Messages de la page Snippets.
#[derive(Debug, Clone)]
pub enum SnippetMsg {
    New,
    Select(u64),
    Query(String),
    Name(String),
    Command(text_editor::Action),
    Run(bool),
    ToggleTarget(TabId),
    Save,
    Delete,
    /// Envoi demandé : direct pour une session, confirmation pour plusieurs.
    Send,
    ConfirmSend,
    CancelSend,
}

/// Snippet en cours d'édition (0 = pas encore enregistré).
pub struct Draft {
    pub id: u64,
    pub name: String,
    pub command: text_editor::Content,
    pub run: bool,
    pub error: Option<&'static str>,
}

impl Draft {
    fn new() -> Self {
        Self {
            id: 0,
            name: String::new(),
            command: text_editor::Content::new(),
            run: true,
            error: None,
        }
    }

    fn from(snippet: &Snippet) -> Self {
        Self {
            id: snippet.id,
            name: snippet.name.clone(),
            command: text_editor::Content::with_text(&snippet.command),
            run: snippet.run,
            error: None,
        }
    }

    /// Commande telle que saisie (l'éditeur ajoute un saut de ligne final : retiré).
    pub fn command(&self) -> String {
        self.command.text().trim_end_matches('\n').to_owned()
    }

    fn to_snippet(&self) -> Result<Snippet, &'static str> {
        let name = self.name.trim();
        let command = self.command();
        if name.is_empty() {
            return Err("Donnez un nom au snippet.");
        }
        if command.trim().is_empty() {
            return Err("La commande est vide.");
        }
        Ok(Snippet {
            id: self.id,
            name: name.to_owned(),
            command,
            run: self.run,
        })
    }
}

#[derive(Default)]
pub struct SnippetsState {
    pub query: String,
    pub draft: Option<Draft>,
    /// Sessions choisies pour l'envoi (onglets terminal).
    pub targets: BTreeSet<TabId>,
    /// Envoi multiple en attente de confirmation : sessions visées.
    pub confirm: Option<Vec<TabId>>,
}

impl App {
    /// Sessions de terminal connectées, dans l'ordre des onglets.
    fn connected_terminals(&self) -> Vec<(TabId, String)> {
        self.tabs
            .iter()
            .filter(|t| t.is_connected())
            .map(|t| (t.id, t.title.clone()))
            .collect()
    }

    /// Cibles effectives : celles choisies qui sont encore connectées.
    pub(crate) fn snippet_targets(&self) -> Vec<TabId> {
        self.connected_terminals()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| self.snippets.targets.contains(id))
            .collect()
    }

    /// À l'ouverture de la page : la dernière session affichée est choisie par défaut.
    pub(crate) fn snippets_opened(&mut self, last_terminal: Option<TabId>) {
        if self.snippets.targets.is_empty()
            && let Some(id) = last_terminal
        {
            self.snippets.targets.insert(id);
        }
        if self.snippets.draft.is_none()
            && let Some(first) = self.store.as_ref().ok().and_then(|s| s.snippets().first())
        {
            self.snippets.draft = Some(Draft::from(first));
        }
    }

    pub(crate) fn snippets_update(&mut self, message: SnippetMsg) -> Task<Message> {
        match message {
            SnippetMsg::New => self.snippets.draft = Some(Draft::new()),
            SnippetMsg::Select(id) => {
                let snippet = self.store.as_ref().ok().and_then(|s| s.snippet(id));
                self.snippets.draft = snippet.map(Draft::from);
            }
            SnippetMsg::Query(query) => self.snippets.query = query,
            SnippetMsg::Name(name) => {
                if let Some(draft) = &mut self.snippets.draft {
                    draft.name = name;
                    draft.error = None;
                }
            }
            SnippetMsg::Command(action) => {
                if let Some(draft) = &mut self.snippets.draft {
                    draft.command.perform(action);
                    draft.error = None;
                }
            }
            SnippetMsg::Run(run) => {
                if let Some(draft) = &mut self.snippets.draft {
                    draft.run = run;
                }
            }
            SnippetMsg::ToggleTarget(id) => {
                if !self.snippets.targets.remove(&id) {
                    self.snippets.targets.insert(id);
                }
            }
            SnippetMsg::Save => self.save_snippet(),
            SnippetMsg::Delete => {
                let id = self.snippets.draft.as_ref().map_or(0, |d| d.id);
                if id != 0
                    && let Ok(store) = &mut self.store
                    && let Some(removed) = store.remove_snippet(id)
                {
                    self.snippets.draft = None;
                    match self.save_store() {
                        Ok(()) => self.info(format!("Snippet « {} » supprimé.", removed.name)),
                        Err(e) => self.error(e),
                    }
                }
            }
            SnippetMsg::Send => {
                let targets = self.snippet_targets();
                match targets.len() {
                    0 => {}
                    1 => self.send_snippet(&targets),
                    _ => self.snippets.confirm = Some(targets),
                }
            }
            SnippetMsg::ConfirmSend => {
                if let Some(targets) = self.snippets.confirm.take() {
                    self.send_snippet(&targets);
                }
            }
            SnippetMsg::CancelSend => self.snippets.confirm = None,
        }
        Task::none()
    }

    fn save_snippet(&mut self) {
        let Some(draft) = &mut self.snippets.draft else {
            return;
        };
        let snippet = match draft.to_snippet() {
            Ok(snippet) => snippet,
            Err(error) => {
                draft.error = Some(error);
                return;
            }
        };
        let Ok(store) = &mut self.store else {
            return;
        };
        let name = snippet.name.clone();
        let id = store.upsert_snippet(snippet);
        draft.id = id;
        match self.save_store() {
            Ok(()) => self.info(format!("Snippet « {name} » enregistré.")),
            Err(e) => self.error(e),
        }
    }

    /// Envoie la commande de l'éditeur dans `targets` (sessions encore connectées).
    fn send_snippet(&mut self, targets: &[TabId]) {
        let Some(draft) = &self.snippets.draft else {
            return;
        };
        let (command, run) = (draft.command(), draft.run);
        if command.trim().is_empty() {
            return;
        }
        let mut sent = 0;
        for tab in self.tabs.iter_mut().filter(|t| targets.contains(&t.id)) {
            if tab.is_connected() {
                tab.send_snippet(&command, run);
                sent += 1;
            }
        }
        match sent {
            0 => self.error("Aucune session connectée : rien n'a été envoyé."),
            1 => self.info("Snippet envoyé dans 1 session."),
            n => self.info(format!("Snippet envoyé dans {n} sessions.")),
        }
    }

    pub(crate) fn snippets_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let f = Message::Snippets;
        let header = row![
            column![
                text("Snippets").size(t.text.h1).color(c.text),
                text(
                    "Vos commandes réutilisables, tapées dans une ou plusieurs sessions \
                     ouvertes."
                )
                .size(t.text.md)
                .color(c.text_muted),
            ]
            .spacing(t.spacing.x(0.5))
            .width(Length::Fill),
            ui::primary_button(t, "+ Nouveau snippet", Some(f(SnippetMsg::New))),
        ]
        .align_y(Alignment::Center);

        let snippets = self.store.as_ref().map(|s| s.snippets()).unwrap_or(&[]);
        let body: Element<'_, Message> = if snippets.is_empty() && self.snippets.draft.is_none() {
            ui::empty_state(
                t,
                "Aucun snippet",
                "Enregistrez une commande (df -h, docker compose up -d…) pour la taper en un \
                 clic dans vos sessions.",
                ui::primary_button(t, "+ Nouveau snippet", Some(f(SnippetMsg::New))),
            )
        } else {
            row![self.snippet_list(snippets), self.snippet_detail()]
                .spacing(t.spacing.x(2.0))
                .height(Length::Fill)
                .into()
        };
        let page = container(column![header, body].spacing(t.spacing.x(4.0)))
            .padding([t.spacing.x(4.0), t.spacing.x(4.0)])
            .width(Length::Fill)
            .height(Length::Fill);
        match &self.snippets.confirm {
            Some(targets) => self.snippet_confirm(page.into(), targets),
            None => page.into(),
        }
    }

    fn snippet_list<'a>(&'a self, snippets: &'a [Snippet]) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let selected = self.snippets.draft.as_ref().map(|d| d.id);
        let mut rows = column![].spacing(t.spacing.x(1.0));
        for snippet in snippets.iter().filter(|s| s.matches(&self.snippets.query)) {
            let active = selected == Some(snippet.id);
            let preview = snippet.command.lines().next().unwrap_or_default();
            let radius = t.radius.md;
            rows = rows.push(
                mouse_area(
                    container(
                        column![
                            text(&snippet.name).size(t.text.base).color(c.text),
                            text(preview)
                                .size(t.text.sm)
                                .font(crate::fonts::MONO)
                                .color(c.text_muted),
                        ]
                        .spacing(t.spacing.x(0.75)),
                    )
                    .padding([t.spacing.x(1.5), t.spacing.x(2.25)])
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(if active {
                            c.primary_tint
                        } else {
                            c.surface
                        })),
                        border: Border {
                            color: if active { c.primary } else { c.border },
                            width: 1.0,
                            radius: radius.into(),
                        },
                        ..container::Style::default()
                    }),
                )
                .on_press(Message::Snippets(SnippetMsg::Select(snippet.id)))
                .interaction(iced::mouse::Interaction::Pointer),
            );
        }
        column![
            ui::search_input(t, "Rechercher un snippet…", &self.snippets.query, |q| {
                Message::Snippets(SnippetMsg::Query(q))
            }),
            scrollable(rows).height(Length::Fill),
        ]
        .spacing(t.spacing.x(2.0))
        .width(360)
        .into()
    }

    fn snippet_detail(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let f = Message::Snippets;
        let Some(draft) = &self.snippets.draft else {
            return container(
                text("Choisissez un snippet ou créez-en un.")
                    .size(t.text.md)
                    .color(c.text_muted),
            )
            .center(Length::Fill)
            .style(move |_| ui::card(t))
            .into();
        };
        let label = |s: &'static str| text(s).size(t.text.md).color(c.text_muted);
        let radius = t.radius.md;
        let editor = text_editor(&draft.command)
            .placeholder("sudo systemctl restart api")
            .on_action(|a| Message::Snippets(SnippetMsg::Command(a)))
            .font(crate::fonts::MONO)
            .size(t.text.md)
            .height(140)
            .padding(t.spacing.x(2.0))
            .style(move |_, status| text_editor::Style {
                background: Background::Color(c.terminal),
                border: Border {
                    color: match status {
                        text_editor::Status::Focused { .. } => c.primary,
                        _ => c.border,
                    },
                    width: 1.0,
                    radius: radius.into(),
                },
                placeholder: c.text_subtle,
                value: c.text,
                selection: c.primary_tint,
            });

        // Sessions ouvertes, à cocher (pastilles), comme « Exécuter sur » de la maquette.
        let sessions = self.connected_terminals();
        let mut chips = row![].spacing(t.spacing.x(1.0));
        for (id, title) in &sessions {
            let on = self.snippets.targets.contains(id);
            let (fg, bg, border) = if on {
                (c.primary, c.primary_tint, c.primary)
            } else {
                (c.text_muted, c.background, c.border)
            };
            chips = chips.push(
                button(text(format!("{}{title}", if on { "✓ " } else { "" })).size(t.text.md))
                    .on_press(f(SnippetMsg::ToggleTarget(*id)))
                    .padding([t.spacing.x(0.75), t.spacing.x(1.5)])
                    .style(move |_, _| button::Style {
                        background: Some(Background::Color(bg)),
                        text_color: fg,
                        border: Border {
                            color: border,
                            width: 1.0,
                            radius: radius.into(),
                        },
                        ..button::Style::default()
                    }),
            );
        }
        let targets = self.snippet_targets().len();
        let summary = match (sessions.len(), targets) {
            (0, _) => "Aucune session ouverte : connectez-vous d'abord à un hôte.".to_owned(),
            (_, 0) => "Choisissez au moins une session.".to_owned(),
            (_, 1) => "1 session".to_owned(),
            (_, n) => format!("{n} sessions · confirmation avant l'envoi"),
        };
        let send_label = match targets {
            0 | 1 => "Exécuter".to_owned(),
            n => format!("Exécuter dans {n} sessions"),
        };
        let can_send = targets > 0 && !draft.command().trim().is_empty();

        let mut content = column![
            ui::text_field(t, "Nom du snippet", &draft.name, false, |v| {
                Message::Snippets(SnippetMsg::Name(v))
            }),
            column![label("Commande"), editor].spacing(t.spacing.x(1.0)),
            row![
                text("Appuyer sur Entrée après l'envoi")
                    .size(t.text.base)
                    .color(c.text)
                    .width(Length::Fill),
                ui::switch(t, draft.run, |v| Message::Snippets(SnippetMsg::Run(v))),
            ]
            .align_y(Alignment::Center),
            column![
                label("Exécuter dans"),
                scrollable(chips).direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::new().width(4).scroller_width(4)
                )),
                text(summary).size(t.text.sm).color(c.text_subtle),
            ]
            .spacing(t.spacing.x(1.0)),
        ]
        .spacing(t.spacing.x(3.0));
        if let Some(error) = draft.error {
            content = content.push(text(error).size(t.text.md).color(c.error));
        }
        content = content.push(
            row![
                ui::primary_button(t, send_label, can_send.then_some(f(SnippetMsg::Send))),
                ui::secondary_button(t, "Enregistrer", Some(f(SnippetMsg::Save))),
                Space::new().width(Length::Fill),
                ui::link_button(
                    t,
                    "Supprimer",
                    (draft.id != 0).then_some(f(SnippetMsg::Delete))
                ),
            ]
            .spacing(t.spacing.x(1.5))
            .align_y(Alignment::Center),
        );
        container(scrollable(content.padding(t.spacing.x(3.0))))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| ui::card(t))
            .into()
    }

    /// Confirmation d'un envoi dans plusieurs sessions : liste des sessions et commande.
    fn snippet_confirm<'a>(
        &'a self,
        base: Element<'a, Message>,
        targets: &'a [TabId],
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let f = Message::Snippets;
        let names: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| targets.contains(&tab.id))
            .map(|tab| format!("« {} »", tab.title))
            .collect();
        let command = self
            .snippets
            .draft
            .as_ref()
            .map(Draft::command)
            .unwrap_or_default();
        let card = container(
            column![
                text(format!("Exécuter dans {} sessions ?", targets.len()))
                    .size(t.text.h4)
                    .color(c.text),
                text(names.join(", ")).size(t.text.md).color(c.text_muted),
                container(
                    text(command)
                        .size(t.text.md)
                        .font(crate::fonts::MONO)
                        .color(c.text)
                )
                .padding(t.spacing.x(1.5))
                .width(Length::Fill)
                .style(move |_| ui::surface(c.terminal, Some(c.border))),
                row![
                    Space::new().width(Length::Fill),
                    ui::secondary_button(t, "Annuler", Some(f(SnippetMsg::CancelSend))),
                    ui::primary_button(t, "Exécuter", Some(f(SnippetMsg::ConfirmSend))),
                ]
                .spacing(t.spacing.x(1.0)),
            ]
            .spacing(t.spacing.x(2.0)),
        )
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
    use sshrust_core::HostStore;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::session::{Command, SessionEvent};
    use crate::settings::Settings;

    fn store() -> HostStore {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-snippets-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        HostStore::load(dir.join("hosts.toml")).unwrap()
    }

    /// Application avec deux sessions connectées (1 et 2) et une déconnectée (3).
    fn app() -> (App, Vec<UnboundedReceiver<Command>>) {
        let mut app = App::with(None, Settings::default(), None);
        app.store = Ok(store());
        let mut receivers = Vec::new();
        for id in 1..=3 {
            let mut tab = crate::tab::tests::tab();
            tab.id = id;
            tab.title = format!("session-{id}");
            if id != 3 {
                let (sender, receiver) = unbounded_channel();
                tab.on_session(SessionEvent::Ready(sender, None));
                receivers.push(receiver);
            }
            app.tabs.push(tab);
        }
        (app, receivers)
    }

    fn written(receiver: &mut UnboundedReceiver<Command>) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(command) = receiver.try_recv() {
            if let Command::Write(bytes) = command {
                out.push(bytes);
            }
        }
        out
    }

    fn draft(app: &mut App, name: &str, command: &str) {
        let _ = app.snippets_update(SnippetMsg::New);
        let _ = app.snippets_update(SnippetMsg::Name(name.into()));
        if let Some(draft) = &mut app.snippets.draft {
            draft.command = text_editor::Content::with_text(command);
        }
    }

    #[test]
    fn a_snippet_needs_a_name_and_a_command() {
        let (mut app, _) = app();
        draft(&mut app, "", "df -h");
        let _ = app.snippets_update(SnippetMsg::Save);
        assert!(app.snippets.draft.as_ref().unwrap().error.is_some());
        draft(&mut app, "Disque", "  ");
        let _ = app.snippets_update(SnippetMsg::Save);
        assert!(app.snippets.draft.as_ref().unwrap().error.is_some());
        assert!(app.store.as_ref().unwrap().snippets().is_empty());
    }

    #[test]
    fn saved_snippets_can_be_edited_and_deleted() {
        let (mut app, _) = app();
        draft(&mut app, "Disque", "df -h");
        let _ = app.snippets_update(SnippetMsg::Save);
        let id = app.snippets.draft.as_ref().unwrap().id;
        assert_eq!(id, 1);
        let _ = app.snippets_update(SnippetMsg::Name("Espace disque".into()));
        let _ = app.snippets_update(SnippetMsg::Save);
        let store = app.store.as_ref().unwrap();
        assert_eq!(store.snippets().len(), 1, "modifié, pas dupliqué");
        assert_eq!(store.snippet(id).unwrap().name, "Espace disque");
        let _ = app.snippets_update(SnippetMsg::Delete);
        assert!(app.store.as_ref().unwrap().snippets().is_empty());
        assert!(app.snippets.draft.is_none());
    }

    #[test]
    fn one_session_gets_it_at_once() {
        let (mut app, mut receivers) = app();
        draft(&mut app, "Disque", "df -h");
        let _ = app.snippets_update(SnippetMsg::ToggleTarget(1));
        let _ = app.snippets_update(SnippetMsg::Send);
        assert!(app.snippets.confirm.is_none());
        assert_eq!(written(&mut receivers[0]), [b"df -h\r".to_vec()]);
        assert!(written(&mut receivers[1]).is_empty());
    }

    #[test]
    fn several_sessions_need_a_confirmation() {
        let (mut app, mut receivers) = app();
        draft(&mut app, "Journaux", "cd /var/log\nls");
        for id in [1, 2, 3] {
            let _ = app.snippets_update(SnippetMsg::ToggleTarget(id));
        }
        // La session déconnectée (3) n'est jamais une cible.
        assert_eq!(app.snippet_targets(), [1, 2]);
        let _ = app.snippets_update(SnippetMsg::Send);
        assert_eq!(app.snippets.confirm.as_deref(), Some(&[1, 2][..]));
        assert!(
            written(&mut receivers[0]).is_empty(),
            "rien avant confirmation"
        );
        let _ = app.snippets_update(SnippetMsg::ConfirmSend);
        for receiver in &mut receivers {
            assert_eq!(written(receiver), [b"cd /var/log\rls\r".to_vec()]);
        }
    }

    #[test]
    fn a_cancelled_confirmation_sends_nothing() {
        let (mut app, mut receivers) = app();
        draft(&mut app, "Disque", "df -h");
        let _ = app.snippets_update(SnippetMsg::ToggleTarget(1));
        let _ = app.snippets_update(SnippetMsg::ToggleTarget(2));
        let _ = app.snippets_update(SnippetMsg::Send);
        let _ = app.snippets_update(SnippetMsg::CancelSend);
        assert!(app.snippets.confirm.is_none());
        assert!(receivers.iter_mut().all(|r| written(r).is_empty()));
    }
}
