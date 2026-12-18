//! Moteur de terminal headless : alacritty_terminal analyse les octets, on expose des
//! instantanés d'écran aux couleurs résolues. Aucune dépendance à l'interface ici.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{self, Term, TermMode, color::Colors};
use alacritty_terminal::vte::ansi::{self, Color, CursorShape as AnsiCursorShape, NamedColor};

use crate::highlight::{Highlight, Highlighter};
use crate::input::InputMode;
use crate::links;
use crate::search::{self, Search, SearchStatus};
use alacritty_terminal::term::search::RegexSearch;

/// Couleur RVB 8 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Assombrit la couleur (attribut « dim »).
    fn dim(self) -> Self {
        let f = |c: u8| (u16::from(c) * 2 / 3) as u8;
        Self::new(f(self.r), f(self.g), f(self.b))
    }
}

/// Palette fournie par l'application (jamais de couleur en dur dans le moteur).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    /// Fond des cellules sélectionnées.
    pub selection: Rgb,
    /// Fond des correspondances de la recherche.
    pub search_match: Rgb,
    /// Fond (et texte) de la correspondance courante.
    pub search_focus: Rgb,
    pub search_focus_text: Rgb,
    /// 16 couleurs ANSI : 8 normales puis 8 vives.
    pub ansi: [Rgb; 16],
}

/// Granularité d'une sélection à la souris.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionKind {
    /// Caractère par caractère (clic simple puis glisser).
    Simple,
    /// Mot par mot (double clic).
    Word,
    /// Ligne par ligne (triple clic).
    Line,
}

/// Forme du curseur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    HollowBlock,
    Underline,
    Beam,
}

/// Curseur visible à l'écran (coordonnées dans la zone affichée).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    pub shape: CursorShape,
}

/// Une cellule prête à dessiner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenCell {
    pub c: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Caractère double largeur : occupe aussi la cellule suivante.
    pub wide: bool,
    /// Seconde moitié d'un caractère double largeur : rien à dessiner.
    pub spacer: bool,
    /// Cellule dans la sélection (son fond vaut déjà `Palette::selection`).
    pub selected: bool,
}

/// Instantané de la zone visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    /// Cellules ligne par ligne (`rows × cols`).
    pub cells: Vec<ScreenCell>,
    pub cursor: Option<Cursor>,
    /// Nombre de lignes d'historique au-dessus de la vue (0 = en bas).
    pub display_offset: usize,
    pub history_size: usize,
    /// L'application demande la souris : clics et molette lui sont envoyés.
    pub mouse_tracking: bool,
    /// Un lien ouvrable est survolé avec Ctrl (souligné ; Ctrl+clic l'ouvre).
    pub link_hovered: bool,
    /// Fond par défaut (utile pour ne dessiner que les fonds différents).
    pub background: Rgb,
    pub cursor_color: Rgb,
}

impl Screen {
    pub fn row(&self, row: usize) -> &[ScreenCell] {
        &self.cells[row * self.cols..(row + 1) * self.cols]
    }

    /// Texte de la ligne, sans les espaces de fin (pratique pour les tests).
    pub fn row_text(&self, row: usize) -> String {
        let text: String = self
            .row(row)
            .iter()
            .filter(|c| !c.spacer)
            .map(|c| c.c)
            .collect();
        text.trim_end().to_owned()
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Récupère les événements émis par alacritty_terminal pendant l'analyse.
///
/// `send_event` ne reçoit que `&self` : la file est derrière un `Mutex` partagé avec le moteur.
#[derive(Clone, Default)]
struct Listener(Arc<Mutex<Vec<Event>>>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        if let Ok(mut queue) = self.0.lock() {
            queue.push(event);
        }
    }
}

/// Moteur de terminal.
pub struct Engine {
    term: Term<Listener>,
    parser: ansi::Processor,
    palette: Palette,
    events: Listener,
    /// Réponses à renvoyer au shell (position du curseur, attributs, couleurs…).
    replies: Vec<u8>,
    title: Option<String>,
    search: Option<Search>,
    /// Règles de surlignage compilées (vide = aucune).
    highlights: Highlighter,
    /// Expression des adresses, construite au premier survol.
    url_regex: Option<RegexSearch>,
    /// Lien survolé avec Ctrl : début, fin (grille) et adresse ouvrable.
    hovered: Option<(Point, Point, String)>,
}

impl Engine {
    /// Crée un terminal de `cols` × `rows` (minimum 1 × 1).
    pub fn new(cols: usize, rows: usize, palette: Palette) -> Self {
        let size = Size {
            cols: cols.max(1),
            rows: rows.max(1),
        };
        let events = Listener::default();
        Self {
            term: Term::new(term::Config::default(), &size, events.clone()),
            parser: ansi::Processor::new(),
            palette,
            events,
            replies: Vec::new(),
            title: None,
            search: None,
            highlights: Highlighter::default(),
            url_regex: None,
            hovered: None,
        }
    }

    /// Forme du curseur quand le programme distant n'en demande pas (DECSCUSR l'emporte,
    /// comme dans vim ou tmux).
    pub fn set_default_cursor(&mut self, shape: CursorShape) {
        let shape = match shape {
            CursorShape::Block => AnsiCursorShape::Block,
            CursorShape::HollowBlock => AnsiCursorShape::HollowBlock,
            CursorShape::Underline => AnsiCursorShape::Underline,
            CursorShape::Beam => AnsiCursorShape::Beam,
        };
        self.term.set_options(term::Config {
            default_cursor_style: ansi::CursorStyle {
                shape,
                blinking: false,
            },
            ..term::Config::default()
        });
        // `set_options` renvoie le titre courant : file d'événements vidée tout de suite.
        self.process_events();
    }

    /// Analyse des octets reçus du shell.
    pub fn feed(&mut self, bytes: &[u8]) {
        let history = self.term.history_size();
        // Le contenu change : le lien survolé sera recherché au prochain mouvement.
        self.hovered = None;
        self.parser.advance(&mut self.term, bytes);
        self.process_events();
        if let Some(search) = self.search.as_mut() {
            search.output_arrived(self.term.history_size().saturating_sub(history));
        }
    }

    /// Cherche `text` dans l'historique et l'écran ; la correspondance la plus récente
    /// devient la courante et la vue défile jusqu'à elle. Texte vide = recherche effacée.
    pub fn search(&mut self, text: &str) -> SearchStatus {
        self.search = Search::new(&self.term, text);
        self.reveal_focus();
        self.search_status()
    }

    /// Correspondance suivante : `older` = vers le haut (plus ancienne), sinon vers le bas.
    pub fn search_step(&mut self, older: bool) -> SearchStatus {
        if let Some(search) = self.search.as_mut() {
            search.step(&self.term, older);
        }
        self.reveal_focus();
        self.search_status()
    }

    pub fn search_status(&mut self) -> SearchStatus {
        match self.search.as_mut() {
            Some(search) => search.status(&self.term),
            None => SearchStatus::default(),
        }
    }

    /// Lien ouvrable sous la cellule `row`, `col` de la vue (OSC 8 ou adresse du texte) :
    /// il devient le lien survolé (souligné). `None` si aucun lien ouvrable (voir
    /// [`links::is_openable`]).
    pub fn hover_link(&mut self, row: usize, col: usize) -> Option<&str> {
        let (point, _) = self.grid_point(row, col, false);
        if self.url_regex.is_none() {
            self.url_regex = links::url_regex();
        }
        let regex = self.url_regex.as_mut()?;
        self.hovered = links::link_at(&self.term, regex, point)
            .filter(|(uri, _, _)| links::is_openable(uri))
            .map(|(uri, start, end)| (start, end, uri));
        self.hovered_link()
    }

    pub fn hovered_link(&self) -> Option<&str> {
        self.hovered.as_ref().map(|(_, _, uri)| uri.as_str())
    }

    pub fn clear_link_hover(&mut self) {
        self.hovered = None;
    }

    /// Ferme la recherche (la vue reste où elle est).
    pub fn clear_search(&mut self) {
        self.search = None;
    }

    /// Fait défiler la vue pour que la correspondance courante soit visible (centrée si elle
    /// était hors de la vue).
    fn reveal_focus(&mut self) {
        let Some(line) = self
            .search
            .as_ref()
            .and_then(|s| s.focus())
            .map(|m| m.start().line.0)
        else {
            return;
        };
        let rows = self.term.screen_lines() as i32;
        let offset = self.term.grid().display_offset() as i32;
        if (0..rows).contains(&(line + offset)) {
            return;
        }
        let target = (rows / 2 - line).clamp(0, self.term.history_size() as i32);
        self.term.scroll_display(Scroll::Delta(target - offset));
    }

    /// Octets que le terminal doit renvoyer au shell (à écrire sur le canal SSH).
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Titre demandé par le programme distant (OSC 0/2), s'il y en a un.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Modes qui changent l'encodage du clavier et du collage.
    pub fn input_mode(&self) -> InputMode {
        let mode = self.term.mode();
        InputMode {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            mouse: mouse_protocol(*mode),
        }
    }

    fn process_events(&mut self) {
        let events = match self.events.0.lock() {
            Ok(mut queue) => std::mem::take(&mut *queue),
            Err(_) => return,
        };
        for event in events {
            match event {
                Event::PtyWrite(text) => self.replies.extend_from_slice(text.as_bytes()),
                Event::ColorRequest(index, format) => {
                    let color = match index {
                        0..256 => Some(Color::Indexed(index as u8)),
                        256 => Some(Color::Named(NamedColor::Foreground)),
                        257 => Some(Color::Named(NamedColor::Background)),
                        258 => Some(Color::Named(NamedColor::Cursor)),
                        _ => None,
                    };
                    if let Some(color) = color {
                        let rgb = self.resolve(color, self.term.colors());
                        let reply = format(ansi::Rgb {
                            r: rgb.r,
                            g: rgb.g,
                            b: rgb.b,
                        });
                        self.replies.extend_from_slice(reply.as_bytes());
                    }
                }
                Event::Title(title) => self.title = Some(title),
                Event::ResetTitle => self.title = None,
                // Presse-papiers (OSC 52), cloche, taille en pixels : plus tard.
                _ => {}
            }
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(Size {
            cols: cols.max(1),
            rows: rows.max(1),
        });
        self.hovered = None;
        // Les lignes ont pu être recoupées : on repart du bas.
        if let Some(search) = self.search.as_mut() {
            search.output_arrived(0);
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.term.columns(), self.term.screen_lines())
    }

    /// Fait défiler la vue : positif = vers l'historique.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Démarre une sélection à la cellule `row`, `col` de la vue. `right_half` : le clic est
    /// sur la moitié droite de la cellule (la cellule n'est alors pas incluse au départ).
    pub fn start_selection(
        &mut self,
        row: usize,
        col: usize,
        right_half: bool,
        kind: SelectionKind,
    ) {
        let ty = match kind {
            SelectionKind::Simple => SelectionType::Simple,
            SelectionKind::Word => SelectionType::Semantic,
            SelectionKind::Line => SelectionType::Lines,
        };
        let (point, side) = self.grid_point(row, col, right_half);
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    /// Étend la sélection en cours jusqu'à la cellule `row`, `col` de la vue.
    pub fn update_selection(&mut self, row: usize, col: usize, right_half: bool) {
        let (point, side) = self.grid_point(row, col, right_half);
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Texte sélectionné (historique compris), `None` si rien n'est sélectionné.
    /// Les espaces en fin de ligne (remplissage d'une application plein écran) ne sont pas copiés.
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .map(|text| trim_line_ends(&text))
            .filter(|text| !text.is_empty())
    }

    /// Nombre de colonnes occupées par du texte sur la ligne `line` de la grille : la sélection
    /// n'est pas dessinée au-delà (zone vide). Une ligne repliée sur la suivante est pleine.
    fn text_end(&self, line: Line) -> usize {
        let row = &self.term.grid()[line];
        let cols = self.term.columns();
        if row[Column(cols - 1)].flags.contains(Flags::WRAPLINE) {
            return cols;
        }
        (0..cols)
            .rev()
            .find(|&col| !matches!(row[Column(col)].c, ' ' | '\t' | '\0'))
            .map_or(0, |col| col + 1)
    }

    /// Convertit une cellule de la vue en point de la grille (qui tient compte du défilement).
    fn grid_point(&self, row: usize, col: usize, right_half: bool) -> (Point, Side) {
        let (cols, rows) = self.size();
        let line = row.min(rows - 1) as i32 - self.term.grid().display_offset() as i32;
        let side = if right_half { Side::Right } else { Side::Left };
        (Point::new(Line(line), Column(col.min(cols - 1))), side)
    }

    /// Règles de surlignage, dans l'ordre de priorité (la première qui colore une cellule
    /// l'emporte). Les règles invalides sont ignorées : voir [`crate::highlight::check`].
    pub fn set_highlights(&mut self, rules: &[Highlight]) {
        self.highlights = Highlighter::new(rules);
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
    }

    /// Copie la zone visible avec les couleurs résolues.
    pub fn snapshot(&self) -> Screen {
        let content = self.term.renderable_content();
        let (cols, rows) = self.size();
        let offset = content.display_offset;
        let colors = content.colors;
        let blank = ScreenCell {
            c: ' ',
            fg: self.palette.foreground,
            bg: self.palette.background,
            bold: false,
            italic: false,
            underline: false,
            wide: false,
            spacer: false,
            selected: false,
        };
        let selection = content.selection;
        // Fin du texte de chaque ligne visible, calculée seulement s'il y a une sélection.
        let text_ends: Vec<usize> = match selection {
            Some(_) => (0..rows)
                .map(|row| self.text_end(Line(row as i32 - offset as i32)))
                .collect(),
            None => Vec::new(),
        };
        let mut cells = vec![blank; cols * rows];
        let hovered = self.hovered.as_ref().map(|(start, end, _)| (start, end));
        let first_line = Line(-(offset as i32));
        let last_line = Line(rows as i32 - 1 - offset as i32);
        let link_hovered =
            hovered.is_some_and(|(start, end)| start.line <= last_line && end.line >= first_line);
        // Correspondances visibles (recalculées : justes même pendant un flot de sortie).
        let first = Line(-(offset as i32));
        let last = Line(rows as i32 - 1 - offset as i32);
        let mut found = vec![None; cols * rows];
        if let Some(s) = &self.search {
            for m in s.visible(&self.term, first, last) {
                let focused = s.focus() == Some(&m);
                for (line, col) in search::cells(&m, cols, first, last) {
                    found[(line.0 + offset as i32) as usize * cols + col] = Some(focused);
                }
            }
        }

        // Surlignage des mots-clés (zone affichée seulement, recalculé à chaque image).
        let painted = if self.highlights.is_empty() {
            Vec::new()
        } else {
            self.highlights.paint(&self.term, first, last, cols)
        };

        for indexed in content.display_iter {
            let row = indexed.point.line.0 + offset as i32;
            let col = indexed.point.column.0;
            if row < 0 || row as usize >= rows || col >= cols {
                continue;
            }
            let cell = indexed.cell;
            let flags = cell.flags;
            let mut fg = self.resolve(cell.fg, colors);
            let mut bg = self.resolve(cell.bg, colors);
            if flags.contains(Flags::DIM) {
                fg = fg.dim();
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if let Some(color) = painted.get(row as usize * cols + col).copied().flatten() {
                fg = color;
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            match found[row as usize * cols + col] {
                Some(true) => {
                    bg = self.palette.search_focus;
                    fg = self.palette.search_focus_text;
                }
                Some(false) => bg = self.palette.search_match,
                None => {}
            }
            let selected = selection.is_some_and(|range| range.contains(indexed.point))
                && col < text_ends[row as usize];
            if selected {
                bg = self.palette.selection;
            }
            cells[row as usize * cols + col] = ScreenCell {
                c: cell.c,
                fg,
                bg,
                bold: flags.contains(Flags::BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline: flags.intersects(Flags::ALL_UNDERLINES)
                    || hovered.is_some_and(|(start, end)| {
                        *start <= indexed.point && indexed.point <= *end
                    }),
                wide: flags.contains(Flags::WIDE_CHAR),
                spacer: flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
                selected,
            };
        }

        // La ligne du curseur à l'écran vaut `line + display_offset` ; masqué hors de la vue.
        let cursor_row = content.cursor.point.line.0 + offset as i32;
        let shape = match content.cursor.shape {
            AnsiCursorShape::Hidden => None,
            AnsiCursorShape::Block => Some(CursorShape::Block),
            AnsiCursorShape::HollowBlock => Some(CursorShape::HollowBlock),
            AnsiCursorShape::Underline => Some(CursorShape::Underline),
            AnsiCursorShape::Beam => Some(CursorShape::Beam),
        };
        let cursor = shape
            .filter(|_| (0..rows as i32).contains(&cursor_row))
            .map(|shape| Cursor {
                row: cursor_row as usize,
                col: content.cursor.point.column.0.min(cols - 1),
                shape,
            });

        Screen {
            cols,
            rows,
            cells,
            cursor,
            display_offset: offset,
            history_size: self.term.history_size(),
            mouse_tracking: self.term.mode().intersects(TermMode::MOUSE_MODE),
            link_hovered,
            background: self.palette.background,
            cursor_color: self.palette.cursor,
        }
    }

    /// Résout une couleur de cellule. Les couleurs redéfinies par le programme distant
    /// (OSC 4/10/11) sont prioritaires sur la palette.
    fn resolve(&self, color: Color, colors: &Colors) -> Rgb {
        let p = &self.palette;
        let from = |rgb: ansi::Rgb| Rgb::new(rgb.r, rgb.g, rgb.b);
        match color {
            Color::Spec(rgb) => from(rgb),
            Color::Indexed(i) => colors[i as usize]
                .map(from)
                .unwrap_or_else(|| indexed_color(i, p)),
            Color::Named(name) => {
                if let Some(rgb) = colors[name] {
                    return from(rgb);
                }
                let n = name as usize;
                match name {
                    NamedColor::Foreground | NamedColor::BrightForeground => p.foreground,
                    NamedColor::Background => p.background,
                    NamedColor::Cursor => p.cursor,
                    NamedColor::DimForeground => p.foreground.dim(),
                    _ if n < 16 => p.ansi[n],
                    // DimBlack..DimWhite suivent DimForeground dans l'ordre ANSI.
                    _ => p.ansi[(n - NamedColor::DimBlack as usize) % 8].dim(),
                }
            }
        }
    }
}

/// Palette xterm 256 couleurs : 16 de la palette, cube 6×6×6, puis 24 gris.
fn indexed_color(i: u8, palette: &Palette) -> Rgb {
    match i {
        0..16 => palette.ansi[i as usize],
        16..232 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { v * 40 + 55 };
            Rgb::new(level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        232.. => {
            let v = 8 + (i - 232) * 10;
            Rgb::new(v, v, v)
        }
    }
}

/// Souris demandée par l'application, d'après les modes DECSET du terminal.
fn mouse_protocol(mode: TermMode) -> crate::mouse::MouseProtocol {
    use crate::mouse::{MouseEncoding, MouseTracking};
    let tracking = if mode.contains(TermMode::MOUSE_MOTION) {
        MouseTracking::Motion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseTracking::Drag
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseTracking::Click
    } else {
        MouseTracking::Off
    };
    let encoding = if mode.contains(TermMode::SGR_MOUSE) {
        MouseEncoding::Sgr
    } else if mode.contains(TermMode::UTF8_MOUSE) {
        MouseEncoding::Utf8
    } else {
        MouseEncoding::X10
    };
    crate::mouse::MouseProtocol { tracking, encoding }
}

/// Retire les espaces et tabulations en fin de chaque ligne d'un texte copié.
fn trim_line_ends(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        let mut ansi = [Rgb::default(); 16];
        for (i, c) in ansi.iter_mut().enumerate() {
            *c = Rgb::new(i as u8, 0, 0);
        }
        Palette {
            foreground: Rgb::new(200, 200, 200),
            background: Rgb::new(1, 2, 3),
            cursor: Rgb::new(9, 9, 9),
            selection: Rgb::new(50, 60, 70),
            search_match: Rgb::new(70, 60, 10),
            search_focus: Rgb::new(250, 190, 40),
            search_focus_text: Rgb::new(1, 2, 3),
            ansi,
        }
    }

    fn engine(bytes: &[u8]) -> Engine {
        let mut e = Engine::new(20, 5, palette());
        e.feed(bytes);
        e
    }

    #[test]
    fn mouse_modes_follow_decset() {
        use crate::mouse::{MouseEncoding, MouseTracking};
        let mut engine = Engine::new(10, 3, palette());
        assert_eq!(engine.input_mode().mouse.tracking, MouseTracking::Off);
        assert!(!engine.snapshot().mouse_tracking);
        // Ce qu'envoie vim avec `:set mouse=a` (ttymouse=sgr) : 1002 puis 1006.
        engine.feed(b"\x1b[?1002h\x1b[?1006h");
        let mouse = engine.input_mode().mouse;
        assert_eq!(mouse.tracking, MouseTracking::Drag);
        assert_eq!(mouse.encoding, MouseEncoding::Sgr);
        assert!(engine.snapshot().mouse_tracking);
        engine.feed(b"\x1b[?1002l\x1b[?1006l");
        assert_eq!(engine.input_mode().mouse.tracking, MouseTracking::Off);
    }

    #[test]
    fn default_cursor_shape_yields_to_the_program() {
        let mut engine = Engine::new(10, 3, palette());
        engine.set_default_cursor(CursorShape::Beam);
        assert_eq!(engine.snapshot().cursor.unwrap().shape, CursorShape::Beam);
        // DECSCUSR 4 (souligné fixe) demandé par le programme : il l'emporte…
        engine.feed(b"\x1b[4 q");
        assert_eq!(
            engine.snapshot().cursor.unwrap().shape,
            CursorShape::Underline
        );
        // … et DECSCUSR 0 revient au style par défaut choisi.
        engine.feed(b"\x1b[0 q");
        assert_eq!(engine.snapshot().cursor.unwrap().shape, CursorShape::Beam);
    }

    #[test]
    fn plain_text_and_cursor() {
        let s = engine(b"hello").snapshot();
        assert_eq!(s.row_text(0), "hello");
        assert_eq!(
            s.cursor,
            Some(Cursor {
                row: 0,
                col: 5,
                shape: CursorShape::Block
            })
        );
        assert_eq!(s.row(0)[0].fg, palette().foreground);
        assert_eq!(s.row(0)[0].bg, palette().background);
    }

    #[test]
    fn sgr_colors_are_resolved_from_palette() {
        let s = engine(b"\x1b[31mR\x1b[1;94mB\x1b[0m").snapshot();
        assert_eq!(s.row(0)[0].fg, palette().ansi[1]);
        assert_eq!(s.row(0)[1].fg, palette().ansi[12]);
        assert!(s.row(0)[1].bold);
    }

    #[test]
    fn indexed_and_truecolor() {
        let s = engine(b"\x1b[38;5;196mA\x1b[48;2;10;20;30mB").snapshot();
        assert_eq!(s.row(0)[0].fg, Rgb::new(255, 0, 0));
        assert_eq!(s.row(0)[1].bg, Rgb::new(10, 20, 30));
        assert_eq!(indexed_color(232, &palette()), Rgb::new(8, 8, 8));
        assert_eq!(indexed_color(255, &palette()), Rgb::new(238, 238, 238));
    }

    #[test]
    fn inverse_swaps_colors() {
        let c = engine(b"\x1b[7mX").snapshot().row(0)[0];
        assert_eq!((c.fg, c.bg), (palette().background, palette().foreground));
    }

    #[test]
    fn wide_char_takes_two_cells() {
        let s = engine("日x".as_bytes()).snapshot();
        assert!(s.row(0)[0].wide);
        assert!(s.row(0)[1].spacer);
        assert_eq!(s.row(0)[2].c, 'x');
        assert_eq!(s.row_text(0), "日x");
    }

    #[test]
    fn hidden_cursor_mode() {
        assert_eq!(engine(b"\x1b[?25l").snapshot().cursor, None);
    }

    #[test]
    fn scrollback_moves_view_and_hides_cursor() {
        let mut e = engine(b"");
        for i in 0..10 {
            e.feed(format!("line{i}\r\n").as_bytes());
        }
        let s = e.snapshot();
        assert_eq!(s.history_size, 6);
        assert_eq!(s.row_text(0), "line6");
        e.scroll(3);
        let s = e.snapshot();
        assert_eq!(s.display_offset, 3);
        assert_eq!(s.row_text(0), "line3");
        assert_eq!(s.cursor, None, "le curseur est sous la vue");
        e.scroll_to_bottom();
        assert_eq!(e.snapshot().display_offset, 0);
    }

    #[test]
    fn resize_changes_snapshot_size() {
        let mut e = engine(b"abc");
        e.resize(40, 10);
        let s = e.snapshot();
        assert_eq!((s.cols, s.rows, s.cells.len()), (40, 10, 400));
        assert_eq!(s.row_text(0), "abc");
    }

    #[test]
    fn device_queries_produce_replies() {
        let mut e = engine(b"ab\x1b[6n");
        assert_eq!(e.take_replies(), b"\x1b[1;3R");
        assert!(e.take_replies().is_empty());
        e.feed(b"\x1b]11;?\x07");
        let reply = String::from_utf8(e.take_replies()).unwrap();
        assert!(reply.starts_with("\x1b]11;rgb:0101/0202/0303"), "{reply:?}");
    }

    #[test]
    fn input_mode_and_title_follow_remote() {
        let mut e = engine(b"\x1b[?1h\x1b[?2004h\x1b]2;vim\x07");
        assert_eq!(
            e.input_mode(),
            InputMode {
                app_cursor: true,
                alt_screen: false,
                bracketed_paste: true,
                mouse: Default::default(),
            }
        );
        assert_eq!(e.title(), Some("vim"));
        e.feed(b"\x1b[?1l");
        assert!(!e.input_mode().app_cursor);
    }

    #[test]
    fn simple_selection_highlights_and_copies() {
        let mut e = engine(b"hello world\r\nsecond");
        e.start_selection(0, 6, false, SelectionKind::Simple);
        e.update_selection(1, 2, true);
        let s = e.snapshot();
        assert!(!s.row(0)[5].selected);
        assert!(s.row(0)[6].selected && s.row(1)[2].selected);
        assert!(!s.row(1)[3].selected);
        assert_eq!(s.row(0)[6].bg, palette().selection);
        assert_eq!(e.selection_text().as_deref(), Some("world\nsec"));
        e.clear_selection();
        assert_eq!(e.selection_text(), None);
        assert!(!e.snapshot().row(0)[6].selected);
    }

    #[test]
    fn selection_stops_where_the_text_ends() {
        // « ab » puis une ligne vide puis « cd » : glisser de (0,0) à (2,5).
        let mut e = engine(b"ab\r\n\r\ncd");
        e.start_selection(0, 0, false, SelectionKind::Simple);
        e.update_selection(2, 5, true);
        let s = e.snapshot();
        assert!(s.row(0)[1].selected);
        assert!(!s.row(0)[2].selected && !s.row(0)[10].selected);
        assert!(!s.row(1)[0].selected, "ligne vide : rien de surligné");
        assert!(s.row(2)[1].selected && !s.row(2)[2].selected);
        assert_eq!(e.selection_text().as_deref(), Some("ab\n\ncd"));
        // Une sélection entièrement dans le vide ne surligne rien.
        e.start_selection(0, 5, false, SelectionKind::Simple);
        e.update_selection(0, 9, true);
        assert!(e.snapshot().row(0).iter().all(|cell| !cell.selected));
        // Les espaces au milieu du texte restent sélectionnés.
        let mut e = engine(b"a    b");
        e.start_selection(0, 0, false, SelectionKind::Line);
        assert!(e.snapshot().row(0)[3].selected);
    }

    #[test]
    fn trailing_spaces_are_not_copied() {
        // Espaces écrits sur fond coloré (comme une application plein écran) : alacritty les
        // garde, la copie les retire ; une ligne repliée reste pleine.
        let mut e = engine(b"\x1b[44mtitre     \x1b[0m\r\nsuite");
        e.start_selection(0, 0, false, SelectionKind::Simple);
        e.update_selection(1, 4, true);
        assert_eq!(e.selection_text().as_deref(), Some("titre\nsuite"));
        assert!(!e.snapshot().row(0)[7].selected);
        assert_eq!(trim_line_ends("a \t\nb  \n"), "a\nb\n");
    }

    #[test]
    fn word_and_line_selection() {
        let mut e = engine(b"ls -la /tmp\r\nnext");
        e.start_selection(0, 8, false, SelectionKind::Word);
        // Le « / » ne coupe pas un mot : un chemin se sélectionne en entier.
        assert_eq!(e.selection_text().as_deref(), Some("/tmp"));
        e.start_selection(0, 0, false, SelectionKind::Line);
        assert_eq!(e.selection_text().as_deref(), Some("ls -la /tmp\n"));
    }

    #[test]
    fn selection_follows_scrollback() {
        let mut e = engine(b"");
        for i in 0..10 {
            e.feed(format!("line{i}\r\n").as_bytes());
        }
        e.scroll(4);
        // Ligne 0 de la vue = « line2 » une fois remonté de 4 lignes.
        e.start_selection(0, 0, false, SelectionKind::Line);
        assert_eq!(e.selection_text().as_deref(), Some("line2\n"));
        e.scroll_to_bottom();
        assert_eq!(e.selection_text().as_deref(), Some("line2\n"));
    }

    #[test]
    fn alternate_screen_is_separate() {
        let mut e = engine(b"main");
        e.feed(b"\x1b[?1049h\x1b[Halt");
        assert_eq!(e.snapshot().row_text(0), "alt");
        e.feed(b"\x1b[?1049l");
        assert_eq!(e.snapshot().row_text(0), "main");
    }

    #[test]
    fn search_finds_a_word_in_ten_thousand_lines() {
        let mut e = Engine::new(80, 24, palette());
        let mut text = String::new();
        for i in 0..10_000 {
            if i == 123 {
                text.push_str("ligne 123 aiguille\r\n");
            } else {
                text.push_str(&format!("ligne {i} foin\r\n"));
            }
        }
        e.feed(text.as_bytes());
        assert!(e.snapshot().history_size >= 9_000);

        let started = std::time::Instant::now();
        let status = e.search("aiguille");
        let elapsed = started.elapsed();
        assert_eq!(status.total, 1);
        assert_eq!(status.current, Some(1));
        assert!(!status.truncated);
        // La vue a remonté jusqu'à la correspondance, surlignée comme courante.
        let screen = e.snapshot();
        let row = (0..screen.rows)
            .find(|&r| screen.row_text(r).contains("aiguille"))
            .expect("correspondance visible");
        let col = screen.row_text(row).find("aiguille").unwrap();
        assert_eq!(screen.row(row)[col].bg, palette().search_focus);
        assert_eq!(screen.row(row)[col].fg, palette().search_focus_text);
        assert_ne!(screen.row(row)[col - 1].bg, palette().search_focus);
        eprintln!("recherche dans 10 000 lignes : {elapsed:?}");
        assert!(elapsed.as_millis() < 2_000, "{elapsed:?}");
    }

    #[test]
    fn search_steps_through_matches_and_wraps() {
        let mut e = engine(b"un mot\r\ndeux\r\ntrois mot\r\nMOT quatre");
        // Minuscules seulement : la casse est ignorée.
        let status = e.search("mot");
        assert_eq!((status.current, status.total), (Some(3), 3));
        // Vers le haut (plus ancienne), puis retour au début par le bas.
        assert_eq!(e.search_step(true).current, Some(2));
        assert_eq!(e.search_step(true).current, Some(1));
        assert_eq!(e.search_step(true).current, Some(3));
        assert_eq!(e.search_step(false).current, Some(1));
        // Une majuscule rend la recherche sensible à la casse.
        assert_eq!(e.search("MOT").total, 1);
        // Texte littéral : le point n'est pas un joker.
        assert_eq!(e.search("m.t").total, 0);
        // Texte vide = plus de surlignage.
        assert_eq!(e.search(""), SearchStatus::default());
        let screen = e.snapshot();
        assert!(screen.cells.iter().all(|c| c.bg != palette().search_match));
    }

    #[test]
    fn other_matches_are_highlighted_and_follow_new_output() {
        let mut e = engine(b"abc x abc\r\n");
        e.search("abc");
        let s = e.snapshot();
        // La plus récente (à droite) est la courante, l'autre est simplement surlignée.
        assert_eq!(s.row(0)[0].bg, palette().search_match);
        assert_eq!(s.row(0)[6].bg, palette().search_focus);
        // Nouvelle sortie : le compte et le surlignage suivent.
        e.feed(b"encore abc\r\n");
        assert_eq!(e.search_status().total, 3);
        let s = e.snapshot();
        assert_eq!(s.row(1)[7].bg, palette().search_match);
        // La courante n'a pas changé.
        assert_eq!(s.row(0)[6].bg, palette().search_focus);
        e.clear_search();
        assert_eq!(e.snapshot().row(0)[0].bg, palette().background);
    }

    #[test]
    fn plain_urls_are_found_trimmed_and_underlined() {
        let mut e = Engine::new(60, 5, palette());
        e.feed(b"voir https://example.org/doc. fin");
        assert_eq!(e.hover_link(0, 4), None, "sur l'espace");
        assert_eq!(e.hover_link(0, 10), Some("https://example.org/doc"));
        let s = e.snapshot();
        assert!(s.link_hovered);
        assert!(s.row(0)[5].underline && s.row(0)[27].underline);
        // Le point final n'en fait pas partie.
        assert!(!s.row(0)[28].underline);
        assert_eq!(e.hover_link(0, 28), None);
        // Nouvelle sortie : le survol est oublié.
        e.hover_link(0, 10);
        e.feed(b"!");
        assert!(!e.snapshot().link_hovered);
    }

    #[test]
    fn wrapped_urls_and_osc8_links() {
        // 20 colonnes : l'adresse passe à la ligne suivante.
        let mut e = engine(b"xx https://example.org/longue");
        assert_eq!(e.hover_link(1, 2), Some("https://example.org/longue"));
        // Lien OSC 8 : le texte affiché n'est pas l'adresse.
        let mut e = engine(b"\x1b]8;;https://example.org/osc\x1b\\cliquez\x1b]8;;\x1b\\ ici");
        assert_eq!(e.hover_link(0, 3), Some("https://example.org/osc"));
        let s = e.snapshot();
        assert!((0..7).all(|c| s.row(0)[c].underline));
        assert!(!s.row(0)[7].underline);
        assert_eq!(e.hover_link(0, 9), None);
    }

    #[test]
    fn dangerous_links_are_never_offered() {
        let mut e = engine(b"\x1b]8;;file:///etc/passwd\x1b\\doc\x1b]8;;\x1b\\");
        assert_eq!(e.hover_link(0, 1), None);
        assert!(!e.snapshot().link_hovered);
        let mut e = engine(b"javascript:alert(1)");
        assert_eq!(e.hover_link(0, 3), None);
    }

    fn rule(pattern: &str, color: Rgb) -> Highlight {
        Highlight {
            pattern: pattern.into(),
            color,
        }
    }

    const RED: Rgb = Rgb::new(250, 0, 0);
    const GREEN: Rgb = Rgb::new(0, 250, 0);
    const YELLOW: Rgb = Rgb::new(250, 250, 0);

    #[test]
    fn highlights_color_text_without_touching_the_bytes() {
        use crate::highlight::{regex_pattern, word_pattern};
        let mut e = engine(b"eth0 is up, upload\r\nUP down");
        let before = e.snapshot();
        e.set_highlights(&[
            rule(&word_pattern("is up"), YELLOW),
            rule(&word_pattern("up"), RED),
            rule(&regex_pattern(r"\beth\d+\b"), GREEN),
        ]);
        let s = e.snapshot();
        // Texte et fonds inchangés : seule la couleur du texte bouge.
        assert_eq!(s.row_text(0), before.row_text(0));
        assert!(s.cells.iter().zip(&before.cells).all(|(a, b)| a.bg == b.bg));
        let fg = |row: usize, col: usize| s.row(row)[col].fg;
        assert!((0..4).all(|c| fg(0, c) == GREEN));
        // « is up » passe avant « up » (ordre des règles).
        assert!((5..10).all(|c| fg(0, c) == YELLOW));
        // `upload` n'est pas le mot `up` ; casse ignorée : `UP` est coloré.
        assert!((12..18).all(|c| fg(0, c) == palette().foreground));
        assert_eq!((fg(1, 0), fg(1, 1)), (RED, RED));
        assert_eq!(fg(1, 3), palette().foreground);
        // Plus aucune règle : couleurs d'origine.
        e.set_highlights(&[]);
        assert_eq!(e.snapshot(), before);
    }

    #[test]
    fn highlights_follow_wrapped_lines_and_yield_to_search_and_selection() {
        use crate::highlight::word_pattern;
        // 20 colonnes : le nom d'interface passe à la ligne suivante.
        let mut e = engine(b"xxxxxxxxxxxxxxx GigabitEthernet0/1 up");
        e.set_highlights(&[
            rule(&word_pattern("GigabitEthernet0/1"), GREEN),
            rule(&word_pattern("up"), RED),
            // Invalide : ignorée sans empêcher les autres.
            rule("(oups", YELLOW),
        ]);
        let s = e.snapshot();
        assert_eq!(s.row(0)[16].fg, GREEN);
        assert_eq!(s.row(1)[0].fg, GREEN);
        assert_eq!(s.row(1)[13].fg, GREEN);
        assert_eq!(s.row(1)[14].fg, palette().foreground);
        assert_eq!(s.row(1)[15].fg, RED);
        // La correspondance courante de la recherche garde ses couleurs.
        e.search("up");
        let s = e.snapshot();
        assert_eq!(s.row(1)[15].fg, palette().search_focus_text);
        assert_eq!(s.row(1)[15].bg, palette().search_focus);
        e.clear_search();
        e.start_selection(1, 15, false, SelectionKind::Simple);
        e.update_selection(1, 16, true);
        let s = e.snapshot();
        assert_eq!(s.row(1)[15].bg, palette().selection);
        assert_eq!(s.row(1)[15].fg, RED);
    }

    #[test]
    fn highlights_stay_cheap_on_a_full_screen() {
        use crate::highlight::{regex_pattern, word_pattern};
        let mut e = Engine::new(200, 50, palette());
        let line = "GigabitEthernet0/1 is up, line protocol is down  10.0.0.1/24 \
                    aabb.ccdd.eeff  fe80::1  0 input errors, 0 CRC, 3 drops  warning ";
        for _ in 0..2_000 {
            e.feed(line.as_bytes());
            e.feed(b"\r\n");
        }
        let rules = [
            rule(
                &regex_pattern(r"\b(administratively down|warn(ing)?)\b"),
                YELLOW,
            ),
            rule(
                &regex_pattern(r"\b(down|errors?|fail(ed|ure)?|denied|drops?|crc)\b"),
                RED,
            ),
            rule(&regex_pattern(r"\b(up|connected|established)\b"), GREEN),
            rule(
                &regex_pattern(r"\b(\d{1,3}\.){3}\d{1,3}(/\d{1,2})?\b"),
                Rgb::new(0, 0, 250),
            ),
            rule(
                &regex_pattern(r"\b[0-9a-f]{1,4}(:[0-9a-f]{0,4}){2,7}\b"),
                Rgb::new(0, 0, 250),
            ),
            rule(
                &regex_pattern(r"\b[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4}\b"),
                RED,
            ),
            rule(&word_pattern("GigabitEthernet0/1"), GREEN),
        ];
        let plain = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(e.snapshot());
        }
        let plain = plain.elapsed() / 20;
        e.set_highlights(&rules);
        let colored = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(e.snapshot());
        }
        let colored = colored.elapsed() / 20;
        eprintln!("instantané 200×50 : {plain:?} sans règle, {colored:?} avec 7 groupes");
        assert!(colored.as_millis() < 200, "{colored:?}");
    }
}
