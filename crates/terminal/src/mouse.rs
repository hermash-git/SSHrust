//! Rapports souris vers l'application distante (conventions xterm).
//!
//! Module pur et testé. Une application (vim `:set mouse=a`, tmux `mouse on`, htop) demande
//! la souris par DECSET 1000 (clics), 1002 (clics + glisser) ou 1003 (tout mouvement), et
//! choisit le format : 1006 (SGR, sans limite de taille), 1005 (UTF-8) ou X10 par défaut.

use iced::keyboard::Modifiers;

/// Mouvements que l'application veut recevoir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseTracking {
    /// Aucun rapport : la souris sert à la sélection locale.
    #[default]
    Off,
    /// DECSET 1000 : appuis et relâchements.
    Click,
    /// DECSET 1002 : idem, plus les déplacements bouton enfoncé.
    Drag,
    /// DECSET 1003 : idem, plus tous les déplacements.
    Motion,
}

/// Format des rapports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseEncoding {
    /// `ESC [ M b x y`, octets décalés de 32 : coordonnées limitées à 223.
    #[default]
    X10,
    /// Comme X10, mais coordonnées en UTF-8 (jusqu'à 2015).
    Utf8,
    /// DECSET 1006 : `ESC [ < b ; x ; y M` (appui) ou `m` (relâchement), sans limite.
    Sgr,
}

/// Souris demandée par l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseProtocol {
    pub tracking: MouseTracking,
    pub encoding: MouseEncoding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// Interaction à rapporter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press(MouseButton),
    Release(MouseButton),
    /// Déplacement, avec le bouton tenu s'il y en a un.
    Motion(Option<MouseButton>),
    WheelUp,
    WheelDown,
}

const ESC: u8 = 0x1b;

/// Octets du rapport pour `action` sur la cellule (`col`, `row`) (base 0), ou `None` si
/// l'application ne l'a pas demandé (ou si X10 ne peut pas coder la position).
pub fn encode_mouse(
    action: MouseAction,
    col: usize,
    row: usize,
    mods: Modifiers,
    protocol: MouseProtocol,
) -> Option<Vec<u8>> {
    let tracking = protocol.tracking;
    match action {
        MouseAction::Motion(_) if tracking == MouseTracking::Click => return None,
        MouseAction::Motion(None) if tracking != MouseTracking::Motion => return None,
        _ if tracking == MouseTracking::Off => return None,
        _ => {}
    }
    let button = |b: MouseButton| match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let base: u32 = match action {
        MouseAction::Press(b) | MouseAction::Release(b) => button(b),
        // Déplacement : +32 ; sans bouton, le code « aucun bouton » vaut 3.
        MouseAction::Motion(held) => 32 + held.map_or(3, button),
        MouseAction::WheelUp => 64,
        MouseAction::WheelDown => 65,
    };
    let modifiers = (if mods.shift() { 4 } else { 0 })
        + (if mods.alt() { 8 } else { 0 })
        + (if mods.control() { 16 } else { 0 });
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    let release = matches!(action, MouseAction::Release(_));

    if protocol.encoding == MouseEncoding::Sgr {
        // SGR garde le vrai bouton au relâchement et le signale par `m`.
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{};{x};{y}{end}", base + modifiers).into_bytes());
    }
    // X10 / UTF-8 : un relâchement ne dit pas quel bouton (code 3).
    let code = if release { 3 } else { base } + modifiers;
    let mut out = vec![ESC, b'[', b'M', (32 + code) as u8];
    for v in [x, y] {
        let value = 32 + v;
        match protocol.encoding {
            MouseEncoding::X10 if value <= 255 => out.push(value as u8),
            MouseEncoding::Utf8 if value <= 2047 => {
                let c = char::from_u32(value)?;
                let mut buf = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SGR_DRAG: MouseProtocol = MouseProtocol {
        tracking: MouseTracking::Drag,
        encoding: MouseEncoding::Sgr,
    };
    const X10_CLICK: MouseProtocol = MouseProtocol {
        tracking: MouseTracking::Click,
        encoding: MouseEncoding::X10,
    };
    const NONE: Modifiers = Modifiers::empty();

    fn enc(action: MouseAction, col: usize, row: usize, p: MouseProtocol) -> Option<Vec<u8>> {
        encode_mouse(action, col, row, NONE, p)
    }

    #[test]
    fn nothing_without_tracking() {
        let off = MouseProtocol::default();
        assert_eq!(enc(MouseAction::Press(MouseButton::Left), 0, 0, off), None);
        assert_eq!(enc(MouseAction::WheelUp, 0, 0, off), None);
    }

    #[test]
    fn sgr_press_release_and_drag() {
        let press = enc(MouseAction::Press(MouseButton::Left), 4, 9, SGR_DRAG);
        assert_eq!(press.as_deref(), Some(&b"\x1b[<0;5;10M"[..]));
        let release = enc(MouseAction::Release(MouseButton::Right), 0, 0, SGR_DRAG);
        assert_eq!(release.as_deref(), Some(&b"\x1b[<2;1;1m"[..]));
        let drag = enc(MouseAction::Motion(Some(MouseButton::Left)), 1, 2, SGR_DRAG);
        assert_eq!(drag.as_deref(), Some(&b"\x1b[<32;2;3M"[..]));
        // Coordonnées au-delà de 223 : aucun problème en SGR.
        let far = enc(MouseAction::Press(MouseButton::Middle), 299, 0, SGR_DRAG);
        assert_eq!(far.as_deref(), Some(&b"\x1b[<1;300;1M"[..]));
    }

    #[test]
    fn wheel_and_modifiers() {
        let up = enc(MouseAction::WheelUp, 0, 0, SGR_DRAG);
        assert_eq!(up.as_deref(), Some(&b"\x1b[<64;1;1M"[..]));
        let down = encode_mouse(
            MouseAction::WheelDown,
            0,
            0,
            Modifiers::CTRL | Modifiers::ALT,
            SGR_DRAG,
        );
        assert_eq!(down.as_deref(), Some(&b"\x1b[<89;1;1M"[..]), "65 + 8 + 16");
    }

    #[test]
    fn motion_filtered_by_tracking_level() {
        let held = MouseAction::Motion(Some(MouseButton::Left));
        let free = MouseAction::Motion(None);
        assert_eq!(enc(held, 0, 0, X10_CLICK), None, "1000 : pas de mouvement");
        assert_eq!(
            enc(free, 0, 0, SGR_DRAG),
            None,
            "1002 : mouvement bouton tenu seulement"
        );
        let all = MouseProtocol {
            tracking: MouseTracking::Motion,
            encoding: MouseEncoding::Sgr,
        };
        assert_eq!(enc(free, 0, 0, all).as_deref(), Some(&b"\x1b[<35;1;1M"[..]));
    }

    #[test]
    fn x10_bytes_and_limits() {
        let press = enc(MouseAction::Press(MouseButton::Left), 0, 0, X10_CLICK);
        assert_eq!(press, Some(vec![ESC, b'[', b'M', 32, 33, 33]));
        // Relâchement X10 : bouton inconnu (3).
        let release = enc(MouseAction::Release(MouseButton::Left), 2, 3, X10_CLICK);
        assert_eq!(release, Some(vec![ESC, b'[', b'M', 35, 35, 36]));
        // 223 colonnes au plus en X10 : au-delà, rien plutôt qu'un octet faux.
        assert!(enc(MouseAction::Press(MouseButton::Left), 222, 0, X10_CLICK).is_some());
        assert_eq!(
            enc(MouseAction::Press(MouseButton::Left), 223, 0, X10_CLICK),
            None
        );
    }

    #[test]
    fn utf8_extends_coordinates() {
        let p = MouseProtocol {
            tracking: MouseTracking::Click,
            encoding: MouseEncoding::Utf8,
        };
        // Colonne 300 → valeur 332 → U+014C, deux octets UTF-8.
        let bytes = enc(MouseAction::Press(MouseButton::Left), 299, 0, p).unwrap();
        assert_eq!(&bytes[..4], &[ESC, b'[', b'M', 32]);
        assert_eq!(&bytes[4..6], "\u{14C}".as_bytes());
        assert_eq!(bytes[6], 33);
    }
}
