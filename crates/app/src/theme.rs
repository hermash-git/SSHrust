//! Jetons de design de SSHRUST.
//!
//! Toutes les couleurs, tailles, rayons et espacements de l'interface viennent d'ici.
//! Ils sont regroupés dans une structure (et non en constantes éparpillées) pour pouvoir
//! échanger la palette entière au passage au thème clair. Aucune couleur en dur ailleurs.

use iced::Color;
use sshrust_terminal::{Palette, Rgb};

/// Couleur depuis une valeur hexadécimale `0xRRGGBB`.
const fn hex(rgb: u32) -> Color {
    Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Ensemble complet des jetons d'un thème.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub colors: Colors,
    pub ansi: AnsiPalette,
    pub text: TextSizes,
    pub radius: Radii,
    pub spacing: Spacing,
    pub layout: Layout,
}

/// Couleurs de l'interface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colors {
    pub background: Color,
    pub surface: Color,
    pub surface_2: Color,
    pub border: Color,
    pub border_strong: Color,
    pub sidebar: Color,
    pub terminal: Color,
    pub modal_nav: Color,

    pub text: Color,
    pub text_muted: Color,
    pub text_subtle: Color,

    pub primary: Color,
    pub primary_tint: Color,
    pub on_primary: Color,
    pub accent: Color,
    pub accent_tint: Color,
    pub success: Color,
    pub warning: Color,
    pub warning_tint: Color,
    pub error: Color,
    pub error_tint: Color,
    pub violet: Color,
    pub violet_tint: Color,
}

/// Palette du terminal : premier plan, fond et les 16 couleurs ANSI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnsiPalette {
    pub foreground: Color,
    pub background: Color,
    /// Ordre ANSI : noir, rouge, vert, jaune, bleu, magenta, cyan, blanc.
    pub normal: [Color; 8],
    /// Même ordre, variantes vives.
    pub bright: [Color; 8],
}

/// Tailles de texte, en pixels logiques.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSizes {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub base: f32,
    pub lg: f32,
    pub xl: f32,
    pub h4: f32,
    pub h3: f32,
    pub h2: f32,
    pub h1: f32,
}

/// Rayons d'arrondi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

/// Grille d'espacement (unité de 8 px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing {
    pub unit: f32,
}

/// Dimensions fixes de la coque (multiples de la grille de 8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub sidebar_width: f32,
    pub tab_bar_height: f32,
    pub status_bar_height: f32,
    /// Marge intérieure autour de la grille du terminal.
    pub terminal_padding: f32,
}

impl Spacing {
    /// `n` unités de grille (`n = 0.5` donne 4 px).
    pub fn x(&self, n: f32) -> f32 {
        self.unit * n
    }
}

impl Theme {
    /// Thème sombre (par défaut).
    pub fn dark() -> Self {
        let colors = Colors {
            background: hex(0x0B0F17),
            surface: hex(0x131A28),
            surface_2: hex(0x1A2336),
            border: hex(0x222D42),
            border_strong: hex(0x2A3750),
            sidebar: hex(0x0E1420),
            terminal: hex(0x070A10),
            modal_nav: hex(0x0F1522),

            text: hex(0xE8ECF4),
            text_muted: hex(0x8F9BB3),
            text_subtle: hex(0x5D6B85),

            primary: hex(0x2DD4BF),
            primary_tint: hex(0x12332F),
            on_primary: hex(0x06201D),
            accent: hex(0x38BDF8),
            accent_tint: hex(0x12333F),
            success: hex(0x34D399),
            warning: hex(0xFBBF24),
            warning_tint: hex(0x3A2F12),
            error: hex(0xF87171),
            error_tint: hex(0x3A1A20),
            violet: hex(0xA78BFA),
            violet_tint: hex(0x271F45),
        };

        // Palette ANSI provisoire, à valider visuellement à l'étape 2.
        let normal = [
            colors.surface_2,
            colors.error,
            colors.success,
            colors.warning,
            colors.accent,
            colors.violet,
            colors.primary,
            colors.text_muted,
        ];
        let mut bright = normal;
        bright[0] = colors.text_subtle;
        bright[7] = colors.text;

        Self {
            colors,
            ansi: AnsiPalette {
                foreground: colors.text,
                background: colors.terminal,
                normal,
                bright,
            },
            text: TextSizes {
                xs: 11.0,
                sm: 12.0,
                md: 13.0,
                base: 14.0,
                lg: 15.0,
                xl: 16.0,
                h4: 18.0,
                h3: 20.0,
                h2: 24.0,
                h1: 28.0,
            },
            radius: Radii {
                sm: 8.0,
                md: 10.0,
                lg: 14.0,
                xl: 18.0,
            },
            spacing: Spacing { unit: 8.0 },
            layout: Layout {
                sidebar_width: 248.0,
                tab_bar_height: 40.0,
                status_bar_height: 32.0,
                terminal_padding: 8.0,
            },
        }
    }
}

impl Theme {
    /// Thème iced équivalent, pour les widgets dont on ne fixe pas le style
    /// (barres de défilement, sélection de texte…).
    pub fn iced_theme(&self) -> iced::Theme {
        let c = &self.colors;
        iced::Theme::custom(
            "SSHRUST",
            iced::theme::Palette {
                background: c.background,
                text: c.text,
                primary: c.primary,
                success: c.success,
                warning: c.warning,
                danger: c.error,
            },
        )
    }

    /// Palette transmise au moteur de terminal (qui n'a aucune couleur en dur).
    pub fn terminal_palette(&self) -> Palette {
        let rgb = |c: Color| {
            let [r, g, b, _] = c.into_rgba8();
            Rgb::new(r, g, b)
        };
        let mut ansi = [Rgb::default(); 16];
        for (i, c) in self.ansi.normal.iter().chain(&self.ansi.bright).enumerate() {
            ansi[i] = rgb(*c);
        }
        Palette {
            foreground: rgb(self.ansi.foreground),
            background: rgb(self.ansi.background),
            cursor: rgb(self.colors.primary),
            selection: rgb(self.colors.primary_tint),
            ansi,
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_decodes_channels() {
        assert_eq!(hex(0x0B0F17), Color::from_rgb8(0x0B, 0x0F, 0x17));
        assert_eq!(hex(0xFFFFFF), Color::WHITE);
    }

    #[test]
    fn dark_ansi_palette_follows_tokens() {
        let t = Theme::dark();
        assert_eq!(t.ansi.background, t.colors.terminal);
        assert_eq!(t.ansi.normal[1], t.colors.error);
        assert_eq!(t.ansi.bright[0], hex(0x5D6B85));
        assert_eq!(t.ansi.bright[7], hex(0xE8ECF4));
        assert_eq!(t.ansi.bright[1..7], t.ansi.normal[1..7]);
    }

    #[test]
    fn terminal_palette_matches_tokens() {
        let p = Theme::dark().terminal_palette();
        assert_eq!(p.background, Rgb::new(0x07, 0x0A, 0x10));
        assert_eq!(p.foreground, Rgb::new(0xE8, 0xEC, 0xF4));
        assert_eq!(p.ansi[1], Rgb::new(0xF8, 0x71, 0x71));
        assert_eq!(p.ansi[8], Rgb::new(0x5D, 0x6B, 0x85));
    }

    #[test]
    fn spacing_uses_8px_grid() {
        assert_eq!(Theme::dark().spacing.x(2.0), 16.0);
    }
}
