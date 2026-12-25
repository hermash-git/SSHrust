//! Manifeste d'un plugin (`plugin.toml`) et ses règles.

use serde::{Deserialize, Serialize};
use sshrust_plugin_api::{Permission, SUPPORTED_APIS};

/// Sections de la barre latérale par plugin, au plus.
pub const MAX_SECTIONS: usize = 2;
/// Longueur maximale d'un titre de section ou d'un nom de plugin (caractères).
pub const MAX_TITLE: usize = 32;

/// Noms qu'aucun plugin ne peut prendre (pages et mots de SSHRUST, en français et en
/// anglais), comparés sans casse ni accents : un plugin ne doit pas se faire passer pour une
/// partie de SSHRUST.
pub const RESERVED: &[&str] = &[
    "sshrust",
    "terminal",
    "hotes",
    "hosts",
    "fichiers sftp",
    "sftp",
    "sftp files",
    "tunnels",
    "snippets",
    "trousseau",
    "keychain",
    "reglages",
    "settings",
    "coffre",
    "vault",
    "securite",
    "security",
    "mises a jour",
    "updates",
    "plugins",
    "mot de passe",
    "password",
    "mots de passe",
    "passwords",
];

/// Texte traduit : français et anglais (le français est requis, l'anglais sinon le reprend).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Localized {
    pub fr: String,
    #[serde(default)]
    pub en: Option<String>,
}

impl Localized {
    /// Texte dans la langue `lang` (`fr`, `en`).
    pub fn get(&self, lang: &str) -> &str {
        match (lang, &self.en) {
            ("en", Some(en)) => en,
            _ => &self.fr,
        }
    }

    fn all(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.fr.as_str()).chain(self.en.as_deref())
    }
}

/// Façon d’afficher une section : toute la page, ou une fenêtre surgissante au-dessus de
/// l’écran en cours. Choix de l’auteur par défaut ; l’utilisateur peut le changer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionDisplay {
    #[default]
    Page,
    Popup,
}

/// Section ajoutée à la barre latérale.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub id: String,
    pub title: Localized,
    /// `display = "page"` (par défaut) ou `"popup"`.
    #[serde(default)]
    pub display: SectionDisplay,
}

/// Manifeste lu et vérifié.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: Localized,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    #[serde(default, rename = "section")]
    pub sections: Vec<Section>,
    /// Clé publique minisign de l’auteur (base64), obligatoire pour une installation depuis
    /// GitHub : retenue à la première installation, elle doit signer toutes les mises à jour.
    #[serde(default)]
    pub public_key: Option<String>,
}

/// Manifeste refusé.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("unreadable manifest: {0}")]
    Syntax(String),
    #[error("invalid plugin id {0:?} (3 to 40 characters: a-z, 0-9, -)")]
    Id(String),
    #[error("invalid version {0:?} (expected x.y.z)")]
    Version(String),
    #[error("plugin API {found:?} is not supported (this SSHRUST supports {supported:?})")]
    Api { found: String, supported: String },
    #[error("invalid name {0:?} (1 to 32 characters)")]
    Name(String),
    #[error("{0:?} is a name reserved for SSHRUST")]
    Reserved(String),
    #[error("too many sections ({0}, at most 2)")]
    TooManySections(usize),
    #[error("invalid section id {0:?} (1 to 40 characters: a-z, 0-9, -; unique)")]
    SectionId(String),
    #[error("the same permission is asked twice: {0}")]
    DuplicatePermission(&'static str),
    #[error("invalid public key {0:?} (expected a minisign public key)")]
    PublicKey(String),
}

/// Minuscules sans accents ni espaces superflus (comparaison des noms réservés).
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        out.push(match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            'ÿ' => 'y',
            'ñ' => 'n',
            '_' | '-' | '.' => ' ',
            c => c,
        });
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_reserved(text: &str) -> bool {
    let folded = fold(text);
    RESERVED.contains(&folded.as_str())
}

/// `a-z`, `0-9`, `-`, sans tiret au bord.
pub(crate) fn is_slug(text: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !text.starts_with('-')
        && !text.ends_with('-')
}

fn is_title(text: &str) -> bool {
    let n = text.trim().chars().count();
    (1..=MAX_TITLE).contains(&n) && !text.chars().any(char::is_control)
}

impl Manifest {
    /// Lit et vérifie un `plugin.toml`.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let manifest: Manifest =
            toml::from_str(text).map_err(|e| ManifestError::Syntax(e.message().to_owned()))?;
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), ManifestError> {
        if !is_slug(&self.id, 3, 40) {
            return Err(ManifestError::Id(self.id.clone()));
        }
        let parts: Vec<&str> = self.version.split('.').collect();
        if parts.len() != 3
            || parts
                .iter()
                .any(|p| p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(ManifestError::Version(self.version.clone()));
        }
        if !SUPPORTED_APIS.contains(&self.api.as_str()) {
            return Err(ManifestError::Api {
                found: self.api.clone(),
                supported: SUPPORTED_APIS.join(", "),
            });
        }
        if !is_title(&self.name) {
            return Err(ManifestError::Name(self.name.clone()));
        }
        if is_reserved(&self.name) {
            return Err(ManifestError::Reserved(self.name.clone()));
        }
        for (i, permission) in self.permissions.iter().enumerate() {
            if self.permissions[..i].contains(permission) {
                return Err(ManifestError::DuplicatePermission(permission.name()));
            }
        }
        if let Some(key) = &self.public_key
            && minisign_verify::PublicKey::from_base64(key).is_err()
        {
            return Err(ManifestError::PublicKey(key.clone()));
        }
        if self.sections.len() > MAX_SECTIONS {
            return Err(ManifestError::TooManySections(self.sections.len()));
        }
        for (i, section) in self.sections.iter().enumerate() {
            if !is_slug(&section.id, 1, 40) || self.sections[..i].iter().any(|s| s.id == section.id)
            {
                return Err(ManifestError::SectionId(section.id.clone()));
            }
            for title in section.title.all() {
                if !is_title(title) {
                    return Err(ManifestError::Name(title.to_owned()));
                }
                if is_reserved(title) {
                    return Err(ManifestError::Reserved(title.to_owned()));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = r#"
id = "hello"
name = "Bonjour"
version = "0.1.0"
api = "0.1"
author = "Exemple"
description = { fr = "Plugin d'exemple", en = "Example plugin" }
permissions = ["hosts.read", "storage"]

[[section]]
id = "main"
title = { fr = "Bonjour", en = "Hello" }
"#;

    fn with(change: &str, by: &str) -> Result<Manifest, ManifestError> {
        assert!(HELLO.contains(change), "{change}");
        Manifest::parse(&HELLO.replace(change, by))
    }

    #[test]
    fn a_good_manifest_is_read() {
        let m = Manifest::parse(HELLO).unwrap();
        assert_eq!(m.permissions, [Permission::HostsRead, Permission::Storage]);
        assert_eq!(m.sections[0].title.get("en"), "Hello");
        assert_eq!(m.sections[0].title.get("fr"), "Bonjour");
        assert_eq!(m.description.get("de"), "Plugin d'exemple");
    }

    #[test]
    fn a_section_is_a_page_unless_it_asks_for_a_popup() {
        let page = Manifest::parse(HELLO).unwrap();
        assert_eq!(page.sections[0].display, SectionDisplay::Page);
        let by = "title = { fr = \"Bonjour\" }\ndisplay = \"popup\"";
        let popup = with("title = { fr = \"Bonjour\", en = \"Hello\" }", by).unwrap();
        assert_eq!(popup.sections[0].display, SectionDisplay::Popup);
        let window = by.replace("popup", "window");
        assert!(with("title = { fr = \"Bonjour\", en = \"Hello\" }", &window).is_err());
    }

    #[test]
    fn bad_manifests_are_refused_with_the_reason() {
        assert!(matches!(
            with(
                r#"permissions = ["hosts.read", "storage"]"#,
                r#"permissions = ["secrets.read"]"#
            ),
            Err(ManifestError::Syntax(_))
        ));
        assert!(matches!(
            with(r#"api = "0.1""#, r#"api = "0.6""#),
            Err(ManifestError::Api { .. })
        ));
        assert!(with(r#"api = "0.1""#, r#"api = "0.2""#).is_ok());
        assert!(with(r#"api = "0.1""#, r#"api = "0.3""#).is_ok());
        assert!(with(r#"api = "0.1""#, r#"api = "0.4""#).is_ok());
        assert!(with(r#"api = "0.1""#, r#"api = "0.5""#).is_ok());
        assert!(matches!(
            with(r#"id = "hello""#, r#"id = "Hello World""#),
            Err(ManifestError::Id(_))
        ));
        assert!(matches!(
            with(r#"version = "0.1.0""#, r#"version = "1.0""#),
            Err(ManifestError::Version(_))
        ));
        assert!(matches!(
            with(
                r#"permissions = ["hosts.read", "storage"]"#,
                r#"permissions = ["storage", "storage"]"#
            ),
            Err(ManifestError::DuplicatePermission("storage"))
        ));
        assert!(matches!(
            with(
                "author = \"Exemple\"",
                "author = \"Exemple\"\nnetwork = true"
            ),
            Err(ManifestError::Syntax(_))
        ));
        let three = format!(
            "{HELLO}\n[[section]]\nid = \"b\"\ntitle = {{ fr = \"B\" }}\n\n[[section]]\nid = \"c\"\ntitle = {{ fr = \"C\" }}\n"
        );
        assert_eq!(
            Manifest::parse(&three),
            Err(ManifestError::TooManySections(3))
        );
        let twice = format!("{HELLO}\n[[section]]\nid = \"main\"\ntitle = {{ fr = \"Autre\" }}\n");
        assert_eq!(
            Manifest::parse(&twice),
            Err(ManifestError::SectionId("main".into()))
        );
    }

    #[test]
    fn sshrust_names_are_reserved_whatever_the_case_or_accents() {
        for name in [
            "Trousseau",
            "KEYCHAIN",
            "Réglages",
            "  hôtes ",
            "Mises à jour",
            "Vault",
            "SSHRUST",
        ] {
            let result = with(
                r#"title = { fr = "Bonjour", en = "Hello" }"#,
                &format!("title = {{ fr = \"{name}\" }}"),
            );
            assert_eq!(result, Err(ManifestError::Reserved(name.into())), "{name}");
        }
        // En anglais aussi, et pour le nom du plugin.
        assert!(matches!(
            with(r#"en = "Hello""#, r#"en = "Settings""#),
            Err(ManifestError::Reserved(_))
        ));
        assert!(matches!(
            with(r#"name = "Bonjour""#, r#"name = "Coffre""#),
            Err(ManifestError::Reserved(_))
        ));
        // Un nom qui ne fait que contenir un mot réservé reste permis.
        assert!(with(r#"name = "Bonjour""#, r#"name = "Docker Terminal Tools""#).is_ok());
    }

    #[test]
    fn titles_are_short_and_printable() {
        assert!(matches!(
            with(
                r#"fr = "Bonjour", en"#,
                &format!("fr = \"{}\", en", "x".repeat(33))
            ),
            Err(ManifestError::Name(_))
        ));
        assert!(matches!(
            with(r#"fr = "Bonjour", en"#, r#"fr = "Bon\njour", en"#),
            Err(ManifestError::Name(_))
        ));
    }
}
