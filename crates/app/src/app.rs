//! Coque de l'application : onglet d'accueil, onglets de session, barre de statut.

use std::time::Duration;

use iced::keyboard::{self, Key, key::Named};
use iced::widget::canvas::Canvas;
use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Length, Size, Subscription, Task, clipboard, time, window};
use sshrust_terminal::{CellMetrics, TerminalEvent, TerminalView};

use crate::session::{self, Connection, SessionEvent, TabId};
use crate::tab::{KeyOutcome, Tab};
use crate::theme::Theme;
use crate::{fonts, ui};

/// Taille initiale de la fenêtre.
pub const WINDOW: Size = Size::new(1180.0, 760.0);

pub struct App {
    theme: Theme,
    metrics: CellMetrics,
    window: Size,
    tabs: Vec<Tab>,
    /// Onglet affiché ; `None` = accueil.
    active: Option<TabId>,
    next_id: TabId,
    search: String,
    /// Cible passée en ligne de commande (TEMPORAIRE, jusqu'à la liste d'hôtes de l'étape 4).
    test_target: Option<Connection>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Session((TabId, SessionEvent)),
    Terminal(TabId, TerminalEvent),
    Key(keyboard::Event),
    Paste(TabId, Option<String>),
    Resized(Size),
    ShowHome,
    Select(TabId),
    Close(TabId),
    NewSession,
    Search(String),
    Tick,
}

impl App {
    pub fn new(test_target: Option<Connection>) -> Self {
        let theme = Theme::dark();
        let metrics = fonts::terminal_metrics(theme.text.base);
        let mut app = Self {
            theme,
            metrics,
            window: WINDOW,
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            search: String::new(),
            test_target,
        };
        // Lancé avec une cible : on ouvre directement une session, comme `ssh hôte`.
        app.open_session();
        app
    }

    fn ids(&self) -> Vec<TabId> {
        self.tabs.iter().map(|t| t.id).collect()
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

    fn open_session(&mut self) {
        let Some(connection) = self.test_target.clone() else {
            return;
        };
        let id = self.next_id;
        self.next_id += 1;
        let tab = Tab::new(id, connection, self.grid(), self.theme.terminal_palette());
        self.tabs.push(tab);
        self.active = Some(id);
    }

    fn close(&mut self, id: TabId) {
        let ids = self.ids();
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
            tab.close();
        }
        if self.active == Some(id) {
            self.active = neighbour_after_close(&ids, id);
        }
        // Retirer l'onglet retire aussi son abonnement : la tâche de session est abandonnée.
        self.tabs.retain(|t| t.id != id);
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Session((id, event)) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.on_session(event);
                }
            }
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
            Message::ShowHome => self.active = None,
            Message::Select(id) => self.active = Some(id),
            Message::Close(id) => self.close(id),
            Message::NewSession => self.open_session(),
            Message::Search(value) => self.search = value,
            // Seul effet : redessiner (durée de session dans la barre de statut).
            Message::Tick => {}
        }
        Task::none()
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

        // Raccourcis de la coque, choisis pour ne rien prendre au shell.
        if ctrl_shift && is("t") {
            self.open_session();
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
            return Task::none();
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

    pub fn view(&self) -> Element<'_, Message> {
        let body = match self.active_tab() {
            Some(tab) => self.session_view(tab),
            None => self.home_view(),
        };
        column![self.tab_bar(), body, self.status_bar()].into()
    }

    fn tab_bar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let mut tabs = row![ui::tab(
            t,
            "Hôtes".into(),
            None,
            self.active.is_none(),
            Message::ShowHome,
            None,
        )]
        .spacing(t.spacing.x(0.5))
        .height(Length::Fill);
        for tab in &self.tabs {
            tabs = tabs.push(ui::tab(
                t,
                tab.label(),
                Some(tab.status()),
                self.active == Some(tab.id),
                Message::Select(tab.id),
                Some(Message::Close(tab.id)),
            ));
        }
        let new_tab = self.test_target.as_ref().map(|_| Message::NewSession);
        tabs = tabs.push(
            container(ui::ghost_button(t, "+", new_tab))
                .height(Length::Fill)
                .align_y(Alignment::Center),
        );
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

    fn home_view(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let c = t.colors;
        let sidebar = container(
            column![
                ui::search_input(t, "Rechercher un hôte", &self.search, Message::Search),
                text("GROUPES").size(t.text.xs).color(c.text_subtle),
                ui::caption(t, "Aucun groupe pour l'instant"),
                Space::new().height(Length::Fill),
                // Formulaire d'hôte : étape 4.
                ui::primary_button(t, "+ Nouvel hôte", None),
            ]
            .spacing(t.spacing.x(2.0)),
        )
        .width(t.layout.sidebar_width)
        .height(Length::Fill)
        .padding(t.spacing.x(2.0))
        .style(move |_| ui::surface(c.sidebar, Some(c.border)));

        let mut main = column![ui::empty_state(
            t,
            "Aucun hôte",
            "Ajoutez un hôte pour retrouver et lancer vos connexions SSH en un clic.",
            ui::primary_button(t, "Ajouter votre premier hôte", None),
        )]
        .height(Length::Fill);
        if let Some(target) = &self.test_target {
            main = main.push(
                container(
                    row![
                        ui::caption(
                            t,
                            format!("Cible de test (temporaire) : {}", target.label())
                        ),
                        ui::ghost_button(t, "Ouvrir une session", Some(Message::NewSession)),
                    ]
                    .spacing(t.spacing.x(2.0))
                    .align_y(Alignment::Center),
                )
                .center_x(Length::Fill)
                .padding(t.spacing.x(3.0)),
            );
        }

        row![
            sidebar,
            container(main)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| ui::surface(c.background, None)),
        ]
        .height(Length::Fill)
        .into()
    }

    fn session_view<'a>(&'a self, tab: &'a Tab) -> Element<'a, Message> {
        let t = &self.theme;
        let id = tab.id;
        let terminal = TerminalView::new(&tab.screen, self.metrics)
            .font(fonts::MONO)
            .on_event(move |event| Message::Terminal(id, event));
        container(
            Canvas::new(terminal)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .padding(t.layout.terminal_padding)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| ui::surface(t.colors.terminal, None))
        .into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let t = &self.theme;
        let left: Element<'_, Message> = match self.active_tab() {
            Some(tab) => {
                let detail = match (&tab.state, tab.uptime()) {
                    (_, Some(uptime)) => format_duration(uptime),
                    (crate::tab::TabState::Connecting, _) => "connexion…".into(),
                    (crate::tab::TabState::Closed(code), _) => format!("fermée ({code:?})"),
                    (crate::tab::TabState::Failed(_), _) => "erreur".into(),
                    _ => String::new(),
                };
                row![
                    ui::status_dot(t, tab.status()),
                    ui::caption(t, tab.connection.label()),
                    ui::caption(t, detail),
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
        let right = ui::caption(
            t,
            "Ctrl+Maj+T nouvel onglet · Ctrl+Maj+W fermer · Ctrl+Tab onglet suivant",
        );
        ui::status_bar(t, left, right)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions: Vec<_> = self
            .tabs
            .iter()
            .map(|tab| session::subscription(tab.id, tab.connection.clone()).map(Message::Session))
            .collect();
        subscriptions.push(keyboard::listen().map(Message::Key));
        subscriptions.push(window::resize_events().map(|(_, size)| Message::Resized(size)));
        // Horloge seulement quand une durée de session est affichée.
        if self.active_tab().is_some_and(|tab| tab.uptime().is_some()) {
            subscriptions.push(time::every(Duration::from_secs(1)).map(|_| Message::Tick));
        }
        Subscription::batch(subscriptions)
    }

    pub fn title(&self) -> String {
        match self.active_tab() {
            Some(tab) => format!("SSHRUST · {}", tab.connection.label()),
            None => "SSHRUST".into(),
        }
    }

    pub fn iced_theme(&self) -> iced::Theme {
        self.theme.iced_theme()
    }
}

/// Grille du terminal pour une fenêtre donnée (barre d'onglets, barre de statut et marges ôtées).
fn terminal_grid(window: Size, theme: &Theme, metrics: &CellMetrics) -> (usize, usize) {
    let l = &theme.layout;
    let area = Size::new(
        (window.width - 2.0 * l.terminal_padding).max(0.0),
        (window.height - l.tab_bar_height - l.status_bar_height - 2.0 * l.terminal_padding)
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
        // 1180 − 16 = 1164 → 138 colonnes ; 760 − 40 − 32 − 16 = 672 → 37 lignes.
        assert_eq!(terminal_grid(WINDOW, &theme, &metrics), (138, 37));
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
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3725)), "1:02:05");
    }
}
