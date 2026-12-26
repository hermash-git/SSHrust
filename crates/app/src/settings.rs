//! Réglages de l'application (`settings.toml`) : langue, thème, police du terminal, verrouillage.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sshrust_core::HighlightRule;

use crate::highlights::Preset;

/// Taille de police du terminal autorisée.
pub const FONT_SIZES: std::ops::RangeInclusive<u16> = 10..=24;
/// Délais de verrouillage proposés (minutes ; 0 = jamais).
pub const AUTO_LOCK_CHOICES: [u32; 5] = [5, 15, 30, 60, 0];
/// Police embarquée, toujours disponible.
pub const DEFAULT_FONT: &str = "JetBrains Mono";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
}

/// Langue de l'interface (« système » = celle du système d'exploitation, lue au démarrage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LanguageChoice {
    #[default]
    System,
    Fr,
    En,
}

impl LanguageChoice {
    pub fn resolve(self) -> crate::i18n::Lang {
        match self {
            Self::System => crate::i18n::Lang::system(),
            Self::Fr => crate::i18n::Lang::Fr,
            Self::En => crate::i18n::Lang::En,
        }
    }
}

/// Forme du curseur du terminal (les programmes distants peuvent la changer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CursorChoice {
    #[default]
    Block,
    Beam,
    Underline,
}

impl CursorChoice {
    pub fn shape(self) -> sshrust_terminal::CursorShape {
        match self {
            Self::Block => sshrust_terminal::CursorShape::Block,
            Self::Beam => sshrust_terminal::CursorShape::Beam,
            Self::Underline => sshrust_terminal::CursorShape::Underline,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: LanguageChoice,
    pub theme: ThemeChoice,
    /// Famille de la police du terminal.
    pub terminal_font: String,
    pub terminal_font_size: u16,
    pub cursor: CursorChoice,
    /// Verrouillage automatique après N minutes d'inactivité (0 = jamais).
    pub auto_lock_minutes: u32,
    /// Rechercher une nouvelle version au démarrage (au plus une fois par jour).
    pub check_updates: bool,
    /// Dernière recherche de mise à jour (secondes Unix).
    pub last_update_check: u64,
    /// Dernière vérification des plugins : liste officielle et mises à jour (secondes Unix).
    pub last_plugin_check: u64,
    /// Préréglages de surlignage activés (aucun par défaut : beaucoup d'utilisateurs ne
    /// gèrent pas d'équipements réseau).
    pub highlight_presets: Vec<Preset>,
    /// Barre de boutons sous le terminal (masquable : Ctrl+Maj+B).
    pub show_button_bar: bool,
    /// Proposer un mot de passe enregistré quand une invite apparaît (rien ne part sans geste).
    pub password_prompts: bool,
    /// Shell du terminal local (étape 30) : programme puis arguments ; vide = celui du
    /// système (`$SHELL` en shell de connexion, PowerShell sous Windows).
    pub local_shell: String,
    /// Journaliser toutes les sessions terminal (sinon : seulement les hôtes qui le demandent).
    pub log_all: bool,
    /// Dossier des journaux (absent = `Documents/SSHRUST/logs`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_dir: Option<PathBuf>,
    /// Modèle de nom (`{host}`, `{user}`, `{date}`, `{time}`).
    pub log_name: String,
    /// Horodatage au début de chaque ligne.
    pub log_timestamps: bool,
    /// Taille d’un fichier avant de passer au suivant (Mo, une des `SIZE_CHOICES_MB`).
    pub log_max_mb: u32,
    /// Hôtes supprimés trousseau fermé : leur secret est oublié au prochain déverrouillage
    /// (des identifiants, jamais un secret).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secrets_to_forget: Vec<u64>,
    /// Affichage choisi par l’utilisateur pour une section de plugin (`"<plugin>/<section>"`),
    /// s’il diffère de celui que demande le plugin.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub plugin_display: std::collections::BTreeMap<String, sshrust_plugin::SectionDisplay>,
    /// Règles de surlignage globales (`[[highlight]]`), après celles de l'hôte.
    #[serde(rename = "highlight")]
    pub highlights: Vec<HighlightRule>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: LanguageChoice::System,
            theme: ThemeChoice::Dark,
            terminal_font: DEFAULT_FONT.into(),
            // 13 pt, comme le design (les réglages déjà enregistrés sont conservés).
            terminal_font_size: 13,
            cursor: CursorChoice::Block,
            auto_lock_minutes: 15,
            check_updates: true,
            last_update_check: 0,
            last_plugin_check: 0,
            show_button_bar: true,
            password_prompts: true,
            local_shell: String::new(),
            log_all: false,
            log_dir: None,
            log_name: crate::session_log::DEFAULT_TEMPLATE.into(),
            log_timestamps: false,
            log_max_mb: crate::session_log::DEFAULT_SIZE_MB,
            highlight_presets: Vec::new(),
            secrets_to_forget: Vec::new(),
            plugin_display: std::collections::BTreeMap::new(),
            highlights: Vec::new(),
        }
    }
}

impl Settings {
    /// Lit les réglages ; fichier absent ou illisible = valeurs par défaut (jamais d'échec
    /// au démarrage pour un simple réglage). Les valeurs hors bornes sont ramenées dedans.
    pub fn load(path: &Path) -> Self {
        let settings: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        settings.sanitized()
    }

    fn sanitized(mut self) -> Self {
        self.terminal_font_size = self
            .terminal_font_size
            .clamp(*FONT_SIZES.start(), *FONT_SIZES.end());
        if !AUTO_LOCK_CHOICES.contains(&self.auto_lock_minutes) {
            self.auto_lock_minutes = Self::default().auto_lock_minutes;
        }
        let mut presets = Vec::new();
        for preset in self.highlight_presets {
            if !presets.contains(&preset) {
                presets.push(preset);
            }
        }
        self.highlight_presets = presets;
        self.highlights.truncate(crate::highlights::MAX_RULES);
        if !crate::session_log::SIZE_CHOICES_MB.contains(&self.log_max_mb) {
            self.log_max_mb = crate::session_log::DEFAULT_SIZE_MB;
        }
        if self.log_name.trim().is_empty() {
            self.log_name = crate::session_log::DEFAULT_TEMPLATE.into();
        }
        if self.terminal_font.trim().is_empty() {
            self.terminal_font = DEFAULT_FONT.into();
        }
        self
    }

    /// Écrit les réglages de façon atomique (temporaire puis renommage).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    }

    /// Délai de verrouillage automatique (`None` = jamais).
    pub fn auto_lock(&self) -> Option<Duration> {
        (self.auto_lock_minutes > 0)
            .then(|| Duration::from_secs(u64::from(self.auto_lock_minutes) * 60))
    }
}

/// Emplacement de `settings.toml` (à côté de `hosts.toml`, ou `SSHRUST_SETTINGS_FILE`).
pub fn settings_path(hosts_file: &Path) -> PathBuf {
    std::env::var_os("SSHRUST_SETTINGS_FILE")
        .map_or_else(|| hosts_file.with_file_name("settings.toml"), PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-settings-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.toml")
    }

    #[test]
    fn missing_or_corrupted_file_gives_defaults() {
        let path = temp_path();
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, "theme = [ pas du toml").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn round_trip_and_partial_files() {
        let path = temp_path();
        let settings = Settings {
            language: LanguageChoice::En,
            theme: ThemeChoice::Light,
            terminal_font: "Fira Code".into(),
            terminal_font_size: 16,
            cursor: CursorChoice::Beam,
            auto_lock_minutes: 0,
            check_updates: false,
            last_update_check: 1_765_600_000,
            last_plugin_check: 1_765_600_100,
            secrets_to_forget: vec![4_294_967_300],
            show_button_bar: false,
            password_prompts: false,
            local_shell: "/bin/zsh -l".into(),
            log_all: true,
            log_dir: Some(PathBuf::from("/tmp/journaux")),
            log_name: "{user}@{host}.log".into(),
            log_timestamps: true,
            log_max_mb: 100,
            highlight_presets: vec![Preset::Interface, Preset::Negative],
            plugin_display: [("hello/main".into(), sshrust_plugin::SectionDisplay::Popup)].into(),
            highlights: vec![HighlightRule {
                pattern: r"\bcore\d+".into(),
                regex: true,
                color: sshrust_core::HighlightColor::Magenta,
            }],
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("theme = \"light\"")
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("language = \"en\"")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[[highlight]]"), "{text}");
        assert!(
            text.contains("highlight_presets") && text.contains("\"interface\""),
            "{text}"
        );
        // Champs manquants : valeurs par défaut pour eux seulement.
        std::fs::write(&path, "theme = \"light\"\n").unwrap();
        let partial = Settings::load(&path);
        assert_eq!(partial.theme, ThemeChoice::Light);
        assert_eq!(partial.terminal_font_size, 13);
        // Fichier d'avant l'étape 17 : la langue suit le système.
        assert_eq!(partial.language, LanguageChoice::System);
        // Fichier d'avant l'étape 18 : aucun surlignage.
        assert!(partial.highlight_presets.is_empty() && partial.highlights.is_empty());
        // Fichier d'avant l'étape 19 : barre de boutons affichée.
        assert!(partial.show_button_bar);
        assert!(
            partial.password_prompts,
            "proposition active dans un ancien fichier"
        );
        // Fichier d'avant l'étape 20 : aucun journal.
        assert!(!partial.log_all && partial.log_dir.is_none());
        assert_eq!(partial.log_max_mb, 50);
        // Fichier d’avant l’étape 30 : shell du système.
        assert!(partial.local_shell.is_empty());
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let path = temp_path();
        std::fs::write(
            &path,
            "terminal_font_size = 99\nauto_lock_minutes = 7\nterminal_font = \"  \"\n",
        )
        .unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.terminal_font_size, 24);
        assert_eq!(s.auto_lock_minutes, 15);
        assert_eq!(s.terminal_font, DEFAULT_FONT);
        assert_eq!(s.auto_lock(), Some(Duration::from_secs(900)));
        assert_eq!(
            Settings {
                auto_lock_minutes: 0,
                ..s
            }
            .auto_lock(),
            None
        );
    }
}
