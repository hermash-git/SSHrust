//! SFTP : liste des dossiers distants, envoi et téléchargement avec progression et annulation.
//!
//! Protocole : crate `russh-sftp` sur un canal SSH (`subsystem sftp`). Les lectures et
//! écritures sont déjà pipelinées par la crate (plusieurs requêtes en vol).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::{FileType, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{Error, Result};

/// Taille des blocs lus/écrits (et granularité de la progression).
const CHUNK: usize = 256 * 1024;

/// Type d'une entrée de dossier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

/// Entrée d'un dossier (local ou distant).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
    pub size: u64,
    /// Dernière modification (secondes Unix), si connue.
    pub modified: Option<u64>,
    /// Droits Unix (bits de mode), si connus.
    pub permissions: Option<u32>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }
}

/// Trie : dossiers d'abord, puis par nom (sans tenir compte de la casse).
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir()
            .cmp(&a.is_dir())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// Avancement d'un transfert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// Demande d'annulation partagée entre l'interface et le transfert.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Traduit une erreur SFTP en message lisible.
fn sftp_error(error: SftpError) -> Error {
    let message = match &error {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => "fichier ou dossier introuvable".to_owned(),
            StatusCode::PermissionDenied => "permission refusée".to_owned(),
            StatusCode::Failure if !status.error_message.is_empty() => {
                format!("échec : {}", status.error_message)
            }
            _ => status.error_message.clone(),
        },
        SftpError::Timeout => "le serveur SFTP ne répond pas".to_owned(),
        other => other.to_string(),
    };
    Error::Sftp(message)
}

/// Erreur d'entrée/sortie pendant un transfert distant (écritures pipelinées).
fn remote_io(error: std::io::Error) -> Error {
    let text = error.to_string();
    let message = if text.to_lowercase().contains("permission") {
        "permission refusée".to_owned()
    } else if text.to_lowercase().contains("no space") || text.to_lowercase().contains("quota") {
        "plus d'espace disque sur le serveur".to_owned()
    } else {
        text
    };
    Error::Sftp(message)
}

fn local_io(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |source| Error::LocalIo {
        path: path.to_owned(),
        source,
    }
}

/// Session SFTP ouverte par [`crate::Session::open_sftp`].
pub struct Sftp {
    inner: SftpSession,
}

impl Sftp {
    pub(crate) async fn new(stream: russh::ChannelStream<russh::client::Msg>) -> Result<Self> {
        let inner = SftpSession::new(stream).await.map_err(sftp_error)?;
        Ok(Self { inner })
    }

    /// Dossier de départ (dossier personnel sur la plupart des serveurs).
    pub async fn home(&self) -> Result<String> {
        self.inner.canonicalize(".").await.map_err(sftp_error)
    }

    /// Chemin absolu normalisé (résout `..`).
    pub async fn canonicalize(&self, path: &str) -> Result<String> {
        self.inner.canonicalize(path).await.map_err(sftp_error)
    }

    /// Contenu d'un dossier distant, trié (dossiers d'abord), sans `.` ni `..`.
    pub async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let dir = self.inner.read_dir(path).await.map_err(sftp_error)?;
        let mut entries: Vec<Entry> = dir
            .map(|e| {
                let metadata = e.metadata();
                Entry {
                    kind: match e.file_type() {
                        FileType::Dir => EntryKind::Dir,
                        FileType::File => EntryKind::File,
                        FileType::Symlink => EntryKind::Symlink,
                        FileType::Other => EntryKind::Other,
                    },
                    name: e.file_name(),
                    size: metadata.size.unwrap_or(0),
                    modified: metadata.mtime.map(u64::from),
                    permissions: metadata.permissions,
                }
            })
            .filter(|e| e.name != "." && e.name != "..")
            .collect();
        sort_entries(&mut entries);
        Ok(entries)
    }

    /// Supprime un fichier distant.
    pub async fn remove(&self, path: &str) -> Result<()> {
        self.inner.remove_file(path).await.map_err(sftp_error)
    }

    /// Vrai si le chemin distant existe.
    pub async fn exists(&self, path: &str) -> Result<bool> {
        match self.inner.metadata(path).await {
            Ok(_) => Ok(true),
            Err(SftpError::Status(s)) if s.status_code == StatusCode::NoSuchFile => Ok(false),
            Err(e) => Err(sftp_error(e)),
        }
    }

    /// Envoie `local` vers `remote` (écrasé s'il existe). En cas d'annulation ou d'erreur,
    /// le fichier distant partiel est supprimé.
    pub async fn upload(
        &self,
        local: &Path,
        remote: &str,
        progress: &mut (dyn FnMut(Progress) + Send),
        cancel: &CancelFlag,
    ) -> Result<u64> {
        let mut source = tokio::fs::File::open(local)
            .await
            .map_err(local_io(local))?;
        let total = source.metadata().await.map_err(local_io(local))?.len();
        let mut target = self.inner.create(remote).await.map_err(sftp_error)?;

        let result = async {
            let mut buffer = vec![0u8; CHUNK];
            let mut done = 0u64;
            progress(Progress { done, total });
            loop {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let n = source.read(&mut buffer).await.map_err(local_io(local))?;
                if n == 0 {
                    break;
                }
                target.write_all(&buffer[..n]).await.map_err(remote_io)?;
                done += n as u64;
                progress(Progress { done, total });
            }
            // Attend la confirmation de TOUTES les écritures pipelinées.
            target.shutdown().await.map_err(remote_io)?;
            Ok(done)
        }
        .await;

        if result.is_err() {
            drop(target);
            let _ = self.inner.remove_file(remote).await;
        }
        result
    }

    /// Télécharge `remote` vers `local`. Écrit d'abord dans `<local>.part`, renommé seulement
    /// à la fin : une interruption ne laisse jamais un fichier tronqué sous le vrai nom.
    pub async fn download(
        &self,
        remote: &str,
        local: &Path,
        progress: &mut (dyn FnMut(Progress) + Send),
        cancel: &CancelFlag,
    ) -> Result<u64> {
        let total = self
            .inner
            .metadata(remote)
            .await
            .map_err(sftp_error)?
            .size
            .unwrap_or(0);
        let mut source = self.inner.open(remote).await.map_err(sftp_error)?;
        let partial = part_path(local);
        let mut target = tokio::fs::File::create(&partial)
            .await
            .map_err(local_io(&partial))?;

        let result = async {
            let mut buffer = vec![0u8; CHUNK];
            let mut done = 0u64;
            progress(Progress { done, total });
            loop {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                let n = source.read(&mut buffer).await.map_err(remote_io)?;
                if n == 0 {
                    break;
                }
                target
                    .write_all(&buffer[..n])
                    .await
                    .map_err(local_io(&partial))?;
                done += n as u64;
                progress(Progress { done, total });
            }
            target.sync_all().await.map_err(local_io(&partial))?;
            Ok(done)
        }
        .await;

        drop(target);
        match result {
            Ok(done) => {
                tokio::fs::rename(&partial, local)
                    .await
                    .map_err(local_io(local))?;
                Ok(done)
            }
            Err(error) => {
                let _ = tokio::fs::remove_file(&partial).await;
                Err(error)
            }
        }
    }
}

/// `<fichier>.part`, à côté du fichier final.
pub fn part_path(local: &Path) -> PathBuf {
    let mut name = local.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    local.with_file_name(name)
}

/// Contenu d'un dossier local, au même format que [`Sftp::list`].
/// Droits d'un fichier local. Windows n'a pas de bits Unix : seul l'attribut « lecture
/// seule » existe, traduit en `r--r--r--` (lecture seule) ou `rw-r--r--`.
fn local_mode(metadata: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(metadata.permissions().mode())
    }
    #[cfg(not(unix))]
    {
        let write = if metadata.permissions().readonly() {
            0
        } else {
            0o200
        };
        let exec = if metadata.is_dir() { 0o111 } else { 0 };
        Some(0o444 | write | exec)
    }
}

/// Droits au format de `ls -l`, sans le type : `0o755` → `rwxr-xr-x`.
pub fn permissions_string(mode: u32) -> String {
    let flags = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    flags
        .iter()
        .map(|&(bit, c)| if mode & bit != 0 { c } else { '-' })
        .collect()
}

pub fn list_local(path: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(path).map_err(local_io(path))? {
        let Ok(entry) = entry else { continue };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let kind = if metadata.is_dir() {
            EntryKind::Dir
        } else if metadata.is_file() {
            EntryKind::File
        } else if metadata.is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::Other
        };
        entries.push(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            permissions: local_mode(&metadata),
        });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// Joint un nom à un chemin distant (toujours avec `/`).
pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Dossier parent d'un chemin distant (`/` reste `/`).
pub fn remote_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(i) => trimmed[..i].to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry {
            name: name.into(),
            kind,
            size: 0,
            modified: None,
            permissions: None,
        }
    }

    #[test]
    fn permissions_read_like_ls() {
        assert_eq!(permissions_string(0o755), "rwxr-xr-x");
        assert_eq!(permissions_string(0o100600), "rw-------");
        assert_eq!(permissions_string(0o644), "rw-r--r--");
    }

    #[test]
    fn directories_first_then_names_case_insensitive() {
        let mut v = vec![
            entry("b.txt", EntryKind::File),
            entry("Zeta", EntryKind::Dir),
            entry("a.txt", EntryKind::File),
            entry("alpha", EntryKind::Dir),
        ];
        sort_entries(&mut v);
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "a.txt", "b.txt"]);
    }

    #[test]
    fn remote_paths() {
        assert_eq!(remote_join("/home/test", "f"), "/home/test/f");
        assert_eq!(remote_join("/", "f"), "/f");
        assert_eq!(remote_parent("/home/test"), "/home");
        assert_eq!(remote_parent("/home/test/"), "/home");
        assert_eq!(remote_parent("/home"), "/");
        assert_eq!(remote_parent("/"), "/");
    }

    #[test]
    fn part_file_sits_next_to_target() {
        assert_eq!(
            part_path(Path::new("/tmp/a.bin")),
            Path::new("/tmp/a.bin.part")
        );
    }

    #[test]
    fn cancel_flag_is_shared() {
        let flag = CancelFlag::default();
        let other = flag.clone();
        assert!(!other.is_cancelled());
        flag.cancel();
        assert!(other.is_cancelled());
    }

    #[test]
    fn sftp_errors_are_translated() {
        let status = |code| {
            SftpError::Status(russh_sftp::protocol::Status {
                id: 1,
                status_code: code,
                error_message: "No such file".into(),
                language_tag: "en".into(),
            })
        };
        assert_eq!(
            sftp_error(status(StatusCode::NoSuchFile)).to_string(),
            "SFTP : fichier ou dossier introuvable"
        );
        assert_eq!(
            sftp_error(status(StatusCode::PermissionDenied)).to_string(),
            "SFTP : permission refusée"
        );
        assert_eq!(
            remote_io(std::io::Error::other("Permission denied")).to_string(),
            "SFTP : permission refusée"
        );
    }

    #[test]
    fn local_listing_works() {
        let dir = crate::hosts::tests::temp_dir();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("f.txt"), b"abc").unwrap();
        let entries = list_local(&dir).unwrap();
        assert_eq!(
            (entries[0].name.as_str(), entries[0].kind),
            ("sub", EntryKind::Dir)
        );
        assert_eq!(entries[1].name, "f.txt");
        assert_eq!(entries[1].size, 3);
    }
}
