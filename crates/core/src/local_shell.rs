//! Shell sur la machine locale (étape 30) : pseudo-terminal d'`alacritty_terminal`
//! (`openpty` sous Unix, ConPTY sous Windows), sans aucun réseau ni secret.
//!
//! `alacritty_terminal` met le PTY en lecture non bloquante et attend qu'on l'inscrive dans
//! son `Poller` par une fonction `unsafe` (interdite ici). Sous Unix, deux copies du
//! descripteur sont donc suivies par les tubes de tokio (`net::unix::pipe`, entrée sûre
//! `from_file_unchecked` : réveil par le système, sans attente active). Sous
//! Windows, les tubes de ConPTY sont lus par un fil d'`alacritty_terminal` ; on les interroge
//! toutes les quelques millisecondes.

use std::collections::HashMap;
use std::io;
#[cfg(not(unix))]
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Pty};

use crate::OUTPUT_BATCH;

/// Ce qui se passe dans le shell local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalEvent {
    Output(Vec<u8>),
    /// Le shell est terminé ; code de sortie s'il est connu (`None` : tué par un signal).
    Exited(Option<i32>),
}

/// Programme à lancer ; `program = None` = shell de l'utilisateur.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct LocalSpec {
    pub program: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
}

impl LocalSpec {
    /// Ligne de commande tapée dans les réglages (« zsh -l », vide = shell du système).
    /// Découpage par espaces seulement : un chemin avec espaces n'est pas pris en charge.
    pub fn from_command_line(line: &str, cwd: Option<PathBuf>) -> Self {
        let mut words = line.split_whitespace().map(str::to_owned);
        Self {
            program: words.next(),
            args: words.collect(),
            cwd,
        }
    }

    /// Nom court du shell (titre de l'onglet).
    pub fn shell_name(&self) -> String {
        let program = self.program.clone().unwrap_or_else(default_shell);
        program
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&program)
            .trim_end_matches(".exe")
            .to_owned()
    }
}

/// Shell de l'utilisateur : `$SHELL`, sinon `/bin/sh` ; PowerShell sous Windows.
pub fn default_shell() -> String {
    if cfg!(windows) {
        "powershell".into()
    } else {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into())
    }
}

fn window_size(cols: u16, rows: u16) -> WindowSize {
    WindowSize {
        num_lines: rows.max(1),
        num_cols: cols.max(1),
        cell_width: 1,
        cell_height: 1,
    }
}

/// Shell local ouvert ; le fermer (le lâcher) envoie SIGHUP au shell et à son groupe.
pub struct LocalShell {
    /// `Option` : [`LocalShell::close`] le lâche dans un fil (attendre le processus bloque).
    pty: Option<Pty>,
    #[cfg(unix)]
    rx: tokio::net::unix::pipe::Receiver,
    #[cfg(unix)]
    tx: tokio::net::unix::pipe::Sender,
    /// La sortie est finie : il ne reste qu'à lire le code de sortie.
    ended: bool,
    exited: bool,
    /// Code de sortie déjà lu (Windows : vu pendant la lecture).
    status: Option<Option<i32>>,
}

impl LocalShell {
    pub fn spawn(spec: &LocalSpec, cols: u16, rows: u16) -> io::Result<Self> {
        let shell = match &spec.program {
            Some(program) => Some(tty::Shell::new(program.clone(), spec.args.clone())),
            // Linux : shell de connexion (`-l`), comme un terminal ouvert depuis le bureau.
            // macOS : `alacritty_terminal` passe déjà par `login` ; Windows : son défaut.
            None if cfg!(target_os = "linux") => {
                Some(tty::Shell::new(default_shell(), vec!["-l".into()]))
            }
            None if cfg!(windows) => Some(tty::Shell::new(default_shell(), Vec::new())),
            None => None,
        };
        let options = Options {
            shell,
            working_directory: spec.cwd.clone(),
            drain_on_exit: true,
            env: HashMap::from([
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
                ("TERM_PROGRAM".into(), "SSHRUST".into()),
            ]),
            #[cfg(windows)]
            escape_args: true,
        };
        #[cfg(windows)]
        let pty = match tty::new(&options, window_size(cols, rows), 0) {
            Ok(pty) => pty,
            // PowerShell absent (Windows allégé) : `cmd.exe`.
            Err(_) if spec.program.is_none() => tty::new(
                &Options {
                    shell: Some(tty::Shell::new("cmd.exe".into(), Vec::new())),
                    ..options
                },
                window_size(cols, rows),
                0,
            )?,
            Err(e) => return Err(e),
        };
        #[cfg(not(windows))]
        let mut pty = tty::new(&options, window_size(cols, rows), 0)?;
        #[cfg(unix)]
        let (rx, tx) = {
            use tokio::net::unix::pipe;
            (
                pipe::Receiver::from_file_unchecked(pty.reader().try_clone()?)?,
                pipe::Sender::from_file_unchecked(pty.writer().try_clone()?)?,
            )
        };
        Ok(Self {
            pty: Some(pty),
            #[cfg(unix)]
            rx,
            #[cfg(unix)]
            tx,
            ended: false,
            exited: false,
            status: None,
        })
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        if let Some(pty) = &mut self.pty {
            pty.on_resize(window_size(cols, rows));
        }
    }

    /// Écrit tout ; attend si le PTY est plein.
    pub async fn write(&mut self, #[allow(unused_mut)] mut bytes: &[u8]) -> io::Result<()> {
        #[cfg(unix)]
        {
            use tokio::io::AsyncWriteExt;
            self.tx.write_all(bytes).await
        }
        #[cfg(not(unix))]
        while !bytes.is_empty() {
            {
                let Some(pty) = &mut self.pty else {
                    return Err(io::ErrorKind::BrokenPipe.into());
                };
                match pty.writer().write(bytes) {
                    // Le tuyau de ConPTY est plein : `Ok(0)`, pas `WouldBlock`.
                    Ok(0) => tokio::time::sleep(Duration::from_millis(4)).await,
                    Ok(n) => bytes = &bytes[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        tokio::time::sleep(Duration::from_millis(4)).await;
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        #[cfg(not(unix))]
        Ok(())
    }

    /// Prochain événement ; `None` après [`LocalEvent::Exited`]. Annulable (`select!`).
    pub async fn next(&mut self) -> Option<LocalEvent> {
        if self.exited {
            return None;
        }
        if !self.ended {
            match self.read().await {
                Ok(bytes) if !bytes.is_empty() => return Some(LocalEvent::Output(bytes)),
                // Fin de la sortie : 0 octet, ou EIO sous Linux quand le shell est parti.
                _ => self.ended = true,
            }
        }
        // Le code de sortie arrive par SIGCHLD juste après la fin de la sortie.
        let mut status = self.status.take().flatten();
        for _ in 0..if self.ended && status.is_some() {
            0
        } else {
            100
        } {
            match self.pty.as_mut().and_then(EventedPty::next_child_event) {
                Some(ChildEvent::Exited(code)) => {
                    status = code.and_then(|c| c.code());
                    break;
                }
                None => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
        self.exited = true;
        Some(LocalEvent::Exited(status))
    }

    /// Ce qui est arrivé, jusqu'à [`OUTPUT_BATCH`] (regroupement de l'étape 26) ; vide = fin.
    async fn read(&mut self) -> io::Result<Vec<u8>> {
        let mut buffer = vec![0u8; OUTPUT_BATCH];
        let mut filled = 0;
        loop {
            #[cfg(unix)]
            let read = {
                if filled == 0 {
                    self.rx.readable().await?;
                }
                self.rx.try_read(&mut buffer[filled..])
            };
            #[cfg(not(unix))]
            let read = match &mut self.pty {
                Some(pty) => pty.reader().read(&mut buffer[filled..]),
                None => Ok(0),
            };
            match read {
                #[cfg(unix)]
                Ok(0) => break,
                // Windows : `Ok(0)` = rien pour l'instant (jamais `WouldBlock`) ; la fin
                // se voit à l'événement de l'enfant, puis ce qui reste est lu.
                #[cfg(not(unix))]
                Ok(0) => {
                    if filled > 0 {
                        break;
                    }
                    if self.status.is_some() {
                        return Ok(Vec::new());
                    }
                    if let Some(pty) = &mut self.pty
                        && let Some(ChildEvent::Exited(code)) = pty.next_child_event()
                    {
                        self.status = Some(code.and_then(|c| c.code()));
                        // Laisser au fil de lecture le temps de vider la dernière sortie.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    tokio::time::sleep(Duration::from_millis(4)).await;
                }
                Ok(n) => {
                    filled += n;
                    if filled == buffer.len() {
                        break;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if filled > 0 {
                        break;
                    }
                    #[cfg(not(unix))]
                    {
                        // ConPTY ne ferme pas sa sortie quand le shell finit : on regarde.
                        if let Some(pty) = &mut self.pty
                            && let Some(ChildEvent::Exited(code)) = pty.next_child_event()
                        {
                            self.status = Some(code.and_then(|c| c.code()));
                            return Ok(Vec::new());
                        }
                        tokio::time::sleep(Duration::from_millis(4)).await;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if filled > 0 => {
                    let _ = e;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        buffer.truncate(filled);
        Ok(buffer)
    }

    /// Arrête le shell (SIGHUP à son groupe) et attend sa fin, hors du fil appelant.
    pub fn close(mut self) {
        if let Some(pty) = self.pty.take() {
            std::thread::spawn(move || drop(pty));
        }
    }
}

impl Drop for LocalShell {
    fn drop(&mut self) {
        if let Some(pty) = self.pty.take() {
            std::thread::spawn(move || drop(pty));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    async fn until(shell: &mut LocalShell, needle: &str) -> String {
        let mut seen = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !seen.contains(needle) {
            match tokio::time::timeout_at(deadline, shell.next()).await {
                Ok(Some(LocalEvent::Output(bytes))) => {
                    seen.push_str(&String::from_utf8_lossy(&bytes))
                }
                other => panic!("{needle:?} jamais vu ({other:?}) : {seen}"),
            }
        }
        seen
    }

    #[tokio::test]
    async fn a_local_shell_runs_resizes_and_reports_its_exit_code() {
        let spec = LocalSpec {
            program: Some("/bin/sh".into()),
            args: Vec::new(),
            cwd: Some(std::env::temp_dir()),
        };
        let mut shell = LocalShell::spawn(&spec, 100, 30).unwrap();
        shell
            .write(b"stty size; echo \"T=$TERM\"; pwd\n")
            .await
            .unwrap();
        // L'écho de la commande contient `T=$TERM` : attendre le résultat lui-même.
        let seen = until(&mut shell, "T=xterm-256color").await;
        assert!(seen.contains("30 100"), "{seen}");
        shell.resize(120, 40);
        shell.write(b"stty size\n").await.unwrap();
        until(&mut shell, "40 120").await;
        shell.write(b"exit 7\n").await.unwrap();
        loop {
            match tokio::time::timeout(Duration::from_secs(20), shell.next()).await {
                Ok(Some(LocalEvent::Output(_))) => {}
                Ok(Some(LocalEvent::Exited(code))) => {
                    assert_eq!(code, Some(7));
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(shell.next().await, None);
    }

    #[test]
    fn the_settings_line_is_split_and_named() {
        let spec = LocalSpec::from_command_line("  /usr/bin/zsh -l ", None);
        assert_eq!(spec.program.as_deref(), Some("/usr/bin/zsh"));
        assert_eq!(spec.args, ["-l"]);
        assert_eq!(spec.shell_name(), "zsh");
        assert_eq!(LocalSpec::from_command_line("", None).program, None);
        let windows = LocalSpec::from_command_line(r"C:\Windows\System32\cmd.exe", None);
        assert_eq!(windows.shell_name(), "cmd");
    }
}
