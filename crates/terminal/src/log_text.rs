//! Texte d'un journal de session (étape 20) : la sortie brute du serveur devient des lignes
//! de texte lisibles, sans aucune séquence ANSI.
//!
//! Décodage par `vte` (celui d'alacritty) : une séquence ou un caractère UTF-8 coupé entre
//! deux paquets est recollé. Une ligne n'est rendue qu'à son saut de ligne, après les
//! corrections faites sur elle (retour arrière, `\r`, effacement de fin de ligne, édition de
//! readline) : une barre de progression ne laisse que son dernier état. L'écran plein
//! (vim, htop, less : écran alternatif) n'est pas journalisé, une ligne de repère le signale.

use alacritty_terminal::vte::{Params, Parser, Perform};

/// Longueur maximale d'une ligne gardée en mémoire : au-delà, elle est rendue telle quelle
/// (une sortie sans saut de ligne ne fait pas grossir la mémoire sans fin).
pub const MAX_LINE_CHARS: usize = 16 * 1024;

/// Tabulations toutes les 8 colonnes, comme un terminal.
const TAB_WIDTH: usize = 8;

/// Transforme la sortie d'une session en lignes de texte (voir le module).
pub struct LogText {
    parser: Parser,
    lines: Lines,
}

impl LogText {
    /// `full_screen` : ligne écrite à la place d'une application plein écran.
    pub fn new(full_screen: impl Into<String>) -> Self {
        Self {
            parser: Parser::new(),
            lines: Lines {
                full_screen: full_screen.into(),
                ..Lines::default()
            },
        }
    }

    /// Ajoute des octets reçus ; renvoie les lignes terminées (sans saut de ligne).
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<String> {
        self.parser.advance(&mut self.lines, bytes);
        std::mem::take(&mut self.lines.done)
    }

    /// Ligne en cours, pas encore terminée (une invite qui attend la saisie, par exemple).
    pub fn current_line(&self) -> String {
        self.lines.line.iter().collect()
    }

    /// Fin de session : la ligne en cours (une invite, par exemple), si elle n'est pas vide.
    pub fn finish(&mut self) -> Option<String> {
        let line = self.lines.take_line();
        (!line.is_empty()).then_some(line)
    }
}

#[derive(Default)]
struct Lines {
    /// Ligne en cours et position d'écriture (en caractères).
    line: Vec<char>,
    cursor: usize,
    /// Écran alternatif actif : rien n'est gardé.
    alternate: bool,
    full_screen: String,
    done: Vec<String>,
}

impl Lines {
    fn take_line(&mut self) -> String {
        let text: String = self.line.drain(..).collect();
        self.cursor = 0;
        text.trim_end().to_owned()
    }

    fn end_line(&mut self) {
        let line = self.take_line();
        self.done.push(line);
    }

    fn put(&mut self, c: char) {
        if self.cursor >= MAX_LINE_CHARS {
            self.end_line();
        }
        if self.cursor < self.line.len() {
            self.line[self.cursor] = c;
        } else {
            self.line.resize(self.cursor, ' ');
            self.line.push(c);
        }
        self.cursor += 1;
    }

    fn set_alternate(&mut self, on: bool) {
        if on == self.alternate {
            return;
        }
        if on {
            // La ligne en cours (souvent rien : la commande a déjà son saut de ligne).
            let pending = self.take_line();
            if !pending.is_empty() {
                self.done.push(pending);
            }
            self.done.push(self.full_screen.clone());
        } else {
            self.line.clear();
            self.cursor = 0;
        }
        self.alternate = on;
    }
}

/// Premier paramètre d'une séquence CSI (0 si absent).
fn first(params: &Params) -> usize {
    params
        .iter()
        .next()
        .and_then(|p| p.first())
        .map_or(0, |&n| usize::from(n))
}

/// Nombre d'une séquence de déplacement (absent ou 0 = 1).
fn count(params: &Params) -> usize {
    first(params).max(1)
}

impl Perform for Lines {
    fn print(&mut self, c: char) {
        // Contrôles C1 écrits en UTF-8 (U+0080 à U+009F, dont U+009B = CSI) : jamais gardés.
        if !self.alternate && !c.is_control() {
            self.put(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        if self.alternate {
            return;
        }
        match byte {
            b'\n' => self.end_line(),
            b'\r' => self.cursor = 0,
            0x08 => self.cursor = self.cursor.saturating_sub(1),
            b'\t' => {
                let next = (self.cursor / TAB_WIDTH + 1) * TAB_WIDTH;
                while self.cursor < next {
                    self.put(' ');
                }
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: char) {
        if ignore {
            return;
        }
        // Écran alternatif : DECSET / DECRST 47, 1047, 1049.
        if intermediates == b"?" && matches!(action, 'h' | 'l') {
            let alternate = params
                .iter()
                .flatten()
                .any(|&n| matches!(n, 47 | 1047 | 1049));
            if alternate {
                self.set_alternate(action == 'h');
            }
            return;
        }
        if self.alternate || !intermediates.is_empty() {
            return;
        }
        let len = self.line.len();
        match action {
            // Effacer dans la ligne : fin, début, toute.
            'K' => match first(params) {
                0 => self.line.truncate(self.cursor),
                1 => {
                    for c in self.line.iter_mut().take(self.cursor + 1) {
                        *c = ' ';
                    }
                }
                _ => self.line.clear(),
            },
            'C' => self.cursor += count(params),
            'D' => self.cursor = self.cursor.saturating_sub(count(params)),
            'G' => self.cursor = count(params) - 1,
            // Supprimer / insérer des caractères (édition de ligne de readline).
            'P' => {
                if self.cursor < len {
                    let end = (self.cursor + count(params)).min(len);
                    self.line.drain(self.cursor..end);
                }
            }
            '@' => {
                if self.cursor < len {
                    let n = count(params).min(MAX_LINE_CHARS);
                    self.line
                        .splice(self.cursor..self.cursor, std::iter::repeat_n(' ', n));
                }
            }
            'X' => {
                for c in self.line.iter_mut().skip(self.cursor).take(count(params)) {
                    *c = ' ';
                }
            }
            _ => {}
        }
        self.cursor = self.cursor.min(MAX_LINE_CHARS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = "[plein écran]";

    fn text(chunks: &[&[u8]]) -> Vec<String> {
        let mut log = LogText::new(MARK);
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(log.feed(chunk));
        }
        out.extend(log.finish());
        out
    }

    #[test]
    fn colors_titles_and_links_disappear() {
        let lines = text(&[
            b"\x1b]0;user@host: ~\x07\x1b[1;32muser@host\x1b[0m:\x1b[1;34m~\x1b[0m$ ls\r\n",
            b"\x1b]8;;https://example.com\x1b\\lien\x1b]8;;\x1b\\ \x1b[38;2;1;2;3mrgb\x1b[m\r\n",
        ]);
        assert_eq!(lines, ["user@host:~$ ls", "lien rgb"]);
        assert!(lines.iter().all(|l| !l.contains('\x1b')));
        // CSI en C1 (UTF-8 C2 9B) : retiré, il ne pourra pas agir sur un terminal.
        let c1 = text(&["a\u{9b}31mb\n".as_bytes()]);
        assert!(c1[0].starts_with('a') && c1[0].ends_with('b'), "{c1:?}");
        assert!(!c1[0].chars().any(char::is_control), "{c1:?}");
    }

    #[test]
    fn sequences_and_utf8_cut_between_packets_are_rebuilt() {
        // « é » = C3 A9, coupé ; ESC [ 3 1 m coupé aussi.
        let lines = text(&[b"caf\xc3", b"\xa9 \x1b[3", b"1mrouge\x1b[0m\n"]);
        assert_eq!(lines, ["café rouge"]);
    }

    #[test]
    fn corrections_leave_only_the_final_line() {
        // Barre de progression réécrite avec \r, retour arrière, effacement de fin de ligne.
        let lines = text(&[
            b"10%\r50%\r100% fini\r\n",
            b"lsx\x08 \x08 -la\r\n",
            b"longue ligne\r\x1b[Kcourte\r\n",
            b"a\tb\n",
        ]);
        assert_eq!(lines, ["100% fini", "ls -la", "courte", "a       b"]);
    }

    #[test]
    fn readline_editing_is_followed() {
        // Saisie « echo bonjur », flèche gauche ×2, insertion de « o » (CSI @), puis
        // suppression d'un caractère (CSI P) après un déplacement.
        let lines = text(&[b"$ echo bonjur", b"\x1b[2D\x1b[1@o", b"\x1b[1C\x1b[1Pr\r\n"]);
        assert_eq!(lines, ["$ echo bonjour"]);
    }

    #[test]
    fn full_screen_applications_are_replaced_by_one_line() {
        let lines = text(&[
            b"$ vim notes\r\n\x1b[?1049h\x1b[H\x1b[2J~\r\n~ texte de vim\r\n",
            b"\x1b[?1049l$ echo fin\r\nfin\r\n$ ",
        ]);
        assert_eq!(lines, ["$ vim notes", MARK, "$ echo fin", "fin", "$"]);
    }

    #[test]
    fn an_endless_line_does_not_grow_without_limit() {
        let mut log = LogText::new(MARK);
        let lines = log.feed(&vec![b'x'; MAX_LINE_CHARS * 2 + 10]);
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.chars().count() == MAX_LINE_CHARS));
        assert_eq!(log.finish().unwrap().len(), 10);
        // Déplacements absurdes : bornés eux aussi.
        let lines = text(&[b"\x1b[65535C\x1b[65535@x\n"]);
        assert_eq!(lines.len(), 2);
    }
}
