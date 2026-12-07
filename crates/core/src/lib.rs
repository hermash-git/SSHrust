//! SSH, sessions, known_hosts, SFTP. Aucune dépendance à l'interface.

mod error;
pub mod hosts;
mod session;
mod shell;

pub use error::{Error, Result};
pub use hosts::{Host, HostAuth, HostStore, ImportError, StoreError, import_ssh_config};
pub use session::{
    Auth, CONNECT_TIMEOUT, KEEPALIVE_INTERVAL, KEEPALIVE_MAX, Session, Target,
    key_needs_passphrase, probe_fingerprint,
};
pub use shell::{Shell, ShellEvent};
pub use zeroize::Zeroizing;
