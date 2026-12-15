//! Surlignage de mots-clés : règles « motif → couleur du texte », appliquées à la zone
//! affichée à chaque image (même mécanique que la recherche). Les octets reçus ne sont
//! jamais modifiés, seul l'affichage change.
//!
//! Les expressions sont celles d'alacritty (`RegexSearch`, DFA paresseux) : la limite de
//! mot Unicode `\b` n'y existe pas, elle est remplacée par sa version ASCII `(?-u:\b)`
//! (une lettre accentuée compte alors comme une limite). La casse est ignorée sauf si le
//! motif contient une majuscule, comme pour la recherche ; chaque règle garde sa propre
//! règle de casse même quand plusieurs sont fusionnées. `^` et `$` ne sont pas des ancres
//! de ligne pour alacritty, et une correspondance vide (`x*` sur « y ») est ignorée.

use std::cell::RefCell;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};

use crate::engine::Rgb;
use crate::search;

/// Longueur maximale d'un motif (garde-fou : la taille des automates reste raisonnable).
pub const MAX_PATTERN_LEN: usize = 500;

/// Une règle prête pour le moteur : expression (syntaxe d'alacritty) et couleur du texte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Highlight {
    pub pattern: String,
    pub color: Rgb,
}

/// Limite de mot ASCII (la version Unicode est refusée par les DFA d'alacritty).
const WORD_EDGE: &str = "(?-u:\\b)";

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Expression d'un mot cherché tel quel : caractères spéciaux échappés, limites de mot
/// ajoutées aux bouts qui sont des lettres ou des chiffres (`up` ne colore pas `upload`).
pub fn word_pattern(text: &str) -> String {
    let mut out = String::new();
    if text.chars().next().is_some_and(is_word) {
        out.push_str(WORD_EDGE);
    }
    out.push_str(&search::escape(text));
    if text.chars().last().is_some_and(is_word) {
        out.push_str(WORD_EDGE);
    }
    out
}

/// Expression tapée par l'utilisateur : `\b` et `\B` passent en ASCII, le reste est gardé.
pub fn regex_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(b @ ('b' | 'B')) => {
                out.push_str("(?-u:\\");
                out.push(b);
                out.push(')');
            }
            Some(next) => {
                out.push('\\');
                out.push(next);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Majuscule hors échappement (`\D`, `\S`, `\W`… ne comptent pas).
fn has_uppercase(pattern: &str) -> bool {
    let mut escaped = false;
    pattern.chars().any(|c| {
        let upper = !escaped && c.is_uppercase();
        escaped = !escaped && c == '\\';
        upper
    })
}

/// Fixe la casse de la règle elle-même, pour qu'elle survive à la fusion avec d'autres.
fn cased(pattern: &str) -> String {
    if has_uppercase(pattern) {
        format!("(?-i:{pattern})")
    } else {
        format!("(?i:{pattern})")
    }
}

/// Pourquoi une expression est refusée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    TooLong,
    /// Expression invalide : message technique du moteur d'expressions (en anglais).
    Invalid(String),
}

/// Vérifie qu'une expression (déjà passée par [`word_pattern`] ou [`regex_pattern`]) est
/// utilisable par le moteur.
pub fn check(pattern: &str) -> Result<(), PatternError> {
    if pattern.is_empty() {
        return Err(PatternError::Empty);
    }
    if pattern.len() > MAX_PATTERN_LEN {
        return Err(PatternError::TooLong);
    }
    RegexSearch::new(&cased(pattern)).map(drop).map_err(|e| {
        let text = e.to_string();
        PatternError::Invalid(text.lines().next().unwrap_or_default().to_owned())
    })
}

/// Groupe de règles consécutives de même couleur, fusionnées en une seule expression.
struct Group {
    /// `RefCell` : les DFA d'alacritty modifient leur cache pendant `snapshot(&self)`.
    regex: RefCell<RegexSearch>,
    color: Rgb,
}

/// Règles compilées d'un moteur.
#[derive(Default)]
pub(crate) struct Highlighter {
    groups: Vec<Group>,
}

impl Highlighter {
    /// Compile les règles (les invalides sont ignorées : l'interface les refuse avant).
    /// L'ordre compte : la première règle qui colore une cellule l'emporte. Seules les
    /// règles CONSÉCUTIVES de même couleur sont fusionnées, ce qui garde cet ordre exact
    /// tout en limitant le nombre de passages sur l'écran.
    pub(crate) fn new(rules: &[Highlight]) -> Self {
        let mut merged: Vec<(String, Rgb)> = Vec::new();
        for rule in rules.iter().filter(|r| check(&r.pattern).is_ok()) {
            let part = cased(&rule.pattern);
            match merged.last_mut() {
                Some((pattern, color)) if *color == rule.color => {
                    pattern.push('|');
                    pattern.push_str(&part);
                }
                _ => merged.push((part, rule.color)),
            }
        }
        let groups = merged
            .into_iter()
            .filter_map(|(pattern, color)| {
                let regex = RegexSearch::new(&pattern).ok()?;
                Some(Group {
                    regex: RefCell::new(regex),
                    color,
                })
            })
            .collect();
        Self { groups }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// Couleur de texte imposée à chaque cellule de la zone affichée (lignes `first..=last`
    /// de la grille, `cols` colonnes) ; `None` = couleur d'origine.
    pub(crate) fn paint<T>(
        &self,
        term: &Term<T>,
        first: Line,
        last: Line,
        cols: usize,
    ) -> Vec<Option<Rgb>> {
        let rows = (last.0 - first.0 + 1).max(0) as usize;
        let mut out = vec![None; rows * cols];
        // Une ligne plus haut pour attraper un mot coupé par le bord de la vue.
        let start = Point::new(Line(first.0 - 1).max(term.topmost_line()), Column(0));
        let end = Point::new(last, term.last_column());
        for group in &self.groups {
            let Ok(mut regex) = group.regex.try_borrow_mut() else {
                continue;
            };
            for m in RegexIter::new(start, end, Direction::Right, term, &mut regex) {
                if m.end().line < first {
                    continue;
                }
                for (line, col) in search::cells(&m, cols, first, last) {
                    let slot = &mut out[(line.0 - first.0) as usize * cols + col];
                    if slot.is_none() {
                        *slot = Some(group.color);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_get_ascii_boundaries_only_on_word_ends() {
        assert_eq!(word_pattern("up"), "(?-u:\\b)up(?-u:\\b)");
        assert_eq!(word_pattern("Gi0/1"), "(?-u:\\b)Gi0/1(?-u:\\b)");
        assert_eq!(word_pattern("->"), "\\->");
        assert_eq!(word_pattern("a.b"), "(?-u:\\b)a\\.b(?-u:\\b)");
    }

    #[test]
    fn user_boundaries_become_ascii() {
        assert_eq!(regex_pattern(r"\bup\b"), r"(?-u:\b)up(?-u:\b)");
        assert_eq!(regex_pattern(r"\Bx"), r"(?-u:\B)x");
        // Barre oblique inverse échappée : rien à convertir.
        assert_eq!(regex_pattern(r"\\b"), r"\\b");
        assert_eq!(regex_pattern(r"\d+\."), r"\d+\.");
        assert_eq!(regex_pattern("x\\"), "x\\");
    }

    #[test]
    fn uppercase_escapes_keep_the_rule_case_insensitive() {
        assert!(!has_uppercase(r"\d+\S\W"));
        assert!(has_uppercase(r"\dGi"));
        assert_eq!(cased("up"), "(?i:up)");
        assert_eq!(cased("Gi"), "(?-i:Gi)");
    }

    #[test]
    fn bad_patterns_are_refused() {
        assert_eq!(check(""), Err(PatternError::Empty));
        assert_eq!(check(&"a".repeat(501)), Err(PatternError::TooLong));
        assert!(matches!(check("(abc"), Err(PatternError::Invalid(_))));
        assert!(matches!(check(r"\bup"), Err(PatternError::Invalid(_))));
        // Correspondances vides ignorées par alacritty : acceptées, sans effet.
        assert_eq!(check("x*"), Ok(()));
        assert_eq!(check(&regex_pattern(r"\bup\b")), Ok(()));
        assert_eq!(check(r"\d+\.\d+"), Ok(()));
    }
}
