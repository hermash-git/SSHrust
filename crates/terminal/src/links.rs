//! Liens cliquables : liens explicites (OSC 8) et adresses repérées dans le texte.
//!
//! SÉCURITÉ : le texte affiché vient du serveur. Seuls `http://`, `https://` et `mailto:` sont
//! ouvrables ([`is_openable`]) : un `file://`, un chemin ou un autre schéma pourrait faire
//! lancer un fichier local par l'ouvreur du système.

use alacritty_terminal::index::{Boundary, Direction, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{RegexIter, RegexSearch};

/// Longueur maximale d'un lien ouvrable (au-delà : ignoré).
pub const MAX_LINK_LEN: usize = 2048;

/// Adresses repérées dans le texte (la recherche d'alacritty ignore la casse ici : aucune
/// majuscule dans l'expression).
pub(crate) const URL_REGEX: &str = r#"(https?://|mailto:)[^\s<>"'`{}|\\^]+"#;

/// Vrai si le lien peut être ouvert dans le navigateur : schéma `http`, `https` ou `mailto`,
/// au plus [`MAX_LINK_LEN`] octets, sans espace ni caractère de contrôle.
pub fn is_openable(uri: &str) -> bool {
    let lower = uri.get(..8).unwrap_or(uri).to_ascii_lowercase();
    let scheme_ok = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:");
    let rest_len = if lower.starts_with("mailto:") {
        "mailto:".len()
    } else {
        lower.find("//").map_or(0, |i| i + 2)
    };
    scheme_ok
        && uri.len() > rest_len
        && uri.len() <= MAX_LINK_LEN
        && !uri.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Retire la ponctuation qui suit souvent une adresse dans une phrase (`.`, `,`, `)` non
/// ouverte…). Renvoie le nombre de caractères retirés.
pub(crate) fn trim_url(url: &str) -> (&str, usize) {
    let mut out = url;
    while let Some(last) = out.chars().last() {
        let unbalanced = |open: char, close: char| {
            last == close && out.matches(open).count() < out.matches(close).count()
        };
        if ".,;:!?".contains(last) || unbalanced('(', ')') || unbalanced('[', ']') {
            out = &out[..out.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    let removed = url[out.len()..].chars().count();
    (out, removed)
}

/// Lien sous `point` : d'abord un lien OSC 8, sinon une adresse du texte. Renvoie l'adresse
/// et les cellules de début et de fin (coordonnées de la grille).
pub(crate) fn link_at<T>(
    term: &Term<T>,
    regex: &mut RegexSearch,
    point: Point,
) -> Option<(String, Point, Point)> {
    let grid = term.grid();
    if let Some(link) = grid[point].hyperlink() {
        let same = |p: Point| grid[p].hyperlink().is_some_and(|h| h.id() == link.id());
        let (mut start, mut end) = (point, point);
        for _ in 0..MAX_LINK_LEN {
            let prev = start.sub(term, Boundary::Grid, 1);
            if prev == start || !same(prev) {
                break;
            }
            start = prev;
        }
        for _ in 0..MAX_LINK_LEN {
            let next = end.add(term, Boundary::Grid, 1);
            if next == end || !same(next) {
                break;
            }
            end = next;
        }
        return Some((link.uri().to_owned(), start, end));
    }

    // Adresse dans la ligne logique (lignes repliées comprises).
    let first = term.line_search_left(point);
    let last = term.line_search_right(point);
    let found = RegexIter::new(first, last, Direction::Right, term, regex)
        .find(|m| *m.start() <= point && point <= *m.end())?;
    let text = term.bounds_to_string(*found.start(), *found.end());
    let (url, removed) = trim_url(&text);
    let end = found.end().sub(term, Boundary::Grid, removed);
    (point <= end).then(|| (url.to_owned(), *found.start(), end))
}

/// Construit l'expression des adresses (une fois par moteur).
pub(crate) fn url_regex() -> Option<RegexSearch> {
    RegexSearch::new(URL_REGEX).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(is_openable("https://example.org/a?b=c#d"));
        assert!(is_openable("HTTP://example.org"));
        assert!(is_openable("mailto:test@example.org"));
        for bad in [
            "file:///etc/passwd",
            "/usr/bin/xterm",
            "javascript:alert(1)",
            "ssh://host",
            "https://",
            "https://a b",
            "https://a\u{7}b",
            "smb://partage/fichier.exe",
        ] {
            assert!(!is_openable(bad), "{bad}");
        }
        let long = format!("https://example.org/{}", "a".repeat(MAX_LINK_LEN));
        assert!(!is_openable(&long));
    }

    #[test]
    fn trailing_punctuation_is_trimmed() {
        assert_eq!(trim_url("https://a.org."), ("https://a.org", 1));
        assert_eq!(trim_url("https://a.org/x)."), ("https://a.org/x", 2));
        // Parenthèses équilibrées : gardées (adresses de Wikipédia).
        assert_eq!(
            trim_url("https://w.org/Rust_(langage)"),
            ("https://w.org/Rust_(langage)", 0)
        );
    }
}
