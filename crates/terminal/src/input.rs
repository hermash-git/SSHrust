//! Encodage clavier vers les octets attendus par le shell (conventions xterm).
//!
//! Module pur : aucune entrée/sortie, entièrement testé. Le copier/coller (Ctrl+Maj+C/V)
//! doit être intercepté par l'application AVANT l'appel à [`encode_key`].

use iced::keyboard::key::Named;
use iced::keyboard::{Key, Location, Modifiers};

/// Modes du terminal distant qui changent l'encodage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputMode {
    /// DECCKM (mode curseur applicatif), activé par vim, tmux, less…
    pub app_cursor: bool,
    /// Écran alternatif (vim, less, htop…) : la molette y envoie des flèches.
    pub alt_screen: bool,
    /// Collage encadré par `ESC [ 200 ~` … `ESC [ 201 ~`.
    pub bracketed_paste: bool,
    /// Souris demandée par l'application (vim, tmux, htop…).
    pub mouse: crate::mouse::MouseProtocol,
}

const ESC: u8 = 0x1b;

/// Choisit la touche à passer à [`encode_key`] pour un événement iced.
///
/// iced fournit `key` SANS modificateurs ; or sous Linux, Verr Num en est un : le « 1 » du pavé
/// numérique y arrive comme `End`, le « 8 » comme `ArrowUp`… Pour le pavé, on prend donc
/// `modified_key`, qui reflète l'état de Verr Num (chiffre si actif, navigation sinon).
pub fn key_for_terminal<'a>(key: &'a Key, modified_key: &'a Key, location: Location) -> &'a Key {
    if location == Location::Numpad {
        modified_key
    } else {
        key
    }
}

/// Encode une touche. `text` est le texte produit par l'événement iced (disposition, Maj et
/// AltGr déjà appliqués) ; `key` sert aux touches nommées et aux Ctrl+touche.
/// Renvoie `None` si la touche ne doit rien envoyer.
pub fn encode_key(
    key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    mode: InputMode,
) -> Option<Vec<u8>> {
    // Les touches Logo/Commande sont réservées au système et à l'application.
    if modifiers.logo() {
        return None;
    }
    match key {
        Key::Named(named) => encode_named(*named, modifiers, text, mode),
        Key::Character(c) => encode_character(c, modifiers, text),
        Key::Unidentified => text
            .filter(|t| is_printable(t))
            .map(|t| t.as_bytes().to_vec()),
    }
}

fn is_printable(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// Paramètre de modificateurs xterm : 1 + Maj + 2·Alt + 4·Ctrl (1 = aucun).
fn modifier_param(m: Modifiers) -> u8 {
    1 + u8::from(m.shift()) + 2 * u8::from(m.alt()) + 4 * u8::from(m.control())
}

fn with_alt(m: Modifiers, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if m.alt() {
        out.push(ESC);
    }
    out.extend_from_slice(bytes);
    out
}

/// `ESC [ x` / `ESC O x` sans modificateur, `ESC [ 1 ; m x` avec.
fn letter_key(final_byte: u8, m: Modifiers, ss3: bool) -> Vec<u8> {
    match modifier_param(m) {
        1 if ss3 => vec![ESC, b'O', final_byte],
        1 => vec![ESC, b'[', final_byte],
        param => format!("\x1b[1;{param}{}", final_byte as char).into_bytes(),
    }
}

/// `ESC [ n ~`, ou `ESC [ n ; m ~` avec modificateurs.
fn tilde_key(n: u8, m: Modifiers) -> Vec<u8> {
    match modifier_param(m) {
        1 => format!("\x1b[{n}~").into_bytes(),
        param => format!("\x1b[{n};{param}~").into_bytes(),
    }
}

fn encode_named(
    named: Named,
    m: Modifiers,
    text: Option<&str>,
    mode: InputMode,
) -> Option<Vec<u8>> {
    let bytes = match named {
        Named::Enter => with_alt(m, b"\r"),
        Named::Tab if m.shift() => b"\x1b[Z".to_vec(),
        Named::Tab => with_alt(m, b"\t"),
        Named::Backspace if m.control() => with_alt(m, &[0x08]),
        Named::Backspace => with_alt(m, &[0x7f]),
        Named::Escape => vec![ESC],
        Named::Space if m.control() => with_alt(m, &[0x00]),
        Named::Space => with_alt(
            m,
            text.filter(|t| is_printable(t)).unwrap_or(" ").as_bytes(),
        ),
        Named::ArrowUp => letter_key(b'A', m, mode.app_cursor),
        Named::ArrowDown => letter_key(b'B', m, mode.app_cursor),
        Named::ArrowRight => letter_key(b'C', m, mode.app_cursor),
        Named::ArrowLeft => letter_key(b'D', m, mode.app_cursor),
        Named::Home => letter_key(b'H', m, mode.app_cursor),
        Named::End => letter_key(b'F', m, mode.app_cursor),
        Named::Insert => tilde_key(2, m),
        Named::Delete => tilde_key(3, m),
        Named::PageUp => tilde_key(5, m),
        Named::PageDown => tilde_key(6, m),
        Named::F1 => letter_key(b'P', m, true),
        Named::F2 => letter_key(b'Q', m, true),
        Named::F3 => letter_key(b'R', m, true),
        Named::F4 => letter_key(b'S', m, true),
        Named::F5 => tilde_key(15, m),
        Named::F6 => tilde_key(17, m),
        Named::F7 => tilde_key(18, m),
        Named::F8 => tilde_key(19, m),
        Named::F9 => tilde_key(20, m),
        Named::F10 => tilde_key(21, m),
        Named::F11 => tilde_key(23, m),
        Named::F12 => tilde_key(24, m),
        // Modificateurs seuls, touches multimédia… : rien à envoyer, sauf un texte éventuel.
        _ => {
            return text
                .filter(|t| is_printable(t))
                .map(|t| t.as_bytes().to_vec());
        }
    };
    Some(bytes)
}

fn encode_character(key: &str, m: Modifiers, text: Option<&str>) -> Option<Vec<u8>> {
    let printable = text.filter(|t| is_printable(t));

    // AltGr arrive comme Ctrl+Alt sur Windows : si la touche produit un texte imprimable
    // (`@`, `\` sur AZERTY), c'est un caractère à saisir, pas un raccourci.
    if m.control()
        && m.alt()
        && let Some(t) = printable
    {
        return Some(t.as_bytes().to_vec());
    }

    if m.control() {
        let c = key.chars().next()?;
        return control_byte(c).map(|b| with_alt(m, &[b]));
    }

    let t = printable?;
    Some(with_alt(m, t.as_bytes()))
}

/// Prépare un texte collé pour le shell.
///
/// - les fins de ligne deviennent `\r` (ce qu'envoie la touche Entrée) ;
/// - tous les caractères de contrôle sont retirés, sauf tabulation et retour chariot :
///   `ESC` disparaît, donc une séquence `ESC [ 201 ~` injectée ne peut plus clore le collage
///   encadré, et les contrôles C1 (dont `0x9B`, un CSI sur 8 bits) sont retirés aussi ;
/// - en mode « bracketed paste », le texte est encadré par `ESC [ 200 ~` … `ESC [ 201 ~`
///   pour que le shell ne l'exécute pas ligne par ligne.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    let clean: String = normalized
        .chars()
        .filter(|&c| c == '\t' || c == '\r' || !c.is_control())
        .collect();
    let mut out = Vec::with_capacity(clean.len() + 12);
    if bracketed {
        out.extend_from_slice(b"\x1b[200~");
    }
    out.extend_from_slice(clean.as_bytes());
    if bracketed {
        out.extend_from_slice(b"\x1b[201~");
    }
    out
}

/// Octets d'un snippet envoyé comme s'il était tapé : fins de ligne en `\r` (chaque ligne
/// s'exécute), contrôles retirés comme pour un collage (jamais d'`ESC`), sans encadrement
/// `bracketed paste` ; `run` ajoute Entrée à la fin si la commande n'en a pas déjà une.
pub fn encode_snippet(command: &str, run: bool) -> Vec<u8> {
    let mut out = encode_paste(command, false);
    if run && out.last() != Some(&b'\r') {
        out.push(b'\r');
    }
    out
}

/// Caractère de contrôle produit par Ctrl+touche (convention xterm).
fn control_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@' | ' ' | '2' => 0x00,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '7' | '-' => 0x1f,
        '?' | '8' => 0x7f,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_are_typed_without_control_sequences() {
        assert_eq!(encode_snippet("df -h", true), b"df -h\r");
        assert_eq!(encode_snippet("df -h", false), b"df -h");
        assert_eq!(encode_snippet("cd /\nls\n", true), b"cd /\rls\r");
        assert_eq!(encode_snippet("a\x1b[31mb\x07", true), b"a[31mb\r");
        assert_eq!(encode_snippet("", true), b"\r");
    }

    const NONE: Modifiers = Modifiers::empty();
    const NORMAL: InputMode = InputMode {
        app_cursor: false,
        alt_screen: false,
        bracketed_paste: false,
        mouse: crate::mouse::MouseProtocol {
            tracking: crate::mouse::MouseTracking::Off,
            encoding: crate::mouse::MouseEncoding::X10,
        },
    };
    const APP: InputMode = InputMode {
        app_cursor: true,
        alt_screen: false,
        bracketed_paste: false,
        mouse: crate::mouse::MouseProtocol {
            tracking: crate::mouse::MouseTracking::Off,
            encoding: crate::mouse::MouseEncoding::X10,
        },
    };

    fn named(n: Named, m: Modifiers, mode: InputMode) -> Vec<u8> {
        encode_key(&Key::Named(n), m, None, mode).unwrap()
    }

    fn character(key: &str, m: Modifiers, text: Option<&str>) -> Option<Vec<u8>> {
        encode_key(&Key::Character(key.into()), m, text, NORMAL)
    }

    #[test]
    fn printable_text_uses_event_text() {
        assert_eq!(character("a", NONE, Some("a")).unwrap(), b"a");
        // Maj appliquée par la disposition : le texte fait foi.
        assert_eq!(character("a", Modifiers::SHIFT, Some("A")).unwrap(), b"A");
        assert_eq!(character("e", NONE, Some("é")).unwrap(), "é".as_bytes());
    }

    #[test]
    fn ctrl_letters_give_control_chars() {
        assert_eq!(character("c", Modifiers::CTRL, None).unwrap(), [0x03]);
        assert_eq!(
            character("a", Modifiers::CTRL, Some("\u{1}")).unwrap(),
            [0x01]
        );
        assert_eq!(character("[", Modifiers::CTRL, None).unwrap(), [0x1b]);
        assert_eq!(
            character("d", Modifiers::CTRL | Modifiers::SHIFT, None).unwrap(),
            [0x04]
        );
        assert_eq!(character("é", Modifiers::CTRL, None), None);
    }

    #[test]
    fn alt_prefixes_escape() {
        assert_eq!(character("b", Modifiers::ALT, Some("b")).unwrap(), b"\x1bb");
        assert_eq!(
            character("c", Modifiers::CTRL | Modifiers::ALT, None).unwrap(),
            b"\x1b\x03"
        );
        assert_eq!(named(Named::Backspace, Modifiers::ALT, NORMAL), b"\x1b\x7f");
    }

    #[test]
    fn altgr_as_ctrl_alt_types_the_character() {
        let altgr = Modifiers::CTRL | Modifiers::ALT;
        assert_eq!(character("à", altgr, Some("@")).unwrap(), b"@");
        assert_eq!(character("8", altgr, Some("\\")).unwrap(), b"\\");
    }

    #[test]
    fn logo_sends_nothing() {
        assert_eq!(character("c", Modifiers::LOGO, Some("c")), None);
        assert_eq!(
            encode_key(&Key::Named(Named::Enter), Modifiers::LOGO, None, NORMAL),
            None
        );
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        assert_eq!(named(Named::ArrowUp, NONE, NORMAL), b"\x1b[A");
        assert_eq!(named(Named::ArrowUp, NONE, APP), b"\x1bOA");
        assert_eq!(named(Named::ArrowLeft, NONE, APP), b"\x1bOD");
        assert_eq!(named(Named::Home, NONE, NORMAL), b"\x1b[H");
        assert_eq!(named(Named::End, NONE, APP), b"\x1bOF");
    }

    #[test]
    fn modified_arrows_use_csi_1_m() {
        assert_eq!(named(Named::ArrowRight, Modifiers::CTRL, APP), b"\x1b[1;5C");
        assert_eq!(
            named(Named::ArrowUp, Modifiers::SHIFT, NORMAL),
            b"\x1b[1;2A"
        );
        let all = Modifiers::SHIFT | Modifiers::ALT | Modifiers::CTRL;
        assert_eq!(named(Named::ArrowDown, all, NORMAL), b"\x1b[1;8B");
    }

    #[test]
    fn editing_and_function_keys() {
        assert_eq!(named(Named::Insert, NONE, NORMAL), b"\x1b[2~");
        assert_eq!(named(Named::Delete, NONE, NORMAL), b"\x1b[3~");
        assert_eq!(named(Named::PageUp, NONE, NORMAL), b"\x1b[5~");
        assert_eq!(
            named(Named::PageDown, Modifiers::SHIFT, NORMAL),
            b"\x1b[6;2~"
        );
        assert_eq!(named(Named::F1, NONE, NORMAL), b"\x1bOP");
        assert_eq!(named(Named::F4, NONE, NORMAL), b"\x1bOS");
        assert_eq!(named(Named::F2, Modifiers::CTRL, NORMAL), b"\x1b[1;5Q");
        let f5_to_f12 = [
            (Named::F5, 15),
            (Named::F6, 17),
            (Named::F7, 18),
            (Named::F8, 19),
            (Named::F9, 20),
            (Named::F10, 21),
            (Named::F11, 23),
            (Named::F12, 24),
        ];
        for (key, n) in f5_to_f12 {
            assert_eq!(named(key, NONE, NORMAL), format!("\x1b[{n}~").into_bytes());
        }
    }

    #[test]
    fn control_keys() {
        assert_eq!(named(Named::Enter, NONE, NORMAL), b"\r");
        assert_eq!(named(Named::Tab, NONE, NORMAL), b"\t");
        assert_eq!(named(Named::Tab, Modifiers::SHIFT, NORMAL), b"\x1b[Z");
        assert_eq!(named(Named::Backspace, NONE, NORMAL), [0x7f]);
        assert_eq!(named(Named::Backspace, Modifiers::CTRL, NORMAL), [0x08]);
        assert_eq!(named(Named::Escape, NONE, NORMAL), [0x1b]);
        assert_eq!(named(Named::Space, NONE, NORMAL), b" ");
        assert_eq!(named(Named::Space, Modifiers::CTRL, NORMAL), [0x00]);
    }

    #[test]
    fn lone_modifiers_send_nothing() {
        for key in [Named::Shift, Named::Control, Named::Alt, Named::Super] {
            assert_eq!(encode_key(&Key::Named(key), NONE, None, NORMAL), None);
        }
    }

    #[test]
    fn paste_normalizes_newlines() {
        assert_eq!(encode_paste("a\nb\r\nc\rd", false), b"a\rb\rc\rd");
    }

    #[test]
    fn paste_is_bracketed_when_requested() {
        assert_eq!(encode_paste("ls\n", true), b"\x1b[200~ls\r\x1b[201~");
        assert_eq!(encode_paste("ls", false), b"ls");
    }

    #[test]
    fn paste_strips_injected_end_marker_and_controls() {
        let evil = "echo ok\x1b[201~\nrm -rf ~\x03\x07\u{9b}2J\ttab\x7f";
        let out = encode_paste(evil, true);
        assert_eq!(out, b"\x1b[200~echo ok[201~\rrm -rf ~2J\ttab\x1b[201~");
        // Un seul marqueur de fin : celui que nous ajoutons.
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.matches("\x1b").count(), 2);
    }

    #[test]
    fn paste_keeps_unicode() {
        assert_eq!(
            encode_paste("héllo 日本", true),
            "\x1b[200~héllo 日本\x1b[201~".as_bytes()
        );
    }

    #[test]
    fn numpad_follows_num_lock() {
        let end = Key::Named(Named::End);
        let one = Key::Character("1".into());
        // Verr Num actif : `key` sans modificateurs vaut End, `modified_key` vaut « 1 ».
        let key = key_for_terminal(&end, &one, Location::Numpad);
        assert_eq!(encode_key(key, NONE, Some("1"), NORMAL).unwrap(), b"1");
        // Verr Num inactif : les deux valent End, la touche navigue.
        let key = key_for_terminal(&end, &end, Location::Numpad);
        assert_eq!(encode_key(key, NONE, None, NORMAL).unwrap(), b"\x1b[F");
        // Opérateurs et Entrée du pavé.
        let plus = Key::Character("+".into());
        let key = key_for_terminal(&plus, &plus, Location::Numpad);
        assert_eq!(encode_key(key, NONE, Some("+"), NORMAL).unwrap(), b"+");
        let enter = Key::Named(Named::Enter);
        let key = key_for_terminal(&enter, &enter, Location::Numpad);
        assert_eq!(encode_key(key, NONE, None, NORMAL).unwrap(), b"\r");
    }

    #[test]
    fn standard_keys_ignore_modified_key() {
        // Hors pavé, `key` (sans Maj) reste la référence pour les Ctrl+touche.
        let c = Key::Character("c".into());
        let upper = Key::Character("C".into());
        assert_eq!(key_for_terminal(&c, &upper, Location::Standard), &c);
    }
}
