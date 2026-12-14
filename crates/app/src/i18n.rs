//! Traductions de l'interface (format Fluent de Mozilla) : français et anglais.
//!
//! Les textes sont dans `crates/app/locales/<langue>.ftl`, embarqués dans le binaire. Le code
//! les demande avec `t!("clé")` ou `t!("clé", nom = valeur)`. Repli : langue choisie, puis
//! anglais, puis la clé elle-même (jamais de panique pour un texte manquant). Les tests de ce
//! module vérifient que chaque clé utilisée existe dans chaque langue, avec les mêmes variables.

use std::sync::LazyLock;

pub use fluent_bundle::FluentArgs;
use fluent_bundle::FluentResource;
use fluent_bundle::concurrent::FluentBundle;

/// Langue de l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Fr,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Fr, Lang::En];

    pub fn code(self) -> &'static str {
        match self {
            Self::Fr => "fr",
            Self::En => "en",
        }
    }

    /// Nom de la langue dans cette langue (affiché tel quel dans toutes les langues).
    pub fn native_name(self) -> &'static str {
        match self {
            Self::Fr => "Français",
            Self::En => "English",
        }
    }

    fn source(self) -> &'static str {
        match self {
            Self::Fr => include_str!("../locales/fr.ftl"),
            Self::En => include_str!("../locales/en.ftl"),
        }
    }

    /// Langue d'une étiquette de système (`fr-FR`, `fr_CA.UTF-8`, `en-US`…) : français si
    /// elle commence par `fr`, anglais sinon (langue de repli).
    pub fn from_locale(tag: &str) -> Self {
        let primary = tag.split(['-', '_', '.', '@']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("fr") {
            Self::Fr
        } else {
            Self::En
        }
    }

    /// Langue du système d'exploitation (anglais si elle est inconnue).
    pub fn system() -> Self {
        sys_locale::get_locale().map_or(Self::En, |tag| Self::from_locale(&tag))
    }
}

// Langue courante. Dans l'application, une seule valeur pour tous les fils (des tâches
// d'arrière-plan peuvent produire des messages). Dans les tests, une valeur PAR FIL : les
// tests tournent en parallèle et un test qui change de langue ne doit pas changer celle des
// autres (qui attendent du français, la valeur de départ).
#[cfg(not(test))]
mod current {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::Lang;

    static CURRENT: AtomicU8 = AtomicU8::new(0);

    pub fn get() -> Lang {
        match CURRENT.load(Ordering::Relaxed) {
            1 => Lang::En,
            _ => Lang::Fr,
        }
    }

    pub fn set(lang: Lang) {
        let value = match lang {
            Lang::Fr => 0,
            Lang::En => 1,
        };
        CURRENT.store(value, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod current {
    use std::cell::Cell;

    use super::Lang;

    thread_local! {
        static CURRENT: Cell<Lang> = const { Cell::new(Lang::Fr) };
    }

    pub fn get() -> Lang {
        CURRENT.with(Cell::get)
    }

    pub fn set(lang: Lang) {
        CURRENT.with(|c| c.set(lang));
    }
}

/// Langue actuellement affichée.
pub fn current() -> Lang {
    current::get()
}

/// Change la langue affichée (la vue suivante est dans la nouvelle langue).
pub fn set(lang: Lang) {
    current::set(lang);
}

type Bundle = FluentBundle<FluentResource>;

fn build(lang: Lang) -> Bundle {
    // Un fichier mal formé garde ses messages lisibles (les tests refusent toute erreur).
    let resource = FluentResource::try_new(lang.source().to_owned()).unwrap_or_else(|(r, _)| r);
    let id = lang.code().parse().unwrap_or_default();
    let mut bundle = Bundle::new_concurrent(vec![id]);
    // Sans cela, Fluent entoure chaque variable de caractères d'isolement Unicode
    // (U+2068 / U+2069), utiles pour les langues de droite à gauche, mais qu'iced dessinerait.
    bundle.set_use_isolating(false);
    // Une clé en double garde la première définition (refusée par les tests).
    let _ = bundle.add_resource(resource);
    bundle
}

static BUNDLES: LazyLock<[Bundle; 2]> = LazyLock::new(|| Lang::ALL.map(build));

fn bundle(lang: Lang) -> &'static Bundle {
    &BUNDLES[lang as usize]
}

/// Texte de la clé `key` dans la langue `lang` (repli : anglais, puis la clé).
pub fn tr_in(lang: Lang, key: &str, args: Option<&FluentArgs>) -> String {
    for lang in [lang, Lang::En] {
        let bundle = bundle(lang);
        if let Some(pattern) = bundle.get_message(key).and_then(|m| m.value()) {
            let mut errors = Vec::new();
            return bundle
                .format_pattern(pattern, args, &mut errors)
                .into_owned();
        }
    }
    key.to_owned()
}

/// Texte de la clé `key` dans la langue courante. Utiliser plutôt la macro `t!`.
pub fn tr(key: &str, args: Option<&FluentArgs>) -> String {
    tr_in(current(), key, args)
}

/// Nombre décimal écrit selon la langue (`8,4` en français, `8.4` en anglais).
pub fn decimal(value: f32, precision: usize) -> String {
    let text = format!("{value:.precision$}");
    match current() {
        Lang::Fr => text.replace('.', ","),
        Lang::En => text,
    }
}

/// Texte traduit : `t!("clé")`, ou `t!("clé", nom = valeur, …)` pour les variables `$nom`
/// du fichier `.ftl` (texte, ou nombre pour les pluriels).
#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::i18n::tr($key, None)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        let mut args = $crate::i18n::FluentArgs::new();
        $(args.set(stringify!($name), $value);)+
        $crate::i18n::tr($key, Some(&args))
    }};
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use super::*;

    /// Clés d'un fichier `.ftl` avec les variables utilisées par chacune (lecture simple :
    /// une clé commence une ligne, les lignes indentées la continuent).
    fn keys(source: &str) -> BTreeMap<String, BTreeSet<String>> {
        let mut keys: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut current = None;
        for line in source.lines() {
            let starts_entry = line.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
            if starts_entry {
                let (key, _) = line.split_once('=').expect("clé sans « = »");
                let key = key.trim().to_owned();
                assert!(!keys.contains_key(&key), "clé en double : {key}");
                keys.insert(key.clone(), BTreeSet::new());
                current = Some(key);
            } else if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            if let Some(key) = &current {
                let mut rest = line;
                while let Some(i) = rest.find('$') {
                    rest = &rest[i + 1..];
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    keys.get_mut(key).expect("clé connue").insert(name);
                }
            }
        }
        keys
    }

    /// Clés demandées par la macro `t!` dans le code de l'application (sauf ce fichier,
    /// dont la documentation et les tests contiennent des exemples).
    fn used_keys() -> BTreeSet<String> {
        fn visit(dir: &Path, found: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).expect("dossier des sources") {
                let path = entry.expect("entrée").path();
                if path.is_dir() {
                    visit(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs")
                {
                    let code = std::fs::read_to_string(&path).expect("source lisible");
                    let mut rest = code.as_str();
                    while let Some(i) = rest.find("t!(") {
                        let before = rest[..i].chars().next_back();
                        // rustfmt peut passer la clé à la ligne suivante.
                        rest = rest[i + 3..].trim_start();
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue; // `assert!(…`, `print!(…` : pas une traduction
                        }
                        let Some(key) = rest.strip_prefix('"') else {
                            continue;
                        };
                        rest = key;
                        let end = rest.find('"').expect("clé fermée");
                        found.insert(rest[..end].to_owned());
                    }
                }
            }
        }
        let mut found = BTreeSet::new();
        visit(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        found
    }

    #[test]
    fn files_parse_without_errors() {
        for lang in Lang::ALL {
            if let Err((_, errors)) = FluentResource::try_new(lang.source().to_owned()) {
                panic!("{}.ftl mal formé : {errors:?}", lang.code());
            }
        }
    }

    #[test]
    fn every_language_has_the_same_keys_and_variables() {
        let fr = keys(Lang::Fr.source());
        let en = keys(Lang::En.source());
        let only_fr: Vec<_> = fr.keys().filter(|k| !en.contains_key(*k)).collect();
        let only_en: Vec<_> = en.keys().filter(|k| !fr.contains_key(*k)).collect();
        assert!(only_fr.is_empty(), "absentes de en.ftl : {only_fr:?}");
        assert!(only_en.is_empty(), "absentes de fr.ftl : {only_en:?}");
        for (key, vars) in &fr {
            assert_eq!(vars, &en[key], "variables différentes pour {key}");
        }
    }

    #[test]
    fn every_key_used_in_the_code_exists_and_none_is_orphaned() {
        let defined = keys(Lang::Fr.source());
        let used = used_keys();
        let missing: Vec<_> = used.iter().filter(|k| !defined.contains_key(*k)).collect();
        assert!(
            missing.is_empty(),
            "clés utilisées mais absentes : {missing:?}"
        );
        // Une clé non utilisée par le code peut l'être par une autre clé (`{ key-shift }`).
        let sources = format!("{}{}", Lang::Fr.source(), Lang::En.source());
        let orphans: Vec<_> = defined
            .keys()
            .filter(|k| !used.contains(*k) && !sources.contains(&format!("{{ {k} }}")))
            .collect();
        assert!(orphans.is_empty(), "clés jamais utilisées : {orphans:?}");
    }

    #[test]
    fn plurals_variables_and_references_are_resolved() {
        let secrets = |lang, n: u32| {
            let mut args = FluentArgs::new();
            args.set("count", n);
            tr_in(lang, "vault-card-secrets", Some(&args))
        };
        assert_eq!(secrets(Lang::Fr, 0), "Aucun secret · Ctrl+Maj+L");
        assert_eq!(secrets(Lang::Fr, 1), "1 secret · Ctrl+Maj+L");
        assert_eq!(secrets(Lang::Fr, 3), "3 secrets · Ctrl+Maj+L");
        assert_eq!(secrets(Lang::En, 0), "No secrets · Ctrl+Shift+L");
        assert_eq!(secrets(Lang::En, 1), "1 secret · Ctrl+Shift+L");
        assert_eq!(secrets(Lang::En, 2), "2 secrets · Ctrl+Shift+L");
        // Aucun caractère d'isolement Unicode autour des variables.
        let mut args = FluentArgs::new();
        args.set("error", "disque plein");
        let text = tr_in(Lang::Fr, "settings-not-saved", Some(&args));
        assert_eq!(text, "Réglages non enregistrés : disque plein");
    }

    #[test]
    fn missing_keys_fall_back_to_the_key_and_the_macro_follows_the_language() {
        assert_eq!(tr_in(Lang::Fr, "cle-inexistante", None), "cle-inexistante");
        set(Lang::En);
        assert_eq!(crate::t!("page-hosts"), "Hosts");
        assert_eq!(crate::t!("settings-font-size", size = 13), "13 pt");
        assert_eq!(decimal(8.4, 1), "8.4");
        set(Lang::Fr);
        assert_eq!(crate::t!("page-hosts"), "Hôtes");
        assert_eq!(decimal(8.4, 1), "8,4");
    }

    #[test]
    fn system_locales_are_mapped() {
        for tag in ["fr", "fr-FR", "fr_CA.UTF-8", "FR-be"] {
            assert_eq!(Lang::from_locale(tag), Lang::Fr, "{tag}");
        }
        for tag in ["en-US", "de-DE", "C", "POSIX", "", "fra"] {
            assert_eq!(Lang::from_locale(tag), Lang::En, "{tag}");
        }
    }
}
