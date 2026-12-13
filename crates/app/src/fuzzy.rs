//! Recherche approximative de la palette de commandes (module pur, sans dépendance).
//!
//! Chaque mot de la requête doit apparaître dans le texte comme une sous-séquence (lettres
//! dans l'ordre, pas forcément contiguës : « wb1 » trouve « web-01 »). La casse et les
//! accents sont ignorés. Le score favorise le texte trouvé tel quel, les débuts de mot et
//! les lettres contiguës.

/// Minuscules sans accents (lettres françaises et voisines), pour comparer « Hôtes » et
/// « hotes ».
pub fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'ç' => 'c',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ÿ' | 'ý' => 'y',
            'ñ' => 'n',
            other => other,
        })
        .collect()
}

/// Score de `query` dans `text` (plus grand = meilleur) ; `None` si un mot manque.
/// Une requête vide correspond à tout (score 0).
pub fn score(query: &str, text: &str) -> Option<u32> {
    let text: Vec<char> = fold(text).chars().collect();
    let mut total = 0;
    for word in fold(query).split_whitespace() {
        total += word_score(&word.chars().collect::<Vec<_>>(), &text)?;
    }
    Some(total)
}

/// Comme [`score`], mais chaque mot doit apparaître TEL QUEL (pour les textes secondaires,
/// où des lettres éparses donneraient trop de faux résultats).
pub fn score_exact(query: &str, text: &str) -> Option<u32> {
    let text: Vec<char> = fold(text).chars().collect();
    let mut total = 0;
    for word in fold(query).split_whitespace() {
        let word: Vec<char> = word.chars().collect();
        find(&text, &word)?;
        total += word_score(&word, &text)?;
    }
    Some(total)
}

fn is_word_start(text: &[char], i: usize) -> bool {
    i == 0 || !text[i - 1].is_alphanumeric()
}

fn word_score(word: &[char], text: &[char]) -> Option<u32> {
    // Texte trouvé tel quel : le meilleur cas (au début d'un mot, encore mieux).
    if let Some(at) = find(text, word) {
        let mut score = 100 + 10 * word.len() as u32;
        if is_word_start(text, at) {
            score += 50;
        }
        if at == 0 {
            score += 25;
        }
        return Some(score);
    }
    // Sinon, sous-séquence : chaque lettre après la précédente.
    let mut score = 0;
    let mut from = 0;
    let mut previous: Option<usize> = None;
    for &c in word {
        let at = from + text[from..].iter().position(|&t| t == c)?;
        score += 1;
        if is_word_start(text, at) {
            score += 8;
        }
        if previous.is_some_and(|p| p + 1 == at) {
            score += 5;
        }
        previous = Some(at);
        from = at + 1;
    }
    Some(score)
}

fn find(text: &[char], word: &[char]) -> Option<usize> {
    if word.is_empty() {
        return Some(0);
    }
    text.windows(word.len()).position(|w| w == word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_and_accents_are_ignored() {
        assert_eq!(fold("Hôtes ÉTÉ"), "hotes ete");
        assert!(score("hotes", "Hôtes").is_some());
        assert!(score("REGLAGES", "Réglages").is_some());
    }

    #[test]
    fn letters_may_be_spread_but_stay_in_order() {
        assert!(score("wb1", "web-01").is_some());
        assert!(score("1bw", "web-01").is_none());
        assert!(score("xyz", "web-01").is_none());
    }

    #[test]
    fn every_word_must_match() {
        assert!(score("sftp web", "Ouvrir le SFTP sur web-01").is_some());
        assert!(score("sftp base", "Ouvrir le SFTP sur web-01").is_none());
        assert_eq!(score("", "n'importe quoi"), Some(0));
        assert_eq!(score("   ", "n'importe quoi"), Some(0));
    }

    #[test]
    fn exact_score_needs_whole_words() {
        assert!(score_exact("prod", "deploy@prod-api").is_some());
        assert!(score_exact("page", "deploy@prod-api · groupe Production").is_none());
        assert!(score("page", "deploy@prod-api · groupe Production").is_some());
    }

    #[test]
    fn exact_text_and_word_starts_rank_first() {
        let exact = score("prod", "prod-api").unwrap();
        let inside = score("prod", "preprod").unwrap();
        let spread = score("prod", "p-r-o-d").unwrap();
        assert!(exact > inside, "{exact} > {inside}");
        assert!(inside > spread, "{inside} > {spread}");
        let start = score("api", "prod-api").unwrap();
        let middle = score("api", "rapide").unwrap();
        assert!(start > middle);
    }
}
