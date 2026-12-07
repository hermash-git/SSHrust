//! SSH, sessions, known_hosts, SFTP. Aucune dépendance à l'interface.

mod error;
pub mod hosts;
mod session;
mod shell;

pub use error::{Error, Result};
pub use hosts::{Host, HostAuth, HostStore, StoreError};
pub use session::{Auth, KEEPALIVE_INTERVAL, KEEPALIVE_MAX, Session, Target};
pub use shell::{Shell, ShellEvent};
pub use zeroize::Zeroizing;
