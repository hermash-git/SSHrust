//! Journal de session (étape 20) : la sortie d'une session terminal écrite en texte brut
//! (voir [`sshrust_terminal::LogText`]), désactivé par défaut.
//!
//! L'écriture se fait dans un fil dédié : la tâche SSH lui passe une copie des octets par
//! une file BORNÉE en octets ([`MAX_PENDING`]), sans jamais attendre. Si le disque ne suit pas, les octets en trop sont
//! comptés puis signalés dans le journal ; la session n'est jamais ralentie. Fichiers en
//! 0600 et dossiers créés en 0700 (Unix). Rotation par taille : la suite va dans
//! `nom.2.log`, `nom.3.log`… ; rien n'est jamais supprimé.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use sshrust_core::Host;
use sshrust_terminal::LogText;

use crate::settings::Settings;

/// Modèle de nom par défaut.
pub const DEFAULT_TEMPLATE: &str = "{host}_{date}_{time}.log";
/// Variables du modèle de nom.
pub const VARIABLES: [&str; 4] = ["{host}", "{user}", "{date}", "{time}"];
/// Tailles proposées avant de passer au fichier suivant (Mo).
pub const SIZE_CHOICES_MB: [u32; 4] = [10, 50, 100, 500];
pub const DEFAULT_SIZE_MB: u32 = 50;

/// Octets en attente d'écriture au plus (au-delà : comptés comme perdus, jamais d'attente).
/// Assez pour absorber un flot de 20 Mo même si le disque est lent.
pub const MAX_PENDING: u64 = 32 * 1024 * 1024;
/// Le tampon est vidé sur le disque au moins aussi souvent.
const FLUSH_EVERY: Duration = Duration::from_secs(1);
/// Longueur maximale d'un nom de fichier produit par le modèle.
const MAX_NAME: usize = 200;

/// Journal d'une session : où écrire et comment.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LogSpec {
    pub path: PathBuf,
    pub timestamps: bool,
    pub max_bytes: u64,
    /// Lignes de repère, déjà traduites : application plein écran, octets perdus
    /// (`{count}` remplacé par le nombre).
    pub full_screen: String,
    pub lost: String,
}

/// Dossier par défaut : `Documents/SSHRUST/logs` (ou `~/Documents/…` sans dossier connu).
pub fn default_dir(home: &Path) -> PathBuf {
    directories::UserDirs::new()
        .and_then(|d| d.document_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| home.join("Documents"))
        .join("SSHRUST")
        .join("logs")
}

/// Remplace ce qu'un nom de fichier ne peut pas contenir (séparateurs, caractères interdits
/// sous Windows, contrôles) par `_`.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// Nom du fichier : le modèle avec ses variables remplacées, nettoyé (jamais de chemin).
pub fn file_name(template: &str, host: &str, user: &str, now: &jiff::ZonedDateTime) -> String {
    let name = template
        .replace("{host}", host)
        .replace("{user}", user)
        .replace("{date}", &now.strftime("%Y-%m-%d").to_string())
        .replace("{time}", &now.strftime("%H-%M-%S").to_string());
    let name = clean(&name);
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let name: String = name.chars().take(MAX_NAME).collect();
    if name.is_empty() {
        file_name(DEFAULT_TEMPLATE, host, user, now)
    } else {
        name
    }
}

/// Journal de cette session, si l'hôte ou le réglage global le demande.
pub fn spec(
    settings: &Settings,
    host: &Host,
    home: &Path,
    now: &jiff::ZonedDateTime,
) -> Option<LogSpec> {
    if !(settings.log_all || host.log) {
        return None;
    }
    Some(spec_named(settings, &host.name, &host.user, home, now))
}

/// Journal d'un terminal local (étape 30) : seulement avec « journaliser toutes les
/// sessions ».
pub fn local_spec(
    settings: &Settings,
    shell: &str,
    home: &Path,
    now: &jiff::ZonedDateTime,
) -> Option<LogSpec> {
    settings
        .log_all
        .then(|| spec_named(settings, &format!("local-{shell}"), "", home, now))
}

fn spec_named(
    settings: &Settings,
    name: &str,
    user: &str,
    home: &Path,
    now: &jiff::ZonedDateTime,
) -> LogSpec {
    let dir = settings
        .log_dir
        .clone()
        .unwrap_or_else(|| default_dir(home));
    LogSpec {
        path: dir.join(file_name(&settings.log_name, name, user, now)),
        timestamps: settings.log_timestamps,
        max_bytes: u64::from(settings.log_max_mb.max(1)) * 1024 * 1024,
        full_screen: crate::t!("log-full-screen"),
        lost: crate::t!("log-lost", count = "{count}"),
    }
}

/// Fichier `n` d'un journal : `nom.log` pour 1, puis `nom.2.log`, `nom.3.log`…
pub fn part_path(path: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return path.to_path_buf();
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = match path.extension() {
        Some(ext) => format!("{stem}.{n}.{}", ext.to_string_lossy()),
        None => format!("{stem}.{n}"),
    };
    path.with_file_name(name)
}

/// Ouvre un fichier du journal en ajout (créé en 0600, dossiers manquants en 0700).
fn open(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Journal ouvert. Fermé (ligne en cours écrite, tampon vidé) par [`SessionLog::close`], ou
/// à la destruction sans attendre le fil.
pub struct SessionLog {
    sender: Option<Sender<Vec<u8>>>,
    lost: Arc<AtomicU64>,
    /// Octets envoyés au fil et pas encore traités.
    pending: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl SessionLog {
    /// Ouvre le premier fichier tout de suite (une erreur arrive ici, pas plus tard), puis
    /// lance le fil d'écriture. Une reconnexion continue le même fichier.
    pub fn start(spec: &LogSpec) -> io::Result<Self> {
        let (sender, receiver) = channel();
        let lost = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicU64::new(0));
        let mut writer = Writer::new(spec, lost.clone(), pending.clone())?;
        let thread = std::thread::Builder::new()
            .name("sshrust-log".into())
            .spawn(move || {
                // Disque plein ou fichier retiré : le journal s'arrête, la session continue
                // (les octets suivants sont comptés comme perdus).
                let _ = writer.run(&receiver);
            })?;
        Ok(Self {
            sender: Some(sender),
            lost,
            pending,
            thread: Some(thread),
        })
    }

    /// Copie des octets reçus ; n'attend jamais.
    pub fn write(&self, bytes: &[u8]) {
        let Some(sender) = &self.sender else {
            return;
        };
        let len = bytes.len() as u64;
        let before = self.pending.fetch_add(len, Ordering::Relaxed);
        if before + len > MAX_PENDING || sender.send(bytes.to_vec()).is_err() {
            self.pending.fetch_sub(len, Ordering::Relaxed);
            self.lost.fetch_add(len, Ordering::Relaxed);
        }
    }

    /// Termine le journal et attend qu'il soit sur le disque (appeler hors d'une tâche
    /// asynchrone : `spawn_blocking`).
    pub fn close(mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for SessionLog {
    fn drop(&mut self) {
        // Fermer la file suffit : le fil écrit la ligne en cours, vide le tampon et s'arrête.
        self.sender = None;
    }
}

struct Writer {
    spec: LogSpec,
    file: BufWriter<File>,
    size: u64,
    part: u32,
    lost: Arc<AtomicU64>,
    pending: Arc<AtomicU64>,
    /// Horodatage de la seconde en cours (calculé une fois par seconde, pas par ligne).
    stamp: (i64, String),
}

impl Writer {
    fn new(spec: &LogSpec, lost: Arc<AtomicU64>, pending: Arc<AtomicU64>) -> io::Result<Self> {
        let file = open(&spec.path)?;
        let size = file.metadata().map_or(0, |m| m.len());
        Ok(Self {
            spec: spec.clone(),
            file: BufWriter::with_capacity(64 * 1024, file),
            size,
            part: 1,
            lost,
            pending,
            stamp: (i64::MIN, String::new()),
        })
    }

    fn run(&mut self, receiver: &Receiver<Vec<u8>>) -> io::Result<()> {
        let mut text = LogText::new(self.spec.full_screen.clone());
        loop {
            match receiver.recv_timeout(FLUSH_EVERY) {
                Ok(bytes) => {
                    self.pending
                        .fetch_sub(bytes.len() as u64, Ordering::Relaxed);
                    self.report_lost()?;
                    for line in text.feed(&bytes) {
                        self.line(&line)?;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.report_lost()?;
                    self.file.flush()?;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.report_lost()?;
        if let Some(line) = text.finish() {
            self.line(&line)?;
        }
        self.file.flush()?;
        self.file.get_ref().sync_all()
    }

    fn report_lost(&mut self) -> io::Result<()> {
        let lost = self.lost.swap(0, Ordering::Relaxed);
        if lost == 0 {
            return Ok(());
        }
        let line = self.spec.lost.replace("{count}", &lost.to_string());
        self.line(&line)
    }

    fn line(&mut self, line: &str) -> io::Result<()> {
        if self.size >= self.spec.max_bytes {
            self.rotate()?;
        }
        let mut written = 0;
        if self.spec.timestamps {
            let second = jiff::Timestamp::now().as_second();
            if second != self.stamp.0 {
                let text = jiff::ZonedDateTime::now()
                    .strftime("[%Y-%m-%d %H:%M:%S] ")
                    .to_string();
                self.stamp = (second, text);
            }
            self.file.write_all(self.stamp.1.as_bytes())?;
            written += self.stamp.1.len();
        }
        self.file.write_all(line.as_bytes())?;
        self.file.write_all(b"\n")?;
        self.size += (written + line.len() + 1) as u64;
        Ok(())
    }

    /// Fichier plein : la suite va dans le suivant (jamais d'effacement).
    fn rotate(&mut self) -> io::Result<()> {
        self.file.flush()?;
        loop {
            self.part += 1;
            let path = part_path(&self.spec.path, self.part);
            let file = open(&path)?;
            let size = file.metadata().map_or(0, |m| m.len());
            if size < self.spec.max_bytes {
                self.file = BufWriter::with_capacity(64 * 1024, file);
                self.size = size;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "sshrust-log-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn spec(path: PathBuf) -> LogSpec {
        LogSpec {
            path,
            timestamps: false,
            max_bytes: 1024 * 1024,
            full_screen: "[plein écran]".into(),
            lost: "[perdus : {count}]".into(),
        }
    }

    fn now() -> jiff::ZonedDateTime {
        "2026-12-15T14:03:22[Europe/Paris]".parse().unwrap()
    }

    #[test]
    fn names_follow_the_template_and_never_leave_the_folder() {
        let now = now();
        assert_eq!(
            file_name(DEFAULT_TEMPLATE, "web-01", "deploy", &now),
            "web-01_2026-12-15_14-03-22.log"
        );
        assert_eq!(
            file_name("{user}@{host}.txt", "r1", "admin", &now),
            "admin@r1.txt"
        );
        // Séparateurs et caractères interdits : remplacés, jamais de sous-dossier ni `..`.
        assert_eq!(
            file_name("../{host}.log", "a/b\\c:d", "u", &now),
            "_a_b_c_d.log"
        );
        assert_eq!(
            file_name(" .. ", "h", "u", &now),
            "h_2026-12-15_14-03-22.log",
            "nom vide = modèle par défaut"
        );
        assert!(file_name(&"x".repeat(1000), "h", "u", &now).len() <= MAX_NAME);
    }

    #[test]
    fn parts_are_numbered_before_the_extension() {
        let path = Path::new("/l/web_1.log");
        assert_eq!(part_path(path, 1), path);
        assert_eq!(part_path(path, 2), Path::new("/l/web_1.2.log"));
        assert_eq!(part_path(Path::new("/l/brut"), 3), Path::new("/l/brut.3"));
    }

    #[test]
    fn a_log_is_plain_text_private_and_continues_after_a_reconnection() {
        let dir = temp_dir();
        let spec = spec(dir.join("sous/dossier/web.log"));
        let log = SessionLog::start(&spec).unwrap();
        log.write(b"\x1b[1;32muser@web\x1b[0m:~$ echo bonjour\r\nbonjour\r\n");
        log.write(b"\x1b[?1049h\x1b[2Jvim\x1b[?1049l$ ");
        log.close();
        // Reconnexion : même fichier, à la suite.
        let log = SessionLog::start(&spec).unwrap();
        log.write("\r\n[reconnecté]\r\n".as_bytes());
        log.close();
        let text = std::fs::read_to_string(&spec.path).unwrap();
        assert_eq!(
            text,
            "user@web:~$ echo bonjour\nbonjour\n[plein écran]\n$\n\n[reconnecté]\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&spec.path), 0o600);
            assert_eq!(mode(&dir.join("sous/dossier")), 0o700);
        }
    }

    #[test]
    fn timestamps_and_rotation_without_deleting_anything() {
        let dir = temp_dir();
        let spec = LogSpec {
            timestamps: true,
            max_bytes: 100,
            ..spec(dir.join("r.log"))
        };
        let log = SessionLog::start(&spec).unwrap();
        for i in 0..10 {
            log.write(format!("ligne {i}\n").as_bytes());
        }
        log.close();
        let mut all = String::new();
        let mut parts = 0;
        for n in 1..10 {
            let Ok(text) = std::fs::read_to_string(part_path(&spec.path, n)) else {
                break;
            };
            assert!(
                text.len() < 100 + 40,
                "partie {n} trop grande : {}",
                text.len()
            );
            all.push_str(&text);
            parts += 1;
        }
        assert!(parts >= 3, "{parts} fichiers");
        let lines: Vec<&str> = all.lines().collect();
        assert_eq!(lines.len(), 10, "rien de perdu : {all}");
        for (i, line) in lines.iter().enumerate() {
            // « [2026-12-15 14:03:22] ligne 3 »
            assert_eq!(line.len(), 22 + format!("ligne {i}").len(), "{line}");
            assert!(line.starts_with('[') && line.ends_with(&format!("ligne {i}")));
        }
    }

    #[test]
    fn a_full_queue_drops_bytes_but_says_so() {
        let dir = temp_dir();
        let spec = spec(dir.join("q.log"));
        // Fil pas encore lancé et file presque pleine : seul le premier paquet passe.
        let (sender, receiver) = channel();
        let lost = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicU64::new(MAX_PENDING - 10));
        let log = SessionLog {
            sender: Some(sender),
            lost: lost.clone(),
            pending: pending.clone(),
            thread: None,
        };
        log.write(b"premier\n");
        log.write(b"perdu 1\n");
        log.write(b"perdu 2\n");
        assert_eq!(lost.load(Ordering::Relaxed), 16);
        drop(log);
        assert_eq!(pending.load(Ordering::Relaxed), MAX_PENDING - 2);
        let mut writer = Writer::new(&spec, lost, pending.clone()).unwrap();
        writer.run(&receiver).unwrap();
        assert_eq!(pending.load(Ordering::Relaxed), MAX_PENDING - 10);
        let text = std::fs::read_to_string(&spec.path).unwrap();
        assert_eq!(text, "[perdus : 16]\npremier\n");
    }
}
