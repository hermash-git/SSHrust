//! Écrire un plugin SSHRUST en Rust (API 0.1, INSTABLE).
//!
//! Un plugin implémente [`Plugin`] et se déclare avec [`plugin!`], qui écrit les exports
//! attendus par SSHRUST. Il se compile pour `wasm32-unknown-unknown` en `cdylib` :
//!
//! ```ignore
//! use sshrust_plugin_sdk::{Plugin, api::{Event, Response}};
//!
//! #[derive(Default)]
//! struct Hello;
//!
//! impl Plugin for Hello {
//!     fn handle(&mut self, event: Event) -> Response {
//!         Response::default()
//!     }
//! }
//!
//! sshrust_plugin_sdk::plugin!(Hello);
//! ```
//!
//! Le module ne peut rien importer : pas de fichiers, pas de réseau, pas d'horloge. Tout passe
//! par les [`api::Request`] que SSHRUST vérifie contre les permissions accordées.

pub use sshrust_plugin_api as api;

use std::sync::Mutex;

use api::{Event, Response};

/// Un plugin : reçoit un événement, renvoie la page à afficher et ses demandes.
pub trait Plugin: Default + Send + 'static {
    fn handle(&mut self, event: Event) -> Response;
}

/// Déclare le plugin : écrit les exports `sshrust_api`, `sshrust_alloc` et `sshrust_handle`.
#[macro_export]
macro_rules! plugin {
    ($plugin:ty) => {
        static __SSHRUST_PLUGIN: ::std::sync::Mutex<::core::option::Option<$plugin>> =
            ::std::sync::Mutex::new(::core::option::Option::None);

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn sshrust_api() -> i32 {
            $crate::api::API_NUMBER
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn sshrust_alloc(len: i32) -> i32 {
            $crate::__rt::alloc(len)
        }

        #[allow(unsafe_code)]
        #[unsafe(no_mangle)]
        pub extern "C" fn sshrust_handle(ptr: i32, len: i32) -> i64 {
            $crate::__rt::handle(&__SSHRUST_PLUGIN, ptr, len)
        }
    };
}

/// Mécanique des exports (utilisée par [`plugin!`]), SANS `unsafe` : SSHRUST écrit
/// l'événement dans le tampon `INPUT` réservé par `alloc`, la réponse reste dans `OUTPUT`
/// jusqu'à l'appel suivant.
#[doc(hidden)]
pub mod __rt {
    use super::*;

    static INPUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    static OUTPUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adresse dans la mémoire du module (32 bits sous WebAssembly).
    fn address(bytes: &[u8]) -> u32 {
        bytes.as_ptr() as usize as u32
    }

    pub fn alloc(len: i32) -> i32 {
        let mut input = lock(&INPUT);
        input.clear();
        input.resize(usize::try_from(len).unwrap_or(0), 0);
        address(&input) as i32
    }

    pub fn handle<P: Plugin>(state: &Mutex<Option<P>>, ptr: i32, len: i32) -> i64 {
        let event = {
            let input = lock(&INPUT);
            let len = usize::try_from(len).unwrap_or(0).min(input.len());
            // Un événement écrit ailleurs que dans le tampon réservé est ignoré.
            (address(&input) == ptr as u32)
                .then(|| serde_json::from_slice::<Event>(&input[..len]).ok())
                .flatten()
        };
        let response = match event {
            Some(event) => lock(state).get_or_insert_with(P::default).handle(event),
            None => Response::default(),
        };
        let mut output = lock(&OUTPUT);
        *output = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
        (u64::from(address(&output)) << 32 | output.len() as u64) as i64
    }
}

/// Petites aides pour écrire une page.
pub mod view {
    use crate::api::{ButtonStyle, TableRow, TextStyle, View};

    pub fn column(children: Vec<View>) -> View {
        View::Column { children }
    }

    pub fn row(children: Vec<View>) -> View {
        View::Row { children }
    }

    pub fn card(children: Vec<View>) -> View {
        View::Card { children }
    }

    pub fn text(text: impl Into<String>, style: TextStyle) -> View {
        View::Text {
            text: text.into(),
            style,
        }
    }

    pub fn title(text: impl Into<String>) -> View {
        self::text(text, TextStyle::Title)
    }

    pub fn muted(text: impl Into<String>) -> View {
        self::text(text, TextStyle::Muted)
    }

    pub fn button(id: impl Into<String>, label: impl Into<String>, style: ButtonStyle) -> View {
        View::Button {
            id: id.into(),
            label: label.into(),
            style,
            enabled: true,
        }
    }

    pub fn table(id: impl Into<String>, columns: &[&str], rows: Vec<TableRow>) -> View {
        View::Table {
            id: id.into(),
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
            rows,
        }
    }
}
