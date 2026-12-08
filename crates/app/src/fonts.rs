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

/// Icône de la fenêtre (générée par `cargo run -p sshrust-app --example icon`).
const ICON_PNG: &[u8] = include_bytes!("../assets/icons/64x64.png");

/// Icône de la fenêtre, décodée depuis le PNG embarqué (`None` si illisible).
pub fn window_icon() -> Option<iced::window::Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; decoder.output_buffer_size()?];
    let info = decoder.next_frame(&mut rgba).ok()?;
    rgba.truncate(info.buffer_size());
    iced::window::icon::from_rgba(rgba, info.width, info.height).ok()
}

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

/// Polices monospace installées sur le système (hors police embarquée), triées.
/// Lent (lecture de toutes les polices) : à appeler hors du fil de l'interface.
pub fn system_monospace_families() -> Vec<String> {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let mut families: Vec<String> = db
        .faces()
        .filter(|face| face.monospaced)
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        .filter(|name| name != crate::settings::DEFAULT_FONT)
        .collect();
    families.sort_by_key(|f| f.to_lowercase());
    families.dedup();
    families
}

/// Mesure une police (embarquée ou système) à une taille donnée ; `None` si elle est
/// introuvable ou illisible. Lent pour une police système : hors du fil de l'interface.
pub fn measure_family(family: &str, font_size: f32) -> Option<CellMetrics> {
    if family == crate::settings::DEFAULT_FONT {
        return Some(terminal_metrics(font_size));
    }
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    let id = db.query(&fontdb::Query {
        families: &[fontdb::Family::Name(family)],
        ..fontdb::Query::default()
    })?;
    // `query` peut retomber sur une autre famille : on vérifie le nom.
    let face = db.face(id)?;
    if !face.families.iter().any(|(name, _)| name == family) {
        return None;
    }
    db.with_face_data(id, |data, index| {
        CellMetrics::from_font_face(data, index, font_size)
    })
    .flatten()
}

/// `Font` pour une famille choisie à l'exécution. iced exige un nom `'static` : chaque nom
/// est conservé une seule fois dans une table (quelques octets par police choisie).
pub fn font_for(family: &str) -> Font {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    if family == crate::settings::DEFAULT_FONT {
        return MONO;
    }
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let name = *names
        .entry(family.to_owned())
        .or_insert_with(|| Box::leak(family.to_owned().into_boxed_str()));
    Font::with_name(name)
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
    fn embedded_font_is_always_measurable_and_unknown_fonts_are_not() {
        let m = measure_family(crate::settings::DEFAULT_FONT, 16.0).unwrap();
        assert!((m.width - 9.6).abs() < 1e-3, "{m:?}");
        assert!(measure_family("Police Qui N'Existe Pas 123", 14.0).is_none());
        assert_eq!(font_for(crate::settings::DEFAULT_FONT), MONO);
        assert_eq!(font_for("Fira Code"), font_for("Fira Code"));
    }

    #[test]
    fn window_icon_decodes() {
        assert!(window_icon().is_some());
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
