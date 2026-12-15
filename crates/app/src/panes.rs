//! Volets côte à côte de la page Terminal (étape 21).
//!
//! Disposition du widget `pane_grid` d'iced ; chaque volet affiche au plus UNE session et
//! une session ne s'affiche que dans un volet à la fois. Le volet actif reçoit le clavier ;
//! la saisie partagée répète chaque touche dans les sessions de tous les volets.

use std::collections::BTreeMap;

use iced::keyboard::{self, Key};
use iced::widget::pane_grid::{self, Axis, Pane, PaneGrid};
use iced::widget::{column, container, row, text};
use iced::{Alignment, Background, Border, Element, Length, Point, Rectangle, Size, mouse};

use crate::app::{App, Message, Page, page_area};
use crate::session::TabId;
use crate::{t, ui};

/// Volets au plus.
pub const MAX_PANES: usize = 4;
/// Espace entre deux volets (px), qui sert aussi de poignée pour les séparateurs.
pub const SPACING: f32 = 4.0;
/// Cadre de chaque volet (px) : actif, cible d'un glisser ou saisie partagée.
pub const BORDER: f32 = 2.0;
/// Taille minimale d'un volet (px), sur chaque axe.
pub const MIN_SIZE: f32 = 160.0;

/// Onglet en cours de glisser vers un volet, et dernière position du pointeur.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    pub tab: TabId,
    pub at: Option<Point>,
}

pub struct Panes {
    pub grid: pane_grid::State<Option<TabId>>,
    /// Volet actif (clavier, barre d'état).
    pub focus: Pane,
    /// Saisie envoyée à tous les volets. Toujours désactivée au départ.
    pub broadcast: bool,
    pub drag: Option<Drag>,
}

impl Panes {
    /// Un seul volet, qui affiche `tab`.
    pub fn new(tab: Option<TabId>) -> Self {
        let (grid, focus) = pane_grid::State::new(tab);
        Self {
            grid,
            focus,
            broadcast: false,
            drag: None,
        }
    }

    /// Nombre de volets (toujours au moins 1).
    pub fn count(&self) -> usize {
        self.grid.len()
    }

    /// Divise le volet actif ; le nouveau volet affiche `tab` et devient actif.
    /// `false` si le maximum est atteint.
    pub fn split(&mut self, axis: Axis, tab: Option<TabId>) -> bool {
        if self.count() >= MAX_PANES {
            return false;
        }
        let tab = tab.filter(|t| self.pane_of(*t).is_none());
        match self.grid.split(axis, self.focus, tab) {
            Some((pane, _)) => {
                self.focus = pane;
                true
            }
            None => false,
        }
    }

    /// Ferme le volet actif (sa session reste ouverte dans son onglet) ; le voisin devient
    /// actif. `false` s'il ne reste qu'un volet. La saisie partagée s'arrête sous 2 volets.
    pub fn close_focused(&mut self) -> bool {
        match self.grid.close(self.focus) {
            Some((_, sibling)) => {
                self.focus = sibling;
                if self.count() < 2 {
                    self.broadcast = false;
                }
                true
            }
            None => false,
        }
    }

    pub fn tab_of(&self, pane: Pane) -> Option<TabId> {
        self.grid.get(pane).copied().flatten()
    }

    pub fn focused_tab(&self) -> Option<TabId> {
        self.tab_of(self.focus)
    }

    pub fn pane_of(&self, tab: TabId) -> Option<Pane> {
        self.grid
            .iter()
            .find(|(_, slot)| **slot == Some(tab))
            .map(|(pane, _)| *pane)
    }

    /// Sessions affichées, dans l'ordre des volets.
    pub fn displayed(&self) -> Vec<TabId> {
        let mut panes: Vec<_> = self
            .grid
            .iter()
            .filter_map(|(p, t)| Some((*p, (*t)?)))
            .collect();
        panes.sort_by_key(|(pane, _)| *pane);
        panes.into_iter().map(|(_, tab)| tab).collect()
    }

    /// Affiche `tab` : son volet devient actif s'il est déjà affiché, sinon il prend la
    /// place de la session du volet actif.
    pub fn show(&mut self, tab: TabId) {
        match self.pane_of(tab) {
            Some(pane) => self.focus = pane,
            None => {
                if let Some(slot) = self.grid.get_mut(self.focus) {
                    *slot = Some(tab);
                }
            }
        }
    }

    /// Onglet lâché sur `pane` : il y est affiché et ce volet devient actif. S'il était
    /// affiché ailleurs, les deux volets échangent leurs sessions.
    pub fn drop_on(&mut self, pane: Pane, tab: TabId) {
        let previous = self.tab_of(pane);
        if let Some(from) = self.pane_of(tab)
            && let Some(slot) = self.grid.get_mut(from)
        {
            *slot = previous;
        }
        if let Some(slot) = self.grid.get_mut(pane) {
            *slot = Some(tab);
        }
        self.focus = pane;
    }

    /// Affiche `tab` dans `pane` sans changer le volet actif.
    pub fn put(&mut self, pane: Pane, tab: TabId) {
        if self.pane_of(tab).is_none()
            && let Some(slot) = self.grid.get_mut(pane)
        {
            *slot = Some(tab);
        }
    }

    /// Session fermée : son volet devient vide.
    pub fn forget(&mut self, tab: TabId) {
        if let Some(pane) = self.pane_of(tab)
            && let Some(slot) = self.grid.get_mut(pane)
        {
            *slot = None;
        }
    }

    /// Zone de chaque volet dans une page de taille `area` (coordonnées de la page).
    pub fn regions(&self, area: Size) -> BTreeMap<Pane, Rectangle> {
        self.grid.layout().pane_regions(SPACING, MIN_SIZE, area)
    }

    /// Place laissée à la session d'un volet (cadre ôté).
    pub fn session_area(&self, area: Size, tab: TabId) -> Option<Size> {
        let region = *self.regions(area).get(&self.pane_of(tab)?)?;
        Some(Size::new(
            (region.width - 2.0 * BORDER).max(0.0),
            (region.height - 2.0 * BORDER).max(0.0),
        ))
    }

    /// Volet sous `point` (coordonnées de la page).
    pub fn pane_at(&self, area: Size, point: Point) -> Option<Pane> {
        self.regions(area)
            .into_iter()
            .find(|(_, region)| region.contains(point))
            .map(|(pane, _)| pane)
    }
}

impl App {
    /// Divise le volet actif de la page Terminal (Ctrl+Maj+D à droite, Ctrl+Maj+E en bas).
    /// Le nouveau volet affiche la première session qui n'est affichée nulle part.
    pub(crate) fn split_pane(&mut self, axis: Axis) {
        if self.current_page() != Page::Terminal || self.tabs.is_empty() {
            return;
        }
        let active = self.active;
        let panes = self.panes.get_or_insert_with(|| Panes::new(active));
        let shown = panes.displayed();
        let next = self
            .tabs
            .iter()
            .map(|t| t.id)
            .find(|id| !shown.contains(id));
        if !panes.split(axis, next) {
            self.error(t!("panes-max", max = MAX_PANES));
            return;
        }
        self.active = panes.focused_tab();
        self.resize_tabs();
    }

    /// Ferme le volet actif (Ctrl+Maj+X) ; sa session reste ouverte dans son onglet. Au
    /// dernier volet, la page revient à une seule session.
    pub(crate) fn close_pane(&mut self) {
        let Some(panes) = self.panes.as_mut() else {
            return;
        };
        panes.close_focused();
        if panes.count() < 2 {
            let tab = panes.focused_tab();
            self.panes = None;
            self.active = tab.or(self.tabs.last().map(|t| t.id));
        } else {
            self.active = panes.focused_tab();
        }
        self.resize_tabs();
    }

    /// Clic dans un volet : il devient actif (clavier, barre d'état).
    pub(crate) fn focus_pane(&mut self, pane: Pane) {
        if let Some(panes) = self.panes.as_mut() {
            panes.focus = pane;
            self.active = panes.tab_of(pane);
            self.page = Page::Terminal;
        }
    }

    /// Séparateur déplacé : chaque session reprend la taille de son volet.
    pub(crate) fn resize_pane(&mut self, event: pane_grid::ResizeEvent) {
        if let Some(panes) = self.panes.as_mut() {
            panes.grid.resize(event.split, event.ratio);
            self.resize_tabs();
        }
    }

    /// Saisie partagée (Ctrl+Maj+I) : seulement avec au moins deux volets.
    pub(crate) fn toggle_broadcast(&mut self) {
        match self.panes.as_mut() {
            Some(panes) if panes.count() >= 2 => panes.broadcast = !panes.broadcast,
            _ => self.error(t!("panes-broadcast-needs-two")),
        }
    }

    /// Sessions qui reçoivent aussi ce qui est tapé dans `from` : celles des AUTRES volets,
    /// connectées, et seulement si la saisie partagée est active et `from` affichée.
    pub(crate) fn broadcast_targets(&self, from: TabId) -> Vec<TabId> {
        let Some(panes) = self.panes.as_ref().filter(|p| p.broadcast) else {
            return Vec::new();
        };
        if panes.pane_of(from).is_none() {
            return Vec::new();
        }
        panes
            .displayed()
            .into_iter()
            .filter(|id| *id != from)
            .filter(|id| self.tabs.iter().any(|t| t.id == *id && t.is_connected()))
            .collect()
    }

    /// Touche tapée dans `from` : répétée dans les autres volets, encodée pour chacun.
    pub(crate) fn broadcast_key(
        &mut self,
        from: TabId,
        key: &Key,
        modified_key: &Key,
        location: keyboard::Location,
        modifiers: keyboard::Modifiers,
        text: Option<&str>,
    ) {
        for id in self.broadcast_targets(from) {
            if let Some(tab) = self.tab_mut(id) {
                tab.type_key(key, modified_key, location, modifiers, text);
            }
        }
    }

    /// Collage dans `from` : répété dans les autres volets (collage encadré selon chacun).
    pub(crate) fn broadcast_paste(&mut self, from: TabId, text: &str) {
        for id in self.broadcast_targets(from) {
            if let Some(tab) = self.tab_mut(id) {
                tab.paste(text);
            }
        }
    }

    /// Bouton de la souris enfoncé sur un onglet : début possible d'un glisser vers un volet.
    pub(crate) fn tab_pressed(&mut self, tab: TabId) {
        if let Some(panes) = self.panes.as_mut() {
            panes.drag = Some(Drag { tab, at: None });
        }
    }

    pub(crate) fn drag_moved(&mut self, at: Point) {
        if let Some(drag) = self.panes.as_mut().and_then(|p| p.drag.as_mut()) {
            drag.at = Some(at);
        }
    }

    /// Bouton relâché : l'onglet glissé est affiché dans le volet sous le pointeur.
    pub(crate) fn drag_ended(&mut self) {
        let target = self.drag_target();
        let Some(panes) = self.panes.as_mut() else {
            return;
        };
        let Some(drag) = panes.drag.take() else {
            return;
        };
        if let Some(pane) = target {
            panes.drop_on(pane, drag.tab);
            self.active = Some(drag.tab);
            self.page = Page::Terminal;
            self.resize_tabs();
        }
    }

    /// Volet sous le pointeur pendant un glisser d'onglet.
    fn drag_target(&self) -> Option<Pane> {
        let panes = self.panes.as_ref()?;
        let at = panes.drag?.at?;
        let l = &self.theme.layout;
        let local = Point::new(at.x - l.sidebar_width - 1.0, at.y - l.tab_bar_height);
        panes.pane_at(page_area(self.window, &self.theme), local)
    }

    /// Page Terminal divisée : un cadre par volet (actif, cible du glisser, saisie partagée).
    pub(crate) fn panes_view<'a>(&'a self, panes: &'a Panes) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let radius = t.radius.sm;
        let target = self.drag_target();
        PaneGrid::new(&panes.grid, move |pane, slot, _| {
            let body: Element<'a, Message> =
                match slot.and_then(|id| self.tabs.iter().find(|t| t.id == id)) {
                    Some(tab) => self.session_view(tab),
                    None => container(
                        column![
                            text(t!("panes-empty")).size(t.text.base).color(c.text),
                            ui::caption(t, t!("panes-empty-hint")),
                        ]
                        .spacing(t.spacing.x(0.5))
                        .align_x(Alignment::Center),
                    )
                    .center(Length::Fill)
                    .into(),
                };
            let border = if panes.broadcast {
                c.error
            } else if target == Some(pane) {
                c.accent
            } else if pane == panes.focus {
                c.primary
            } else {
                c.border
            };
            pane_grid::Content::new(
                container(body)
                    .padding(BORDER)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Background::Color(c.terminal)),
                        border: Border {
                            color: border,
                            width: BORDER,
                            radius: radius.into(),
                        },
                        ..container::Style::default()
                    }),
            )
        })
        .spacing(SPACING)
        .min_size(MIN_SIZE)
        .on_click(Message::PaneFocus)
        .on_resize(8, Message::PaneResized)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// Bandeau de la saisie partagée (impossible à masquer tant qu'elle est active), ou
    /// bouton pour l'activer, à droite de la barre d'onglets.
    pub(crate) fn panes_controls(&self) -> Option<Element<'_, Message>> {
        let t = &self.theme;
        let c = t.colors;
        let panes = self.panes.as_ref()?;
        if !panes.broadcast {
            return (panes.count() >= 2).then(|| {
                ui::ghost_button(t, t!("panes-broadcast"), Some(Message::ToggleBroadcast))
            });
        }
        let radius = t.radius.md;
        Some(
            container(
                row![
                    text(t!("panes-broadcast-on", count = panes.count()))
                        .size(t.text.md)
                        .color(c.text),
                    ui::danger_button(
                        t,
                        t!("panes-broadcast-stop"),
                        Some(Message::ToggleBroadcast)
                    ),
                ]
                .spacing(t.spacing.x(1.5))
                .align_y(Alignment::Center),
            )
            .padding([t.spacing.x(0.5), t.spacing.x(1.5)])
            .style(move |_| container::Style {
                background: Some(Background::Color(c.error_tint)),
                border: Border {
                    color: c.error,
                    width: 2.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            })
            .into(),
        )
    }
}

/// Pendant un glisser d'onglet seulement : position du pointeur et bouton relâché.
pub(crate) fn drag_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: iced::window::Id,
) -> Option<Message> {
    match event {
        iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
            Some(Message::TabDragMoved(position))
        }
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::TabDragEnd)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Size = Size::new(1200.0, 800.0);

    #[test]
    fn four_panes_at_most_and_one_session_per_pane() {
        let mut panes = Panes::new(Some(1));
        assert!(panes.split(Axis::Vertical, Some(2)));
        assert!(panes.split(Axis::Horizontal, Some(3)));
        // Déjà affichée ailleurs : le nouveau volet reste vide.
        assert!(panes.split(Axis::Horizontal, Some(1)));
        assert_eq!(panes.count(), 4);
        assert_eq!(panes.focused_tab(), None);
        assert!(!panes.split(Axis::Vertical, Some(4)), "pas de 5e volet");
        assert_eq!(panes.displayed(), vec![1, 2, 3]);
    }

    #[test]
    fn show_focuses_or_replaces_and_drop_swaps() {
        let mut panes = Panes::new(Some(1));
        panes.split(Axis::Vertical, Some(2));
        let right = panes.focus;
        let left = panes.pane_of(1).unwrap();
        // Déjà affichée à gauche : on y va, rien ne bouge.
        panes.show(1);
        assert_eq!(panes.focused_tab(), Some(1));
        assert_eq!(panes.tab_of(right), Some(2));
        // Pas affichée : elle remplace la session du volet actif.
        panes.show(3);
        assert_eq!(panes.focused_tab(), Some(3));
        assert_eq!(panes.displayed().len(), 2);
        // Lâchée sur l'autre volet : échange.
        panes.drop_on(right, 3);
        assert_eq!(panes.tab_of(right), Some(3));
        assert_eq!(panes.focus, right);
        assert_eq!(
            panes.pane_of(2),
            Some(left),
            "l'autre volet reprend la session déplacée"
        );
    }

    #[test]
    fn closing_a_pane_keeps_the_session_and_stops_broadcast() {
        let mut panes = Panes::new(Some(1));
        panes.split(Axis::Vertical, Some(2));
        panes.broadcast = true;
        assert!(panes.close_focused());
        assert_eq!(panes.count(), 1);
        assert_eq!(panes.focused_tab(), Some(1));
        assert!(!panes.broadcast, "saisie partagée arrêtée sous 2 volets");
        assert!(!panes.close_focused(), "le dernier volet ne se ferme pas");
        panes.forget(1);
        assert_eq!(panes.focused_tab(), None);
    }

    #[test]
    fn regions_split_the_page_and_find_the_pane_under_the_pointer() {
        let mut panes = Panes::new(Some(1));
        panes.split(Axis::Vertical, Some(2));
        let right = panes.focus;
        panes.split(Axis::Horizontal, Some(3));
        let bottom_right = panes.focus;
        let left = panes.pane_of(1).unwrap();
        let regions = panes.regions(AREA);
        let half = (AREA.width - SPACING) / 2.0;
        assert_eq!(regions[&left].width, half);
        assert_eq!(regions[&left].height, AREA.height);
        assert_eq!(regions[&right].height, (AREA.height - SPACING) / 2.0);
        let area = panes.session_area(AREA, 3).unwrap();
        assert_eq!(area.width, half - 2.0 * BORDER);
        assert_eq!(panes.pane_at(AREA, Point::new(10.0, 700.0)), Some(left));
        assert_eq!(panes.pane_at(AREA, Point::new(1100.0, 10.0)), Some(right));
        assert_eq!(
            panes.pane_at(AREA, Point::new(1100.0, 700.0)),
            Some(bottom_right)
        );
        assert_eq!(panes.pane_at(AREA, Point::new(-5.0, 10.0)), None);
    }

    // --- Dans l'application -------------------------------------------------------------

    use iced::keyboard::{Location, Modifiers, key::Named};
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use crate::session::{Command, SessionEvent};
    use crate::settings::Settings;

    /// Trois sessions de terminal : 1 et 2 connectées, 3 déconnectée ; la 1 est affichée.
    fn app() -> (App, Vec<UnboundedReceiver<Command>>) {
        let mut app = App::with(None, Settings::default(), None);
        let mut receivers = Vec::new();
        for id in [1, 2, 3] {
            let mut tab = crate::tab::tests::tab();
            tab.id = id;
            if id != 3 {
                let (sender, receiver) = unbounded_channel();
                tab.on_session(SessionEvent::Ready(sender, None));
                receivers.push(receiver);
            }
            app.tabs.push(tab);
        }
        app.resize_tabs();
        app.set_active(Some(1));
        (app, receivers)
    }

    fn written(receiver: &mut UnboundedReceiver<Command>) -> Vec<u8> {
        let mut out = Vec::new();
        while let Ok(command) = receiver.try_recv() {
            if let Command::Write(bytes) = command {
                out.extend(bytes);
            }
        }
        out
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            let key = Key::Character(c.to_string().into());
            let s = c.to_string();
            let _ = app.key(&key, &key, Location::Standard, Modifiers::empty(), Some(&s));
        }
    }

    fn press(app: &mut App, named: Named, modifiers: Modifiers) {
        let key = Key::Named(named);
        let _ = app.key(&key, &key, Location::Standard, modifiers, None);
    }

    fn shortcut(app: &mut App, letter: &str) {
        let key = Key::Character(letter.into());
        let _ = app.key(
            &key,
            &key,
            Location::Standard,
            Modifiers::CTRL | Modifiers::SHIFT,
            None,
        );
    }

    fn grid(app: &App, id: TabId) -> (usize, usize) {
        app.tabs.iter().find(|t| t.id == id).unwrap().engine.size()
    }

    #[test]
    fn panes_split_and_close_without_closing_sessions() {
        let (mut app, _rx) = app();
        let full = grid(&app, 1);
        shortcut(&mut app, "d");
        assert_eq!(app.panes.as_ref().unwrap().count(), 2);
        assert_eq!(
            app.active,
            Some(2),
            "le nouveau volet montre la 1re session libre"
        );
        shortcut(&mut app, "e");
        assert_eq!(app.active, Some(3));
        shortcut(&mut app, "d");
        assert_eq!(app.active, None, "plus de session libre : volet vide");
        assert_eq!(app.current_page(), Page::Terminal);
        // Volet vide : la liste d'hôtes cachée ne reçoit pas Entrée.
        press(&mut app, Named::Enter, Modifiers::empty());
        assert_eq!(app.current_page(), Page::Terminal);
        shortcut(&mut app, "d");
        assert_eq!(
            app.panes.as_ref().unwrap().count(),
            MAX_PANES,
            "pas de 5e volet"
        );
        // Chaque session affichée a la taille de son volet, plus petite que la page.
        for id in [1, 2, 3] {
            let (cols, rows) = grid(&app, id);
            assert!(cols < full.0 || rows < full.1, "{id} : {cols}×{rows}");
        }
        for _ in 0..3 {
            shortcut(&mut app, "x");
        }
        assert!(app.panes.is_none(), "un seul volet : page normale");
        assert_eq!(app.tabs.len(), 3, "aucune session fermée");
        assert!(app.active.is_some());
        assert_eq!(grid(&app, 1), full);
    }

    #[test]
    fn side_by_side_sessions_follow_the_separator() {
        let (mut app, _rx) = app();
        app.split_pane(Axis::Vertical);
        let (left, right) = (grid(&app, 1), grid(&app, 2));
        assert_eq!(left, right, "deux moitiés égales");
        // Même hauteur que la page, moins le cadre du volet (au plus une ligne).
        assert!(terminal_rows(&app) - left.1 <= 1, "{left:?}");
        let split = *app
            .panes
            .as_ref()
            .unwrap()
            .grid
            .layout()
            .splits()
            .next()
            .unwrap();
        let _ = app.update(Message::PaneResized(pane_grid::ResizeEvent {
            split,
            ratio: 0.25,
        }));
        assert!(
            grid(&app, 1).0 < grid(&app, 2).0 / 2,
            "gauche réduite au quart"
        );
    }

    fn terminal_rows(app: &App) -> usize {
        crate::app::terminal_grid(app.window, &app.theme, &app.metrics, false).1
    }

    #[test]
    fn shared_typing_reaches_every_connected_pane_with_its_own_encoding() {
        let (mut app, mut rx) = app();
        shortcut(&mut app, "i");
        assert!(app.panes.is_none(), "pas de saisie partagée sans volets");
        app.split_pane(Axis::Vertical);
        app.split_pane(Axis::Vertical);
        app.focus_pane(app.panes.as_ref().unwrap().pane_of(1).unwrap());
        // Désactivée au départ : seule la session active reçoit.
        type_text(&mut app, "a");
        assert_eq!(written(&mut rx[0]), b"a");
        assert!(written(&mut rx[1]).is_empty());
        shortcut(&mut app, "i");
        assert!(app.panes.as_ref().unwrap().broadcast);
        assert_eq!(
            app.broadcast_targets(1),
            vec![2],
            "la session 3 est déconnectée"
        );
        type_text(&mut app, "ls");
        assert_eq!(written(&mut rx[0]), b"ls");
        assert_eq!(written(&mut rx[1]), b"ls");
        // Chaque terminal encode selon son mode : vim (curseur applicatif) dans la 2.
        app.tabs[1].engine.feed(b"\x1b[?1h");
        press(&mut app, Named::ArrowUp, Modifiers::empty());
        assert_eq!(written(&mut rx[0]), b"\x1b[A");
        assert_eq!(written(&mut rx[1]), b"\x1bOA");
        // Les collages aussi.
        let _ = app.update(Message::Paste(1, Some("pwd".into())));
        assert_eq!(written(&mut rx[1]), b"pwd");
        // Défiler (Maj+PageHaut) reste local.
        press(&mut app, Named::PageUp, Modifiers::SHIFT);
        assert!(written(&mut rx[1]).is_empty());
        // Un volet ne suffit plus : arrêtée d'elle-même.
        shortcut(&mut app, "x");
        shortcut(&mut app, "x");
        assert!(app.panes.is_none());
        assert!(app.broadcast_targets(app.active.unwrap()).is_empty());
    }

    #[test]
    fn a_dragged_tab_lands_in_the_pane_under_the_pointer() {
        let (mut app, _rx) = app();
        app.split_pane(Axis::Vertical);
        let l = &app.theme.layout;
        // Fenêtre : volet droit = droite de la page, sous la barre d'onglets.
        let right = Point::new(app.window.width - 50.0, l.tab_bar_height + 100.0);
        let left = Point::new(l.sidebar_width + 60.0, l.tab_bar_height + 100.0);
        let _ = app.update(Message::TabPressed(3));
        let _ = app.update(Message::TabDragMoved(right));
        let _ = app.update(Message::TabDragEnd);
        let panes = app.panes.as_ref().unwrap();
        assert_eq!(panes.displayed(), vec![1, 3]);
        assert_eq!(app.active, Some(3));
        // Glissée sur l'autre volet : échange.
        let _ = app.update(Message::TabPressed(3));
        let _ = app.update(Message::TabDragMoved(left));
        let _ = app.update(Message::TabDragEnd);
        let panes = app.panes.as_ref().unwrap();
        assert_eq!(panes.focused_tab(), Some(3));
        assert_eq!(panes.displayed().len(), 2);
        assert!(panes.pane_of(1).is_some());
        // Relâché sur la barre d'onglets : rien ne bouge.
        let _ = app.update(Message::TabPressed(2));
        let _ = app.update(Message::TabDragMoved(Point::new(400.0, 10.0)));
        let _ = app.update(Message::TabDragEnd);
        assert!(app.panes.as_ref().unwrap().pane_of(2).is_none());
        assert!(app.panes.as_ref().unwrap().drag.is_none());
    }

    #[test]
    fn closing_a_displayed_session_fills_its_pane() {
        let (mut app, _rx) = app();
        app.split_pane(Axis::Vertical);
        assert_eq!(app.active, Some(2));
        shortcut(&mut app, "w");
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active, Some(3), "le volet reprend la session libre");
        shortcut(&mut app, "w");
        assert_eq!(app.active, None, "plus de session libre : volet vide");
        assert_eq!(app.panes.as_ref().unwrap().displayed(), vec![1]);
        let _ = app.update(Message::Close(1));
        assert!(app.panes.is_none(), "plus aucune session : plus de volets");
    }
}
