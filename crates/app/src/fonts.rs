//! Polices embarquées : Inter (interface) et JetBrains Mono (terminal), licence OFL 1.1.

use iced::Font;
use sshrust_terminal::CellMetrics;

pub const MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
const MONO_BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");
const MONO_ITALIC: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf");
const MONO_BOLD_ITALIC: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-BoldItalic.ttf");
const UI_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const UI_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
const UI_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
const UI_BOLD: &[u8] = include_bytes!("../assets/fonts/Inter-Bold.ttf");

/// Police du terminal (les graisses et l'italique sont choisis par le widget).
pub const MONO: Font = Font::with_name("JetBrains Mono");
/// Police de l'interface.
pub const UI: Font = Font::with_name("Inter");

/// Toutes les polices à charger au démarrage (`application(..).font(..)`).
pub const ALL: [&[u8]; 8] = [
    MONO_REGULAR,
    MONO_BOLD,
    MONO_ITALIC,
    MONO_BOLD_ITALIC,
    UI_REGULAR,
    UI_MEDIUM,
    UI_SEMIBOLD,
    UI_BOLD,
];

/// Dimensions d'une cellule du terminal, mesurées sur JetBrains Mono.
pub fn terminal_metrics(font_size: f32) -> CellMetrics {
    CellMetrics::from_font(MONO_REGULAR, font_size).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noms de famille d'une police (ID 1 et typographique ID 16), tels que fontdb les voit.
    fn families(data: &[u8]) -> Vec<String> {
        let face = ttf_parser::Face::parse(data, 0).unwrap();
        face.names()
            .into_iter()
            .filter(|n| matches!(n.name_id, 1 | 16) && n.is_unicode())
            .filter_map(|n| n.to_string())
            .collect()
    }

    #[test]
    fn family_names_match_font_constants() {
        for data in &ALL[..4] {
            assert!(families(data).iter().any(|f| f == "JetBrains Mono"));
        }
        for data in &ALL[4..] {
            assert!(
                families(data).iter().any(|f| f == "Inter"),
                "{:?}",
                families(data)
            );
        }
    }

    #[test]
    fn jetbrains_mono_metrics() {
        let m = terminal_metrics(14.0);
        println!("{m:?}");
        assert!((m.width - 8.4).abs() < 1e-3, "{m:?}");
        assert!(m.height >= 17.0 && m.height <= 20.0, "{m:?}");
        // Toutes les graisses ont la même avance : pas de dérive entre gras et normal.
        for data in &ALL[..4] {
            assert_eq!(CellMetrics::from_font(data, 14.0).unwrap().width, m.width);
        }
    }
}
