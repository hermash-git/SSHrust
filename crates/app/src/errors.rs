//! Traduction des erreurs du cœur et du coffre.
//!
//! Le cœur et le coffre ne fabriquent pas de phrases pour l'interface : leur `Display` est en
//! anglais, pour les traces. Ici, chaque variante devient un texte dans la langue choisie. Les
//! détails techniques venant du système, de russh, de age ou du serveur (texte d'une erreur
//! réseau, message SFTP du serveur…) restent tels quels.

use std::path::Path;

use sshrust_core::{
    AgentProblem, AuthMethod, ChannelRequest, CloseReason, Error, ForwardError, ImportError,
    JumpError, LostReason, Refusal, SftpProblem, StoreError, TunnelProblem,
};
use sshrust_vault::{MasterProblem, VaultError};

use crate::t;

fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// Erreur d'une session SSH (connexion, clé d'hôte, authentification, SFTP, tunnel…).
/// Port série : absent, occupé ou interdit (Linux : groupe `dialout`), avec le texte du système.
fn serial(port: &str, source: &sshrust_core::serial::PortError) -> String {
    use sshrust_core::serial::PortErrorKind as ErrorKind;
    let error = source.description.clone();
    match source.kind() {
        ErrorKind::Io(std::io::ErrorKind::NotFound) => t!("err-serial-missing", port = port),
        ErrorKind::NoDevice => t!("err-serial-busy", port = port, error = error),
        ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => {
            t!("err-serial-denied", port = port, error = error)
        }
        _ => t!("err-serial", port = port, error = error),
    }
}

pub fn core(error: &Error) -> String {
    match error {
        Error::Connect { addr, source } => t!(
            "err-connect",
            addr = addr.as_str(),
            error = source.to_string()
        ),
        Error::HostKeyMismatch { expected, actual } => t!(
            "err-host-key-mismatch",
            expected = expected.as_str(),
            actual = actual.as_str()
        ),
        Error::UnknownHostKey {
            host,
            port,
            fingerprint,
            key_type,
            other_types,
        } => {
            let text = t!(
                "err-unknown-host-key",
                host = host.as_str(),
                port = *port,
                key_type = key_type.as_str(),
                fingerprint = fingerprint.as_str()
            );
            if *other_types {
                format!("{text}{}", t!("err-unknown-host-key-other-types"))
            } else {
                text
            }
        }
        Error::HostKeyChanged {
            host,
            port,
            fingerprint,
            file,
        } => t!(
            "err-host-key-changed",
            host = host.as_str(),
            port = *port,
            fingerprint = fingerprint.as_str(),
            file = shown(file)
        ),
        Error::KnownHosts { path, source } => t!(
            "err-known-hosts",
            file = shown(path),
            error = source.to_string()
        ),
        Error::AuthRejected { user, method } => t!(
            "err-auth-rejected",
            user = user.as_str(),
            method = auth_method(*method)
        ),
        Error::KeyNeedsPassphrase { path } => t!("err-key-needs-passphrase", file = shown(path)),
        Error::WrongPassphrase { path } => t!("err-wrong-passphrase", file = shown(path)),
        Error::KeyLoad { path, source } => t!(
            "err-key-load",
            file = shown(path),
            error = source.to_string()
        ),
        Error::TunnelBind { addr, source } => t!(
            "err-tunnel-bind",
            addr = addr.as_str(),
            error = source.to_string()
        ),
        Error::TunnelRefused { address, port } => t!(
            "err-tunnel-refused",
            address = address.as_str(),
            port = *port
        ),
        Error::InvalidTunnel(problem) => tunnel_problem(*problem),
        Error::Sftp { file, problem } => match file {
            Some(file) => t!(
                "err-sftp-in-file",
                file = file.as_str(),
                error = sftp(problem)
            ),
            None => t!("err-sftp", error = sftp(problem)),
        },
        Error::LocalIo { path, source } => t!(
            "err-local-io",
            file = shown(path),
            error = source.to_string()
        ),
        Error::Cancelled => t!("err-cancelled"),
        Error::ChannelRefused(request) => {
            t!("err-channel-refused", request = channel_request(*request))
        }
        Error::Agent(problem) => t!("err-agent", error = agent(problem)),
        Error::Timeout { addr } => t!("err-timeout", addr = addr.as_str()),
        Error::Serial { port, source } => serial(port, source),
        Error::Local { program, source } => t!(
            "err-local-shell",
            program = program.as_str(),
            error = source.to_string()
        ),
        Error::Jump { jump, source } => t!("err-jump", jump = jump.as_str(), error = core(source)),
        Error::JumpRefused {
            jump,
            target,
            reason,
        } => t!(
            "err-jump-refused",
            jump = jump.as_str(),
            target = target.as_str(),
            reason = refusal(reason)
        ),
        Error::Ssh(source) => t!("err-ssh", error = source.to_string()),
    }
}

fn auth_method(method: AuthMethod) -> String {
    match method {
        AuthMethod::Password => t!("err-method-password"),
        AuthMethod::PublicKey => t!("err-method-public-key"),
        AuthMethod::Agent => t!("err-method-agent"),
    }
}

fn channel_request(request: ChannelRequest) -> String {
    match request {
        ChannelRequest::Pty => t!("err-request-pty"),
        ChannelRequest::Shell => t!("err-request-shell"),
        ChannelRequest::Sftp => t!("err-request-sftp"),
    }
}

fn agent(problem: &AgentProblem) -> String {
    match problem {
        AgentProblem::NoEnvVar => t!("err-agent-no-env"),
        AgentProblem::SocketNotFound => t!("err-agent-no-socket"),
        AgentProblem::Unreachable { pipe, detail } => t!(
            "err-agent-unreachable",
            pipe = pipe.as_str(),
            error = detail.as_str()
        ),
        AgentProblem::NotRunning => t!("err-agent-not-running"),
        AgentProblem::Unsupported => t!("err-agent-unsupported"),
        AgentProblem::Empty => t!("err-agent-empty"),
        AgentProblem::Other(detail) => detail.clone(),
    }
}

/// Pourquoi un serveur refuse une redirection.
pub fn refusal(reason: &Refusal) -> String {
    match reason {
        Refusal::Prohibited => t!("err-refusal-prohibited"),
        Refusal::Unreachable => t!("err-refusal-unreachable"),
        Refusal::LocalUnreachable(detail) => {
            t!("err-refusal-local-unreachable", error = detail.as_str())
        }
        Refusal::Other(detail) => detail.clone(),
    }
}

/// Dernière connexion refusée d'un tunnel.
pub fn forward(error: &ForwardError) -> String {
    t!(
        "err-forward",
        host = error.host.as_str(),
        port = error.port,
        reason = refusal(&error.refusal)
    )
}

fn tunnel_problem(problem: TunnelProblem) -> String {
    match problem {
        TunnelProblem::BindAddress => t!("err-tunnel-bind-address"),
        TunnelProblem::Name => t!("err-tunnel-name"),
        TunnelProblem::DestPort => t!("err-tunnel-dest-port"),
        TunnelProblem::DestHost => t!("err-tunnel-dest-host"),
    }
}

fn sftp(problem: &SftpProblem) -> String {
    match problem {
        SftpProblem::NotFound => t!("err-sftp-not-found"),
        SftpProblem::PermissionDenied => t!("err-sftp-permission"),
        SftpProblem::NoSpace => t!("err-sftp-no-space"),
        SftpProblem::Timeout => t!("err-sftp-timeout"),
        SftpProblem::Failed(detail) => t!("err-sftp-failed", error = detail.as_str()),
        SftpProblem::Other(detail) => detail.clone(),
    }
}

/// Fin d'une session (texte court affiché dans le terminal et le bandeau).
pub fn close(reason: &CloseReason) -> String {
    match reason {
        CloseReason::Exited => t!("err-close-exited"),
        CloseReason::ConnectionLost(why) => t!("err-close-lost", reason = lost(why)),
        CloseReason::ServerDisconnected(why) if why.is_empty() => t!("err-close-server"),
        CloseReason::ServerDisconnected(why) => {
            t!("err-close-server-message", message = why.as_str())
        }
    }
}

/// Pourquoi une connexion a été perdue.
pub fn lost(reason: &LostReason) -> String {
    match reason {
        LostReason::Keepalive => t!("err-lost-keepalive"),
        LostReason::Inactivity => t!("err-lost-inactivity"),
        LostReason::Network(detail) => t!("err-lost-network", error = detail.as_str()),
        LostReason::Cut => t!("err-lost-cut"),
        LostReason::Device(detail) => t!("err-lost-device", error = detail.as_str()),
        LostReason::Interrupted => t!("err-lost-interrupted"),
        LostReason::Other(detail) => detail.clone(),
    }
}

/// Erreur du fichier d'hôtes.
pub fn store(error: &StoreError) -> String {
    match error {
        StoreError::Io { path, source } => t!(
            "err-store-io",
            file = shown(path),
            error = source.to_string()
        ),
        StoreError::Parse { path, source } => t!(
            "err-store-parse",
            file = shown(path),
            error = source.to_string()
        ),
        StoreError::Encode(source) => t!("err-store-encode", error = source.to_string()),
        StoreError::UnsupportedVersion(version) => {
            t!("err-store-version", version = *version)
        }
    }
}

/// Chaîne de rebonds inutilisable.
pub fn jump(error: &JumpError) -> String {
    match error {
        JumpError::Missing { host } => t!("err-jump-missing", name = host.as_str()),
        JumpError::Loop { host } => t!("err-jump-loop", name = host.as_str()),
        JumpError::TooLong { host } => t!(
            "err-jump-too-long",
            name = host.as_str(),
            max = sshrust_core::hosts::MAX_JUMPS
        ),
    }
}

/// Lecture de `~/.ssh/config` impossible.
pub fn import(error: &ImportError) -> String {
    t!(
        "err-import",
        file = shown(&error.path),
        error = error.source.to_string()
    )
}

/// Erreur du trousseau.
pub fn vault(error: &VaultError) -> String {
    match error {
        VaultError::AlreadyExists(path) => t!("err-vault-exists", file = shown(path)),
        VaultError::NotFound(path) => t!("err-vault-not-found", file = shown(path)),
        VaultError::WrongPassword => t!("err-vault-wrong-password"),
        VaultError::Corrupted(detail) => t!("err-vault-corrupted", error = detail.as_str()),
        VaultError::UnsupportedVersion(version) => {
            t!("err-vault-version", version = *version)
        }
        VaultError::Io { path, source } => t!(
            "err-vault-io",
            file = shown(path),
            error = source.to_string()
        ),
        VaultError::Encrypt(detail) => t!("err-vault-encrypt", error = detail.as_str()),
    }
}

/// Nouveau mot de passe maître refusé.
pub fn master(problem: MasterProblem) -> String {
    match problem {
        MasterProblem::TooShort => t!("err-master-too-short", min = sshrust_vault::MIN_MASTER_LEN),
        MasterProblem::Mismatch => t!("err-master-mismatch"),
    }
}

/// Plugin refusé à la lecture de son dossier.
pub fn plugin_find(error: &sshrust_plugin::FindError) -> String {
    use sshrust_plugin::FindError as E;
    match error {
        E::Manifest(e) => manifest(e),
        E::FolderName { folder, id } => {
            t!(
                "err-plugin-folder",
                folder = folder.as_str(),
                id = id.as_str()
            )
        }
        E::Missing(file) => t!("err-plugin-missing", file = *file),
        E::TooLarge(size) => t!("err-plugin-too-large", size = size / (1024 * 1024)),
        E::Changed => t!("err-plugin-changed"),
        E::Io(detail) => t!("err-plugin-io", error = detail.as_str()),
    }
}

/// Manifeste (`plugin.toml`) refusé.
pub fn manifest(error: &sshrust_plugin::ManifestError) -> String {
    use sshrust_plugin::ManifestError as E;
    match error {
        E::Syntax(detail) => t!("err-manifest-syntax", error = detail.as_str()),
        E::Id(id) => t!("err-manifest-id", id = id.as_str()),
        E::Version(v) => t!("err-manifest-version", version = v.as_str()),
        E::Api { found, supported } => t!(
            "err-plugin-api",
            found = found.as_str(),
            supported = supported.as_str()
        ),
        E::Name(name) => t!("err-manifest-name", name = name.as_str()),
        E::Reserved(name) => t!("err-manifest-reserved", name = name.as_str()),
        E::TooManySections(n) => t!("err-manifest-sections", count = *n),
        E::SectionId(id) => t!("err-manifest-section-id", id = id.as_str()),
        E::DuplicatePermission(p) => t!("err-manifest-duplicate", permission = *p),
        E::PublicKey(_) => t!("err-manifest-public-key"),
    }
}

/// Plugin publié sur GitHub refusé (release, signatures, clé retenue).
pub fn plugin_package(error: &sshrust_plugin::package::PackageError) -> String {
    use sshrust_plugin::package::PackageError as E;
    match error {
        E::Repo(repo) => t!("err-package-repo", repo = repo.as_str()),
        E::BadJson(detail) => t!("err-package-json", error = detail.as_str()),
        E::Tag(tag) => t!("err-package-tag", tag = tag.as_str()),
        E::NoPackage(version) => t!("err-package-none", version = version.as_str()),
        E::SeveralPackages(version) => t!("err-package-several", version = version.as_str()),
        E::Missing(file) => t!("err-package-missing", file = file.as_str()),
        E::TooLarge { name, size } => {
            t!("err-package-too-large", file = name.as_str(), size = *size)
        }
        E::NotText(file) => t!("err-package-not-text", file = file.as_str()),
        E::Manifest(e) => manifest(e),
        E::NoKey => t!("err-package-no-key"),
        E::KeyChanged { pinned, found } => t!(
            "err-package-key-changed",
            pinned = pinned.as_str(),
            found = found.as_str()
        ),
        E::BadSignature(file) => t!("err-package-bad-signature", file = file.as_str()),
        E::OtherFile(file) => t!("err-package-other-file", file = file.as_str()),
        E::IdMismatch { manifest, release } => t!(
            "err-package-id",
            manifest = manifest.as_str(),
            release = release.as_str()
        ),
        E::VersionMismatch { manifest, release } => t!(
            "err-package-version",
            manifest = manifest.as_str(),
            release = release.as_str()
        ),
        E::NotNewer { installed, found } => t!(
            "err-package-not-newer",
            installed = installed.as_str(),
            found = found.as_str()
        ),
        E::Reserved { id, official } => t!(
            "err-package-reserved",
            id = id.as_str(),
            official = official.as_str()
        ),
        E::Revoked { id, version } => t!(
            "err-package-revoked",
            id = id.as_str(),
            version = version.as_str()
        ),
    }
}

/// Liste des plugins officiels refusée.
pub fn official(error: &sshrust_plugin::official::OfficialError) -> String {
    use sshrust_plugin::official::OfficialError as E;
    match error {
        E::Signature(e) => t!("err-official-signature", error = plugin_package(e)),
        E::Syntax(detail) => t!("err-official-syntax", error = detail.as_str()),
        E::Entry(entry) => t!("err-official-entry", entry = entry.as_str()),
        E::Older { known, found } => t!("err-official-older", known = *known, found = *found),
    }
}

/// Plugin arrêté (chargement impossible, limite dépassée, plantage).
pub fn plugin_stop(stop: &sshrust_plugin::Stop) -> String {
    use sshrust_plugin::{LoadError as L, RunError as R, Stop};
    match stop {
        Stop::Load(L::TooLarge(size)) => {
            t!("err-plugin-too-large", size = size / (1024 * 1024))
        }
        Stop::Load(L::Invalid(detail)) => t!("err-plugin-invalid", error = detail.as_str()),
        Stop::Load(L::Imports(list)) => t!("err-plugin-imports", imports = list.as_str()),
        Stop::Load(L::Export(export)) => t!("err-plugin-export", export = *export),
        Stop::Load(L::Api { found, supported }) => t!(
            "err-plugin-api",
            found = found.to_string(),
            supported = supported.to_string()
        ),
        Stop::Load(L::Start(detail)) => t!("err-plugin-start", error = detail.as_str()),
        Stop::Run(R::TooLong) => t!("err-plugin-too-long"),
        Stop::Run(R::TooMuchMemory) => t!("err-plugin-memory"),
        Stop::Run(R::Crashed(detail)) => t!("err-plugin-crashed", error = detail.as_str()),
        Stop::Run(R::BadResponse(detail)) => {
            t!("err-plugin-bad-response", error = detail.as_str())
        }
        Stop::Run(R::Stopped) => t!("err-plugin-stopped"),
        Stop::RequestLoop => t!("err-plugin-loop"),
    }
}

/// Demande d'un plugin refusée par SSHRUST.
pub fn plugin_refusal(reason: &sshrust_plugin::Refusal) -> String {
    use sshrust_plugin::{Refusal, StorageError};
    match reason {
        Refusal::NotGranted(permission) => t!(
            "err-plugin-not-granted",
            permission = crate::plugin_view::permission_label(*permission)
        ),
        Refusal::Storage(StorageError::Key) => t!("err-plugin-storage-key"),
        Refusal::Storage(StorageError::Full) => t!("err-plugin-storage-full"),
        Refusal::Storage(StorageError::Io(detail)) => {
            t!("err-plugin-storage-io", error = detail.as_str())
        }
        Refusal::DockerHost(_) => t!("err-plugin-docker-host"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Lang};

    /// Série : port absent, occupé ou interdit, chacun avec son conseil.
    #[test]
    fn serial_errors_say_what_to_do() {
        use sshrust_core::serial::{PortError, PortErrorKind};
        let error = |kind| Error::Serial {
            port: "/dev/ttyUSB0".into(),
            source: PortError::new(kind, "Permission denied"),
        };
        let denied = core(&error(PortErrorKind::Io(
            std::io::ErrorKind::PermissionDenied,
        )));
        assert!(
            denied.contains("/dev/ttyUSB0") && denied.contains("dialout"),
            "{denied}"
        );
        let missing = core(&error(PortErrorKind::Io(std::io::ErrorKind::NotFound)));
        assert!(missing.contains("n’existe pas"), "{missing}");
        let busy = core(&error(PortErrorKind::NoDevice));
        assert!(busy.contains("occupé"), "{busy}");
    }

    #[test]
    fn core_errors_follow_the_language() {
        let error = Error::Jump {
            jump: "bastion".into(),
            source: Box::new(Error::Sftp {
                file: Some("a.txt".into()),
                problem: SftpProblem::NotFound,
            }),
        };
        assert_eq!(
            core(&error),
            "rebond « bastion » : SFTP : « a.txt » : fichier ou dossier introuvable"
        );
        i18n::set(Lang::En);
        assert_eq!(
            core(&error),
            "jump host \"bastion\": SFTP: \"a.txt\": no such file or folder"
        );
        assert_eq!(
            close(&CloseReason::ConnectionLost(LostReason::Keepalive)),
            "connection lost: the server stopped responding (keepalive)"
        );
        assert_eq!(master(MasterProblem::TooShort), "At least 10 characters.");
        i18n::set(Lang::Fr);
        assert_eq!(master(MasterProblem::TooShort), "Au moins 10 caractères.");
        assert_eq!(
            vault(&VaultError::WrongPassword),
            "mot de passe maître incorrect"
        );
    }
}
