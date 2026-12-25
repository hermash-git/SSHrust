//! Moteur des plugins SSHRUST (étape 27a), sans aucune dépendance à l'interface.
//!
//! - [`manifest`] : `plugin.toml` lu et vérifié (noms réservés, sections, permissions).
//! - [`runtime`] : module WebAssembly sans import, exécuté par `wasmi` avec des limites de
//!   mémoire et de calcul.
//! - [`approvals`] : accords de l'utilisateur, liés à l'empreinte du `.wasm`.
//! - [`storage`] : petites données propres à chaque plugin (permission `storage`).
//! - [`discovery`] : plugins installés dans `<données>/sshrust/plugins/<id>/`.
//! - [`worker`] : un fil par plugin, qui vérifie et exécute ses demandes.
//! - [`package`] : plugins publiés dans les releases GitHub (signatures, installation,
//!   version précédente).

pub mod approvals;
pub mod discovery;
mod files;
pub mod manifest;
pub mod official;
pub mod package;
pub mod runtime;
pub mod storage;
#[cfg(feature = "test-signing")]
pub mod test_sign;
pub mod worker;

pub use approvals::{Approval, Approvals, Installed, Status};
pub use discovery::{FindError, Found, scan};
pub use manifest::{Manifest, ManifestError, SectionDisplay};
pub use runtime::{LoadError, Plugin, RunError};
pub use sshrust_plugin_api as api;
pub use storage::{Storage, StorageError};
pub use worker::{Output, Refusal, SharedHosts, Start, Stop, Worker};
