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

use crate::{Error, Result, SftpProblem};

/// Taille des blocs lus/écrits (et granularité de la progression).
const CHUNK: usize = 256 * 1024;

/// Profondeur maximale d'un dossier transféré (garde-fou contre une arborescence sans fin).
const MAX_DEPTH: usize = 32;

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

/// Avancement d'un transfert de plusieurs fichiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchProgress {
    /// Octets transférés depuis le début du lot, et total prévu.
    pub done: u64,
    pub total: u64,
    /// Fichier en cours (1 = premier), nombre de fichiers, chemin relatif du fichier en cours.
    pub index: usize,
    pub count: usize,
    pub current: String,
}

/// Bilan d'un transfert terminé.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatchSummary {
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    /// Éléments ignorés (liens symboliques, fichiers spéciaux, noms refusés, trop profonds).
    pub skipped: usize,
}

/// Fichier d'un plan de transfert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFile {
    pub local: PathBuf,
    pub remote: String,
    pub size: u64,
    /// Chemin relatif au dossier de départ (affiché pendant le transfert).
    pub label: String,
}

/// Ce qu'un transfert va créer : dossiers (parents d'abord) puis fichiers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Dossiers à créer à la destination : (chemin local, chemin distant).
    pub dirs: Vec<(PathBuf, String)>,
    pub files: Vec<PlanFile>,
    pub skipped: usize,
}

impl Plan {
    pub fn total(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// Un nom reçu du serveur est-il sûr à utiliser comme nom de fichier local ? Refuse ce qui
/// sortirait du dossier choisi (`..`, séparateurs) : un serveur malveillant pourrait sinon
/// écrire n'importe où sur cet ordinateur pendant un téléchargement.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !(cfg!(windows) && name.contains(':'))
}

/// Noms de `names` qui existent déjà dans le dossier local `dir`.
pub fn existing_local(dir: &Path, names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| dir.join(name.as_str()).symlink_metadata().is_ok())
        .cloned()
        .collect()
}

/// Prépare l'envoi des éléments `names` du dossier local `local_dir` vers `remote_dir`.
/// Les éléments choisis sont suivis s'ils sont des liens ; à l'intérieur d'un dossier, les
/// liens symboliques et fichiers spéciaux sont ignorés (comptés dans `skipped`).
pub fn plan_upload(local_dir: &Path, names: &[String], remote_dir: &str) -> Result<Plan> {
    let mut plan = Plan::default();
    for name in names {
        let local = local_dir.join(name);
        let metadata = std::fs::metadata(&local).map_err(local_io(&local))?;
        let remote = remote_join(remote_dir, name);
        if metadata.is_dir() {
            plan.dirs.push((local.clone(), remote.clone()));
            walk_local(&local, &remote, name, 1, &mut plan)?;
        } else if metadata.is_file() {
            plan.files.push(PlanFile {
                local,
                remote,
                size: metadata.len(),
                label: name.clone(),
            });
        } else {
            plan.skipped += 1;
        }
    }
    Ok(plan)
}

fn walk_local(dir: &Path, remote: &str, label: &str, depth: usize, plan: &mut Plan) -> Result<()> {
    let mut children: Vec<_> = std::fs::read_dir(dir)
        .map_err(local_io(dir))?
        .filter_map(|entry| entry.ok())
        .collect();
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `symlink_metadata` : un lien n'est jamais suivi à l'intérieur d'un dossier.
        let Ok(metadata) = entry.path().symlink_metadata() else {
            plan.skipped += 1;
            continue;
        };
        let local = entry.path();
        let remote = remote_join(remote, &name);
        let label = format!("{label}/{name}");
        if metadata.is_dir() && depth < MAX_DEPTH {
            plan.dirs.push((local.clone(), remote.clone()));
            walk_local(&local, &remote, &label, depth + 1, plan)?;
        } else if metadata.is_file() {
            plan.files.push(PlanFile {
                local,
                remote,
                size: metadata.len(),
                label,
            });
        } else {
            plan.skipped += 1;
        }
    }
    Ok(())
}

/// Ajoute le nom du fichier à un message d'erreur SFTP (les erreurs locales le portent déjà).
fn in_file(label: &str, error: Error) -> Error {
    match error {
        Error::Sftp { problem, .. } => Error::Sftp {
            file: Some(label.to_owned()),
            problem,
        },
        other => other,
    }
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
    let problem = match &error {
        SftpError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => SftpProblem::NotFound,
            StatusCode::PermissionDenied => SftpProblem::PermissionDenied,
            StatusCode::Failure if !status.error_message.is_empty() => {
                SftpProblem::Failed(status.error_message.clone())
            }
            _ => SftpProblem::Other(status.error_message.clone()),
        },
        SftpError::Timeout => SftpProblem::Timeout,
        other => SftpProblem::Other(other.to_string()),
    };
    Error::sftp(problem)
}

/// Erreur d'entrée/sortie pendant un transfert distant (écritures pipelinées).
fn remote_io(error: std::io::Error) -> Error {
    let text = error.to_string();
    let problem = if text.to_lowercase().contains("permission") {
        SftpProblem::PermissionDenied
    } else if text.to_lowercase().contains("no space") || text.to_lowercase().contains("quota") {
        SftpProblem::NoSpace
    } else {
        SftpProblem::Other(text)
    };
    Error::sftp(problem)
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

    /// Crée un dossier distant ; un dossier déjà présent convient.
    pub async fn make_dir(&self, path: &str) -> Result<()> {
        match self.inner.create_dir(path).await {
            Ok(()) => Ok(()),
            Err(error) => match self.inner.metadata(path).await {
                Ok(metadata) if metadata.is_dir() => Ok(()),
                _ => Err(sftp_error(error)),
            },
        }
    }

    /// Noms de `names` qui existent déjà dans le dossier distant `dir`.
    pub async fn existing(&self, dir: &str, names: &[String]) -> Result<Vec<String>> {
        let mut found = Vec::new();
        for name in names {
            if self.exists(&remote_join(dir, name)).await? {
                found.push(name.clone());
            }
        }
        Ok(found)
    }

    /// Prépare le téléchargement des éléments `names` du dossier distant `remote_dir` vers
    /// `local_dir`. Tout nom refusé par [`is_safe_name`] est ignoré (jamais écrit en local) ;
    /// à l'intérieur d'un dossier, les liens symboliques sont ignorés.
    pub async fn plan_download(
        &self,
        remote_dir: &str,
        names: &[String],
        local_dir: &Path,
    ) -> Result<Plan> {
        let mut plan = Plan::default();
        for name in names {
            if !is_safe_name(name) {
                plan.skipped += 1;
                continue;
            }
            let remote = remote_join(remote_dir, name);
            let metadata = self.inner.metadata(&remote).await.map_err(sftp_error)?;
            let local = local_dir.join(name);
            if metadata.is_dir() {
                plan.dirs.push((local.clone(), remote.clone()));
                self.walk_remote(&remote, &local, name, &mut plan).await?;
            } else if metadata.file_type() == FileType::File {
                plan.files.push(PlanFile {
                    local,
                    remote,
                    size: metadata.size.unwrap_or(0),
                    label: name.clone(),
                });
            } else {
                plan.skipped += 1;
            }
        }
        Ok(plan)
    }

    /// Parcourt un dossier distant (en largeur, sans récursion asynchrone).
    async fn walk_remote(
        &self,
        remote: &str,
        local: &Path,
        label: &str,
        plan: &mut Plan,
    ) -> Result<()> {
        let mut pending = vec![(remote.to_owned(), local.to_owned(), label.to_owned(), 1)];
        while let Some((remote, local, label, depth)) = pending.pop() {
            let mut children = self.list(&remote).await?;
            children.sort_by(|a, b| a.name.cmp(&b.name));
            for child in children {
                if !is_safe_name(&child.name) {
                    plan.skipped += 1;
                    continue;
                }
                let remote = remote_join(&remote, &child.name);
                let local = local.join(&child.name);
                let label = format!("{label}/{}", child.name);
                match child.kind {
                    EntryKind::Dir if depth < MAX_DEPTH => {
                        plan.dirs.push((local.clone(), remote.clone()));
                        pending.push((remote, local, label, depth + 1));
                    }
                    EntryKind::File => plan.files.push(PlanFile {
                        local,
                        remote,
                        size: child.size,
                        label,
                    }),
                    _ => plan.skipped += 1,
                }
            }
        }
        Ok(())
    }

    /// Exécute un plan d'envoi : dossiers créés d'abord, puis fichiers un par un. S'arrête à
    /// la première erreur ; les fichiers déjà envoyés restent, le fichier en cours est retiré.
    pub async fn upload_plan(
        &self,
        plan: &Plan,
        progress: &mut (dyn FnMut(BatchProgress) + Send),
        cancel: &CancelFlag,
    ) -> Result<BatchSummary> {
        for (_, remote) in &plan.dirs {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.make_dir(remote)
                .await
                .map_err(|e| in_file(remote, e))?;
        }
        self.run_files(plan, true, progress, cancel).await
    }

    /// Exécute un plan de téléchargement (mêmes règles que [`Sftp::upload_plan`]).
    pub async fn download_plan(
        &self,
        plan: &Plan,
        progress: &mut (dyn FnMut(BatchProgress) + Send),
        cancel: &CancelFlag,
    ) -> Result<BatchSummary> {
        for (local, _) in &plan.dirs {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            tokio::fs::create_dir_all(local)
                .await
                .map_err(local_io(local))?;
        }
        self.run_files(plan, false, progress, cancel).await
    }

    async fn run_files(
        &self,
        plan: &Plan,
        upload: bool,
        progress: &mut (dyn FnMut(BatchProgress) + Send),
        cancel: &CancelFlag,
    ) -> Result<BatchSummary> {
        let total = plan.total();
        let count = plan.files.len();
        let mut summary = BatchSummary {
            dirs: plan.dirs.len(),
            skipped: plan.skipped,
            ..BatchSummary::default()
        };
        for (i, file) in plan.files.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let base = summary.bytes;
            let mut report = |p: Progress| {
                progress(BatchProgress {
                    done: base + p.done,
                    total: total.max(base + p.done),
                    index: i + 1,
                    count,
                    current: file.label.clone(),
                })
            };
            let result = if upload {
                self.upload(&file.local, &file.remote, &mut report, cancel)
                    .await
            } else {
                self.download(&file.remote, &file.local, &mut report, cancel)
                    .await
            };
            let bytes = result.map_err(|e| in_file(&file.label, e))?;
            summary.files += 1;
            summary.bytes += bytes;
        }
        Ok(summary)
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
    fn sftp_errors_are_classified() {
        let status = |code| {
            SftpError::Status(russh_sftp::protocol::Status {
                id: 1,
                status_code: code,
                error_message: "No such file".into(),
                language_tag: "en".into(),
            })
        };
        let problem = |error| match error {
            Error::Sftp { problem, .. } => problem,
            other => panic!("{other}"),
        };
        assert_eq!(
            problem(sftp_error(status(StatusCode::NoSuchFile))),
            SftpProblem::NotFound
        );
        assert_eq!(
            problem(sftp_error(status(StatusCode::PermissionDenied))),
            SftpProblem::PermissionDenied
        );
        assert_eq!(
            problem(remote_io(std::io::Error::other("Permission denied"))),
            SftpProblem::PermissionDenied
        );
        assert_eq!(
            in_file("a.txt", sftp_error(status(StatusCode::NoSuchFile))).to_string(),
            "SFTP: \"a.txt\": no such file or folder"
        );
    }

    #[test]
    fn dangerous_names_are_refused() {
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "nul\0"] {
            assert!(!is_safe_name(bad), "{bad:?}");
        }
        for good in ["a.txt", ".bashrc", "..cache", "ma photo.jpg", "été"] {
            assert!(is_safe_name(good), "{good:?}");
        }
    }

    #[test]
    fn upload_plan_walks_folders_without_following_links() {
        let dir = crate::hosts::tests::temp_dir();
        std::fs::create_dir_all(dir.join("projet/src/vide")).unwrap();
        std::fs::write(dir.join("projet/a.txt"), b"abc").unwrap();
        std::fs::write(dir.join("projet/src/main.rs"), b"fn main() {}").unwrap();
        std::fs::write(dir.join("seul.txt"), b"12345").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", dir.join("projet/lien")).unwrap();
        let names = ["projet".to_owned(), "seul.txt".to_owned()];
        let plan = plan_upload(&dir, &names, "/srv").unwrap();
        let dirs: Vec<_> = plan.dirs.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(
            dirs,
            ["/srv/projet", "/srv/projet/src", "/srv/projet/src/vide"]
        );
        let files: Vec<_> = plan
            .files
            .iter()
            .map(|f| (f.remote.as_str(), f.label.as_str(), f.size))
            .collect();
        assert_eq!(
            files,
            [
                ("/srv/projet/a.txt", "projet/a.txt", 3),
                ("/srv/projet/src/main.rs", "projet/src/main.rs", 12),
                ("/srv/seul.txt", "seul.txt", 5),
            ]
        );
        assert_eq!(plan.total(), 20);
        assert_eq!(plan.skipped, usize::from(cfg!(unix)), "lien ignoré");
        assert_eq!(existing_local(&dir, &names), names);
        assert!(existing_local(&dir, &["absent".to_owned()]).is_empty());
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
