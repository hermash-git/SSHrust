//! Widget iced (canvas) qui dessine un [`Screen`].
//!
//! Performance : les fonds sont dessinés par séries de cellules contiguës de même couleur,
//! le texte par séries de même couleur et même style, jamais une cellule à la fois.
//!
//! Le widget ne modifie rien lui-même : la souris produit des [`TerminalEvent`] que
//! l'application transforme en messages (sélection, défilement).

use iced::font::{Style, Weight};
use std::time::{Duration, Instant};

use iced::mouse::ScrollDelta;
use iced::widget::canvas::{self, Action, Event, Frame, Geometry, Text};
use iced::widget::text::{LineHeight, Shaping};
use iced::{Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, keyboard, mouse};

use crate::engine::{CursorShape, Rgb, Screen, ScreenCell, SelectionKind};
use crate::mouse::{MouseAction, MouseButton};

/// Dimensions d'une cellule, en pixels logiques.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
}

impl Default for CellMetrics {
    /// Valeurs de repli (JetBrains Mono 14 px) quand aucune police n'est mesurée.
    fn default() -> Self {
        Self {
            width: 8.4,
            height: 18.0,
            font_size: 14.0,
        }
    }
}

impl CellMetrics {
    /// Mesure une police monospace (TTF/OTF) pour une taille en pixels.
    ///
    /// Largeur = avance du glyphe « M » ; hauteur = ascendante − descendante + interligne,
    /// arrondie au pixel pour que les fonds de lignes successives se touchent sans liseré.
    /// `None` si le fichier n'est pas une police lisible.
    pub fn from_font(data: &[u8], font_size: f32) -> Option<Self> {
        Self::from_font_face(data, 0, font_size)
    }

    /// Comme [`CellMetrics::from_font`], pour la face `index` d'une collection (`.ttc`).
    pub fn from_font_face(data: &[u8], index: u32, font_size: f32) -> Option<Self> {
        let face = ttf_parser::Face::parse(data, index).ok()?;
        let scale = font_size / f32::from(face.units_per_em());
        let advance = face.glyph_hor_advance(face.glyph_index('M')?)?;
        let line =
            f32::from(face.ascender()) - f32::from(face.descender()) + f32::from(face.line_gap());
        Some(Self {
            width: f32::from(advance) * scale,
            height: (line * scale).round(),
            font_size,
        })
    }

    /// Nombre de colonnes et de lignes qui tiennent dans `size` (minimum 1 × 1).
    pub fn grid_size(&self, size: Size) -> (usize, usize) {
        let cols = (size.width / self.width).floor().max(1.0) as usize;
        let rows = (size.height / self.height).floor().max(1.0) as usize;
        (cols, rows)
    }
}

/// Interaction souris, en coordonnées de cellules de la vue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalEvent {
    /// Bouton gauche enfoncé (simple, double ou triple clic).
    SelectionStart {
        row: usize,
        col: usize,
        right_half: bool,
        kind: SelectionKind,
    },
    /// Glisser avec le bouton gauche enfoncé (émis seulement quand la cellule change).
    SelectionUpdate {
        row: usize,
        col: usize,
        right_half: bool,
    },
    /// Bouton gauche relâché.
    SelectionEnd,
    /// Molette : nombre de lignes, positif = vers le haut (l'historique).
    Scroll(i32),
    /// L'application a demandé la souris (et Maj n'est pas tenue) : interaction à lui
    /// rapporter sur la cellule (`row`, `col`).
    Mouse {
        action: MouseAction,
        row: usize,
        col: usize,
        modifiers: keyboard::Modifiers,
    },
    /// Molette rapportée à l'application : `lines` crans, positif = vers le haut.
    MouseWheel {
        lines: i32,
        row: usize,
        col: usize,
        modifiers: keyboard::Modifiers,
    },
    /// Ctrl (Cmd sur macOS) tenu au-dessus de la cellule : chercher un lien à souligner.
    LinkHover { row: usize, col: usize },
    /// Ctrl relâché ou pointeur sorti : plus de lien souligné.
    LinkLeave,
    /// Ctrl+clic sur le lien souligné : l'ouvrir.
    OpenLink,
}

/// État interne du widget (géré par iced entre deux images).
#[derive(Debug, Default)]
pub struct ViewState {
    dragging: bool,
    last_cell: Option<(usize, usize, bool)>,
    /// Dernier clic : instant, cellule et nombre de clics successifs (1 à 3).
    last_click: Option<(Instant, (usize, usize), u8)>,
    /// Défilement en pixels (pavé tactile) pas encore converti en lignes.
    scroll_pixels: f32,
    /// Modificateurs tenus (Maj force la sélection locale en mode souris).
    modifiers: keyboard::Modifiers,
    /// Bouton tenu pendant un rapport souris (glisser).
    held: Option<MouseButton>,
    /// Cellule survolée avec Ctrl (`LinkHover` déjà envoyé pour elle).
    link_cell: Option<(usize, usize)>,
}

/// Programme canvas qui dessine un instantané d'écran.
pub struct TerminalView<'a, Message> {
    pub screen: &'a Screen,
    pub metrics: CellMetrics,
    pub font: Font,
    on_event: Option<Box<dyn Fn(TerminalEvent) -> Message + 'a>>,
}

impl<'a, Message> TerminalView<'a, Message> {
    pub fn new(screen: &'a Screen, metrics: CellMetrics) -> Self {
        Self {
            screen,
            metrics,
            font: Font::MONOSPACE,
            on_event: None,
        }
    }

    /// Police du terminal (monospace ; la même que celle mesurée par [`CellMetrics`]).
    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    /// Active la souris : chaque interaction est transformée en message par `f`.
    pub fn on_event(mut self, f: impl Fn(TerminalEvent) -> Message + 'a) -> Self {
        self.on_event = Some(Box::new(f));
        self
    }

    /// Interaction souris à rapporter à l'application, s'il y en a une.
    /// Suivi du survol avec Ctrl : `LinkHover` à chaque nouvelle cellule, `LinkLeave` quand
    /// Ctrl est relâché ou que le pointeur sort.
    fn link_hover(
        &self,
        state: &mut ViewState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<TerminalEvent> {
        let cell = cursor
            .position_in(bounds)
            .filter(|_| state.modifiers.command())
            .map(|position| {
                let (row, col, _) = self.cell_at(position);
                (row, col)
            });
        if cell == state.link_cell {
            return None;
        }
        state.link_cell = cell;
        Some(match cell {
            Some((row, col)) => TerminalEvent::LinkHover { row, col },
            None => TerminalEvent::LinkLeave,
        })
    }

    fn mouse_report(
        &self,
        state: &mut ViewState,
        event: &mouse::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<TerminalEvent> {
        let button = |b: &mouse::Button| match b {
            mouse::Button::Left => Some(MouseButton::Left),
            mouse::Button::Middle => Some(MouseButton::Middle),
            mouse::Button::Right => Some(MouseButton::Right),
            _ => None,
        };
        let modifiers = state.modifiers;
        let mouse_event = |action, (row, col, _): (usize, usize, bool)| TerminalEvent::Mouse {
            action,
            row,
            col,
            modifiers,
        };
        match event {
            mouse::Event::ButtonPressed(b) => {
                let b = button(b)?;
                let cell = self.cell_at(cursor.position_in(bounds)?);
                state.held = Some(b);
                state.last_cell = Some(cell);
                Some(mouse_event(MouseAction::Press(b), cell))
            }
            mouse::Event::ButtonReleased(b) => {
                let b = button(b)?;
                state.held.take()?;
                // Hors du widget aussi : position bornée à la grille.
                let cell = self.cell_at(cursor.position_from(bounds.position())?);
                Some(mouse_event(MouseAction::Release(b), cell))
            }
            mouse::Event::CursorMoved { .. } => {
                let position = match state.held {
                    Some(_) => cursor.position_from(bounds.position())?,
                    None => cursor.position_in(bounds)?,
                };
                let cell = self.cell_at(position);
                // Un rapport par changement de cellule, pas par pixel.
                if state.last_cell == Some(cell) {
                    return None;
                }
                state.last_cell = Some(cell);
                Some(mouse_event(MouseAction::Motion(state.held), cell))
            }
            mouse::Event::WheelScrolled { delta } => {
                let (row, col, _) = self.cell_at(cursor.position_in(bounds)?);
                let lines = match *delta {
                    // Un cran = un rapport (l'application choisit son pas).
                    ScrollDelta::Lines { y, .. } => y.round() as i32,
                    ScrollDelta::Pixels { y, .. } => {
                        state.scroll_pixels += y;
                        let lines = (state.scroll_pixels / self.metrics.height).trunc();
                        state.scroll_pixels -= lines * self.metrics.height;
                        lines as i32
                    }
                };
                (lines != 0).then_some(TerminalEvent::MouseWheel {
                    lines,
                    row,
                    col,
                    modifiers,
                })
            }
            _ => None,
        }
    }

    /// Cellule sous le point `p` (relatif au widget), bornée à la grille.
    fn cell_at(&self, p: Point) -> (usize, usize, bool) {
        let m = self.metrics;
        let x = (p.x / m.width).max(0.0);
        let col = (x as usize).min(self.screen.cols - 1);
        let row = ((p.y / m.height).max(0.0) as usize).min(self.screen.rows - 1);
        (row, col, x.fract() >= 0.5)
    }

    /// Barre de défilement fine à droite, visible seulement quand on remonte l'historique.
    fn draw_scroll_indicator(&self, frame: &mut Frame, size: Size) {
        let s = self.screen;
        if s.display_offset == 0 || s.history_size == 0 {
            return;
        }
        let total = (s.history_size + s.rows) as f32;
        let height = (size.height * s.rows as f32 / total).max(24.0);
        let top = (size.height - height) * (s.history_size - s.display_offset) as f32
            / s.history_size as f32;
        let color = Color {
            a: 0.35,
            ..Self::color(s.cursor_color)
        };
        frame.fill_rectangle(
            Point::new(size.width - 5.0, top),
            Size::new(3.0, height),
            color,
        );
    }

    fn color(rgb: Rgb) -> Color {
        Color::from_rgb8(rgb.r, rgb.g, rgb.b)
    }

    fn cell_origin(&self, row: usize, col: usize) -> Point {
        Point::new(
            col as f32 * self.metrics.width,
            row as f32 * self.metrics.height,
        )
    }

    fn text(&self, content: String, origin: Point, cell: &ScreenCell, fg: Rgb) -> Text {
        Text {
            content,
            position: origin,
            color: Self::color(fg),
            size: Pixels(self.metrics.font_size),
            line_height: LineHeight::Absolute(Pixels(self.metrics.height)),
            font: Font {
                // Semibold (600) et non Bold (700) : le gras de JetBrains Mono déclare une
                // graisse de 558, et cosmic-text prend la face la plus proche de la graisse
                // demandée ; avec 700 il retombait sur une police proportionnelle (texte gras
                // décalé). 600 choisit aussi le gras à 700 des polices système.
                weight: if cell.bold {
                    Weight::Semibold
                } else {
                    Weight::Normal
                },
                style: if cell.italic {
                    Style::Italic
                } else {
                    Style::Normal
                },
                ..self.font
            },
            // Pas de mise en forme avancée : une cellule = un glyphe, c'est bien plus rapide.
            shaping: Shaping::Basic,
            ..Text::default()
        }
    }

    fn draw_backgrounds(&self, frame: &mut Frame, row: usize, cells: &[ScreenCell]) {
        let m = self.metrics;
        let mut start = 0;
        while start < cells.len() {
            let bg = cells[start].bg;
            let end = start + cells[start..].iter().take_while(|c| c.bg == bg).count();
            if bg != self.screen.background {
                frame.fill_rectangle(
                    self.cell_origin(row, start),
                    Size::new((end - start) as f32 * m.width, m.height),
                    Self::color(bg),
                );
            }
            start = end;
        }
    }

    fn draw_text(&self, frame: &mut Frame, row: usize, cells: &[ScreenCell]) {
        let m = self.metrics;
        let same_style = |a: &ScreenCell, b: &ScreenCell| {
            a.fg == b.fg && a.bold == b.bold && a.italic == b.italic && a.underline == b.underline
        };
        let mut start = 0;
        while start < cells.len() {
            let first = cells[start];
            if first.spacer {
                start += 1;
                continue;
            }
            // Un caractère large est dessiné seul pour ne pas décaler la suite de la ligne.
            let end = if first.wide {
                start + 1
            } else {
                start
                    + cells[start..]
                        .iter()
                        .take_while(|c| !c.wide && !c.spacer && same_style(c, &first))
                        .count()
            };
            let content: String = cells[start..end].iter().map(|c| c.c).collect();
            let origin = self.cell_origin(row, start);
            if !content.trim().is_empty() {
                frame.fill_text(self.text(content.trim_end().to_owned(), origin, &first, first.fg));
            }
            if first.underline {
                let width = if first.wide { 2 } else { end - start };
                frame.fill_rectangle(
                    Point::new(origin.x, origin.y + m.height - 2.0),
                    Size::new(width as f32 * m.width, 1.0),
                    Self::color(first.fg),
                );
            }
            start = end;
        }
    }

    fn draw_cursor(&self, frame: &mut Frame) {
        let Some(cursor) = self.screen.cursor else {
            return;
        };
        let m = self.metrics;
        let cell = self.screen.row(cursor.row)[cursor.col];
        let width = if cell.wide { 2.0 * m.width } else { m.width };
        let origin = self.cell_origin(cursor.row, cursor.col);
        let color = Self::color(self.screen.cursor_color);
        match cursor.shape {
            CursorShape::Block => {
                frame.fill_rectangle(origin, Size::new(width, m.height), color);
                if !cell.c.is_whitespace() {
                    frame.fill_text(self.text(cell.c.to_string(), origin, &cell, cell.bg));
                }
            }
            CursorShape::HollowBlock => {
                let (x, y) = (origin.x, origin.y);
                frame.fill_rectangle(origin, Size::new(width, 1.0), color);
                frame.fill_rectangle(
                    Point::new(x, y + m.height - 1.0),
                    Size::new(width, 1.0),
                    color,
                );
                frame.fill_rectangle(origin, Size::new(1.0, m.height), color);
                frame.fill_rectangle(
                    Point::new(x + width - 1.0, y),
                    Size::new(1.0, m.height),
                    color,
                );
            }
            CursorShape::Beam => frame.fill_rectangle(origin, Size::new(2.0, m.height), color),
            CursorShape::Underline => frame.fill_rectangle(
                Point::new(origin.x, origin.y + m.height - 2.0),
                Size::new(width, 2.0),
                color,
            ),
        }
    }
}

impl<Message> canvas::Program<Message> for TerminalView<'_, Message> {
    type State = ViewState;

    fn update(
        &self,
        state: &mut ViewState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let on_event = self.on_event.as_ref()?;
        let event = match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
                // Non capturé : l'application suit aussi les modificateurs.
                return self
                    .link_hover(state, bounds, cursor)
                    .map(|e| Action::publish(on_event(e)));
            }
            Event::Mouse(event) => event,
            _ => return None,
        };
        let publish = |e: TerminalEvent| Some(Action::publish(on_event(e)).and_capture());
        // Liens : Ctrl+clic sur le lien souligné l'ouvre, avant tout autre usage du clic
        // (sélection ou rapport à vim / tmux).
        if matches!(event, mouse::Event::ButtonPressed(mouse::Button::Left))
            && state.modifiers.command()
            && self.screen.link_hovered
            && cursor.is_over(bounds)
        {
            return publish(TerminalEvent::OpenLink);
        }
        if matches!(
            event,
            mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft
        ) && !state.dragging
            && let Some(e) = self.link_hover(state, bounds, cursor)
        {
            return Some(Action::publish(on_event(e)));
        }
        // Rapport à l'application : demandé par elle, vue en bas (pas dans l'historique),
        // et Maj non tenue (Maj = sélection locale, comme dans les terminaux courants).
        let report = self.screen.mouse_tracking
            && self.screen.display_offset == 0
            && !state.modifiers.shift();
        if report || state.held.is_some() {
            if let Some(action) = self.mouse_report(state, event, bounds, cursor) {
                return publish(action);
            }
            if report {
                return None;
            }
        }
        match event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let position = cursor.position_in(bounds)?;
                let (row, col, right_half) = self.cell_at(position);
                let now = Instant::now();
                // Double/triple clic : même cellule, moins de 400 ms après le précédent.
                let count = match state.last_click {
                    Some((at, cell, n))
                        if cell == (row, col) && now - at < Duration::from_millis(400) =>
                    {
                        n % 3 + 1
                    }
                    _ => 1,
                };
                state.last_click = Some((now, (row, col), count));
                state.dragging = true;
                state.last_cell = Some((row, col, right_half));
                let kind = match count {
                    1 => SelectionKind::Simple,
                    2 => SelectionKind::Word,
                    _ => SelectionKind::Line,
                };
                publish(TerminalEvent::SelectionStart {
                    row,
                    col,
                    right_half,
                    kind,
                })
            }
            mouse::Event::CursorMoved { .. } if state.dragging => {
                // Hors du widget aussi : la position est bornée à la grille.
                let position = cursor.position_from(bounds.position())?;
                let cell = self.cell_at(position);
                if state.last_cell == Some(cell) {
                    return None;
                }
                state.last_cell = Some(cell);
                let (row, col, right_half) = cell;
                publish(TerminalEvent::SelectionUpdate {
                    row,
                    col,
                    right_half,
                })
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) if state.dragging => {
                state.dragging = false;
                publish(TerminalEvent::SelectionEnd)
            }
            mouse::Event::WheelScrolled { delta } if cursor.is_over(bounds) => {
                let lines = match *delta {
                    // Un cran de molette = 3 lignes.
                    ScrollDelta::Lines { y, .. } => (y * 3.0).round() as i32,
                    ScrollDelta::Pixels { y, .. } => {
                        state.scroll_pixels += y;
                        let lines = (state.scroll_pixels / self.metrics.height).trunc();
                        state.scroll_pixels -= lines * self.metrics.height;
                        lines as i32
                    }
                };
                if lines == 0 {
                    None
                } else {
                    publish(TerminalEvent::Scroll(lines))
                }
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        _state: &ViewState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.on_event.is_some() && cursor.is_over(bounds) && self.screen.link_hovered {
            mouse::Interaction::Pointer
        } else if self.on_event.is_some() && cursor.is_over(bounds) {
            // Souris captée par l'application (vim, htop…) : flèche ; sinon sélection.
            if self.screen.mouse_tracking && self.screen.display_offset == 0 {
                mouse::Interaction::Idle
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _state: &ViewState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(
            Point::ORIGIN,
            bounds.size(),
            Self::color(self.screen.background),
        );
        for row in 0..self.screen.rows {
            let cells = self.screen.row(row);
            self.draw_backgrounds(&mut frame, row, cells);
            self.draw_text(&mut frame, row, cells);
        }
        self.draw_cursor(&mut frame);
        self.draw_scroll_indicator(&mut frame, bounds.size());
        vec![frame.into_geometry()]
    }
}
