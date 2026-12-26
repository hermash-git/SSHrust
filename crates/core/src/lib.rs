//! SSH, sessions, known_hosts, SFTP. Aucune dépendance à l'interface.

pub mod docker;
pub mod docker_cli;
mod error;
pub mod hosts;
pub mod known_hosts;
pub mod local_shell;
pub mod serial;
mod session;
pub mod sftp;
mod shell;
pub mod stack_file;
pub mod telnet;
pub mod tunnel;

pub use error::{
    AgentProblem, AuthMethod, ChannelRequest, Error, Refusal, Result, SftpProblem, TunnelProblem,
};
pub use hosts::{
    Folder, HighlightColor, HighlightRule, Host, HostAuth, HostStore, ImportError, ImportReport,
    JumpError, LogonAction, MAX_ACTION_TIMEOUT, MAX_ACTIONS, MAX_BUTTONS, MAX_PASSWORDS, Protocol,
    SessionPassword, Snippet, StoreError, folder_ancestors, import_ssh_config, normalize_folder,
};
pub use known_hosts::{HostKeyStatus, KnownHosts};
pub use russh::keys::PublicKey;
pub use session::{
    Algorithms, Auth, CONNECT_TIMEOUT, ConnectOptions, HostKeyPolicy, KEEPALIVE_INTERVAL,
    KEEPALIVE_MAX, KEX_ORDER, Session, Target, is_post_quantum_kex, key_needs_passphrase,
    probe_fingerprint, probe_host_key,
};
pub use sftp::{
    BatchProgress, BatchSummary, CancelFlag, Entry, EntryKind, Plan, PlanFile, Progress, Sftp,
};
pub use shell::{CloseReason, LostReason, OUTPUT_BATCH, Shell, ShellEvent};
pub use tunnel::{ForwardError, Tunnel, TunnelKind, TunnelSpec, TunnelStats};
pub use zeroize::Zeroizing;
