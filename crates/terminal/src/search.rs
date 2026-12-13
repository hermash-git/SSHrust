//! Recherche dans l'historique et l'écran (`RegexSearch` d'alacritty_terminal).
//!
//! Le texte cherché est littéral (les caractères spéciaux des expressions régulières sont
//! échappés) ; la casse est ignorée sauf si le texte contient une majuscule (règle
//! d'alacritty). Toutes les correspondances de la grille sont listées (au plus
//! [`MAX_MATCHES`], les plus récentes), ce qui donne le compteur « 3 / 17 ».

use std::cell::RefCell;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};

/// Nombre maximal de correspondances listées (les plus proches du bas sont gardées).
pub const MAX_MATCHES: usize = 10_000;

/// État affiché par la barre de recherche.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SearchStatus {
    /// Rang (à partir de 1) de la correspondance courante, `None` si aucune.
    pub current: Option<usize>,
    /// Nombre de correspondances listées.
    pub total: usize,
    /// Il y en avait plus que [`MAX_MATCHES`] : les plus anciennes ne sont pas listées.
    pub truncated: bool,
}

pub(crate) struct Search {
    /// `RefCell` : les DFA d'alacritty ont un cache modifié à chaque recherche, y compris
    /// pendant la copie de l'écran (`snapshot(&self)`).
    regex: RefCell<RegexSearch>,
    /// Correspondances triées du haut vers le bas.
    matches: Vec<Match>,
    truncated: bool,
    /// Correspondance courante (coordonnées de la grille).
    focus: Option<Match>,
    /// Des octets sont arrivés depuis le dernier calcul : `matches` est à refaire.
    dirty: bool,
}

/// Échappe les caractères spéciaux pour chercher le texte tel quel.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl Search {
    /// `None` si le texte est vide ou si l'expression ne peut pas être construite.
    pub(crate) fn new<T>(term: &Term<T>, text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        let regex = RegexSearch::new(&escape(text)).ok()?;
        let mut search = Self {
            regex: RefCell::new(regex),
            matches: Vec::new(),
            truncated: false,
            focus: None,
            dirty: true,
        };
        search.refresh(term);
        // Première correspondance : la plus récente (la plus basse).
        search.focus = search.matches.last().cloned();
        Some(search)
    }

    /// Recalcule la liste si des octets sont arrivés.
    fn refresh<T>(&mut self, term: &Term<T>) {
        if !self.dirty {
            return;
        }
        let top = Point::new(term.topmost_line(), Column(0));
        let bottom = Point::new(term.bottommost_line(), term.last_column());
        let regex = self.regex.get_mut();
        // Du bas vers le haut : si la limite est atteinte, ce sont les plus anciennes qui
        // manquent.
        let mut found: Vec<Match> = RegexIter::new(bottom, top, Direction::Left, term, regex)
            .take(MAX_MATCHES + 1)
            .collect();
        self.truncated = found.len() > MAX_MATCHES;
        found.truncate(MAX_MATCHES);
        found.reverse();
        self.matches = found;
        self.dirty = false;
    }

    /// Des octets sont arrivés : `grown` = lignes ajoutées à l'historique (la grille a
    /// glissé d'autant vers le haut). Quand l'historique est plein, le glissement n'est pas
    /// connu : la correspondance courante est alors revalidée à l'affichage.
    pub(crate) fn output_arrived(&mut self, grown: usize) {
        self.dirty = true;
        if let Some(focus) = self.focus.as_mut() {
            let shift = |p: &Point| Point::new(p.line - grown as i32, p.column);
            *focus = shift(focus.start())..=shift(focus.end());
        }
    }

    /// Passe à la correspondance suivante : `older` = vers le haut (plus ancienne).
    pub(crate) fn step<T>(&mut self, term: &Term<T>, older: bool) {
        self.refresh(term);
        let len = self.matches.len();
        if len == 0 {
            self.focus = None;
            return;
        }
        let index = match &self.focus {
            None => len - 1,
            Some(focus) => {
                // Première correspondance qui commence au même endroit ou après.
                let at = self.matches.partition_point(|m| m.start() < focus.start());
                let exact = at < len && self.matches[at] == *focus;
                match (older, exact) {
                    (true, _) => (at + len - 1) % len,
                    (false, true) => (at + 1) % len,
                    (false, false) => at % len,
                }
            }
        };
        self.focus = Some(self.matches[index].clone());
    }

    pub(crate) fn focus(&self) -> Option<&Match> {
        self.focus.as_ref()
    }

    pub(crate) fn status<T>(&mut self, term: &Term<T>) -> SearchStatus {
        self.refresh(term);
        let current = self.focus.as_ref().and_then(|focus| {
            self.matches
                .binary_search_by(|m| m.start().cmp(focus.start()))
                .ok()
                .filter(|&i| self.matches[i] == *focus)
                .map(|i| i + 1)
        });
        SearchStatus {
            current,
            total: self.matches.len(),
            truncated: self.truncated,
        }
    }

    /// Correspondances qui touchent les lignes `first..=last` de la grille (zone affichée),
    /// recalculées à chaque image : toujours justes, même pendant un flot de sortie.
    pub(crate) fn visible<T>(&self, term: &Term<T>, first: Line, last: Line) -> Vec<Match> {
        let Ok(mut regex) = self.regex.try_borrow_mut() else {
            return Vec::new();
        };
        // On part d'une ligne plus haut pour attraper une correspondance coupée par le bord.
        let start = Point::new(Line(first.0 - 1).max(term.topmost_line()), Column(0));
        let end = Point::new(last, term.last_column());
        RegexIter::new(start, end, Direction::Right, term, &mut regex)
            .filter(|m| m.end().line >= first)
            .collect()
    }
}

/// Cellules (ligne de la grille, colonne) couvertes par une correspondance, limitées aux
/// lignes `first..=last`.
pub(crate) fn cells(m: &Match, cols: usize, first: Line, last: Line) -> Vec<(Line, usize)> {
    let mut out = Vec::new();
    let (start, end) = (*m.start(), *m.end());
    let mut line = start.line.max(first);
    while line <= end.line.min(last) {
        let from = if line == start.line {
            start.column.0
        } else {
            0
        };
        let to = if line == end.line {
            end.column.0
        } else {
            cols.saturating_sub(1)
        };
        out.extend((from..=to.min(cols.saturating_sub(1))).map(|col| (line, col)));
        line += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_keeps_text_literal() {
        assert_eq!(escape("a.b*c"), "a\\.b\\*c");
        assert_eq!(escape("[x](y)"), "\\[x\\]\\(y\\)");
        assert_eq!(escape("é ü"), "é ü");
    }

    #[test]
    fn cells_cover_wrapped_matches() {
        let m = Point::new(Line(0), Column(8))..=Point::new(Line(1), Column(1));
        assert_eq!(
            cells(&m, 10, Line(0), Line(5)),
            vec![(Line(0), 8), (Line(0), 9), (Line(1), 0), (Line(1), 1)]
        );
        // Ligne 0 hors de la zone affichée.
        assert_eq!(
            cells(&m, 10, Line(1), Line(5)),
            vec![(Line(1), 0), (Line(1), 1)]
        );
    }
}
