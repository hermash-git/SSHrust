//! Widget iced (canvas) qui dessine un [`Screen`].
//!
//! Performance : les fonds sont dessinés par séries de cellules contiguës de même couleur,
//! le texte par séries de même couleur et même style, jamais une cellule à la fois.

use iced::font::{Style, Weight};
use iced::widget::canvas::{self, Frame, Geometry, Text};
use iced::widget::text::{LineHeight, Shaping};
use iced::{Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::engine::{CursorShape, Rgb, Screen, ScreenCell};

/// Dimensions d'une cellule, en pixels logiques.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
}

impl Default for CellMetrics {
    /// Valeurs provisoires (police mono système, 14 px) : la police mono sera embarquée
    /// et mesurée à l'étape 3.
    fn default() -> Self {
        Self {
            width: 8.4,
            height: 18.0,
            font_size: 14.0,
        }
    }
}

impl CellMetrics {
    /// Nombre de colonnes et de lignes qui tiennent dans `size` (minimum 1 × 1).
    pub fn grid_size(&self, size: Size) -> (usize, usize) {
        let cols = (size.width / self.width).floor().max(1.0) as usize;
        let rows = (size.height / self.height).floor().max(1.0) as usize;
        (cols, rows)
    }
}

/// Programme canvas qui dessine un instantané d'écran.
pub struct TerminalView<'a> {
    pub screen: &'a Screen,
    pub metrics: CellMetrics,
    pub font: Font,
}

impl<'a> TerminalView<'a> {
    pub fn new(screen: &'a Screen, metrics: CellMetrics) -> Self {
        Self {
            screen,
            metrics,
            font: Font::MONOSPACE,
        }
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
                weight: if cell.bold {
                    Weight::Bold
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

impl<Message> canvas::Program<Message> for TerminalView<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &(),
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
        vec![frame.into_geometry()]
    }
}
