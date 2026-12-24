//! The `docker` command run over SSH for what the API does not offer: `docker compose`
//! (closed list of actions) and the command of a "shell in the container" tab.
//!
//! Nothing a plugin gives reaches a shell unchecked: names are checked against a strict
//! pattern, paths must be absolute without control characters, and every argument is quoted
//! by SSHRUST.

use std::time::Duration;

use russh::ChannelMsg;
use tokio::io::AsyncWriteExt;
use zeroize::Zeroizing;

use crate::Session;
use crate::docker::{DockerError, DockerRoute, Sudo};

/// Most compose files given for one project.
pub const MAX_COMPOSE_FILES: usize = 8;
/// Longest compose file path.
const MAX_PATH: usize = 1024;
/// Longest project or container name.
const MAX_NAME: usize = 128;
/// A `docker compose` command that runs longer is stopped (a `pull` can be slow).
pub const CLI_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// `docker compose` actions a plugin may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeAction {
    /// `compose ls --all --format json`.
    Ls,
    /// `compose up -d`.
    Up,
    Down,
    Restart,
    Pull,
}

/// Output of a `docker` command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliOutput {
    /// Exit status (`None` if the server did not send one).
    pub status: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Output cut at the limit.
    pub truncated: bool,
}

/// Quotes one argument for a POSIX shell: `'…'`, a `'` becoming `'\''`.
pub fn shell_quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Compose project name, as Docker accepts it: `[a-z0-9][a-z0-9_-]*`.
pub fn is_project_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_NAME
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Container id or name: `[A-Za-z0-9][A-Za-z0-9_.-]*`.
pub fn is_container_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_NAME
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// What to show of a container: a full 64-digit id is cut to 12, like `docker ps`.
pub fn short_container(name: &str) -> &str {
    if name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
        &name[..12]
    } else {
        name
    }
}

/// Absolute path without control characters.
fn is_compose_file(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.chars().any(char::is_control)
}

/// Arguments of `docker compose` for an action (checked).
pub fn compose_args(
    action: ComposeAction,
    project: Option<&str>,
    files: &[String],
) -> Result<Vec<String>, DockerError> {
    let mut args = vec!["compose".to_owned()];
    if action == ComposeAction::Ls {
        if project.is_some() || !files.is_empty() {
            return Err(DockerError::Invalid("`ls` takes no project and no file"));
        }
        args.extend(["ls", "--all", "--format", "json"].map(str::to_owned));
        return Ok(args);
    }
    let project = project.ok_or(DockerError::Invalid("a compose project is needed"))?;
    if !is_project_name(project) {
        return Err(DockerError::Invalid("invalid compose project name"));
    }
    if files.len() > MAX_COMPOSE_FILES {
        return Err(DockerError::Invalid("too many compose files"));
    }
    if !files.iter().all(|f| is_compose_file(f)) {
        return Err(DockerError::Invalid(
            "compose files must be absolute paths without control characters",
        ));
    }
    args.extend(["-p".to_owned(), project.to_owned()]);
    for file in files {
        args.extend(["-f".to_owned(), file.clone()]);
    }
    let words: &[&str] = match action {
        ComposeAction::Ls => unreachable!(),
        ComposeAction::Up => &["up", "-d"],
        ComposeAction::Down => &["down"],
        ComposeAction::Restart => &["restart"],
        ComposeAction::Pull => &["pull"],
    };
    args.extend(words.iter().map(|w| (*w).to_owned()));
    Ok(args)
}

/// `docker` with every argument quoted, through `sudo` as the route says. The password, if
/// any, is NOT in the command: it is written on stdin.
pub fn cli_command(route: &DockerRoute, args: &[String]) -> String {
    let prefix = match route {
        DockerRoute::Socket(_) | DockerRoute::Command(None) => "docker",
        DockerRoute::Command(Some(Sudo::NoPassword)) => "sudo -n docker",
        DockerRoute::Command(Some(Sudo::Password(_))) => "sudo -k -S -p '' docker",
    };
    let mut command = prefix.to_owned();
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    command
}

/// Command of a "shell in the container" tab: bash if the container has it, else sh. When the
/// host reaches Docker through `sudo` (`sudo` true), plain `sudo`: it asks its password IN the terminal (SSHRUST's password bar
/// can type it), never on SSHRUST's behalf.
pub fn shell_command(sudo: bool, container: &str) -> Result<String, DockerError> {
    if !is_container_name(container) {
        return Err(DockerError::Invalid("invalid container name"));
    }
    let docker = if sudo { "sudo docker" } else { "docker" };
    Ok(format!(
        "{docker} exec -it {} sh -c {}",
        shell_quote(container),
        shell_quote("command -v bash >/dev/null 2>&1 && exec bash || exec sh"),
    ))
}

impl Session {
    /// Runs `docker <args>` (quoted) and gathers its output, at most `max` bytes for each of
    /// stdout and stderr. A failing command is NOT an error: its status and output are
    /// returned; only a refused channel, a sudo refusal or the timeout are.
    pub async fn docker_cli(
        &self,
        route: &DockerRoute,
        args: &[String],
        max: usize,
    ) -> Result<CliOutput, DockerError> {
        let command = cli_command(route, args);
        let channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(|_| DockerError::CommandRefused)?;
        channel
            .exec(true, command)
            .await
            .map_err(|_| DockerError::CommandRefused)?;
        let (mut read, write) = channel.split();
        {
            let mut stdin = write.make_writer();
            if let DockerRoute::Command(Some(Sudo::Password(password))) = route {
                let mut line = Zeroizing::new(password.as_bytes().to_vec());
                line.push(b'\n');
                stdin.write_all(&line).await?;
                stdin.flush().await?;
            }
        }
        let _ = write.eof().await;
        let mut out = CliOutput::default();
        let read_all = async {
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        keep(&mut out.stdout, &data, max, &mut out.truncated)
                    }
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        keep(&mut out.stderr, &data, max, &mut out.truncated)
                    }
                    ChannelMsg::ExitStatus { exit_status } => out.status = Some(exit_status),
                    ChannelMsg::Failure => return Err(DockerError::CommandRefused),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok(())
        };
        let result = tokio::time::timeout(CLI_TIMEOUT, read_all).await;
        let _ = write.close().await;
        match result {
            Err(_) => return Err(DockerError::CommandFailed("timed out".into())),
            Ok(Err(e)) => return Err(e),
            Ok(Ok(())) => {}
        }
        if out.status != Some(0) && matches!(route, DockerRoute::Command(Some(_))) {
            let lower = String::from_utf8_lossy(&out.stderr).to_lowercase();
            if lower.contains("a password is required") {
                return Err(DockerError::SudoPasswordNeeded);
            }
            if lower.contains("incorrect password")
                || lower.contains("sorry, try again")
                || lower.contains("not in the sudoers")
                || lower.contains("not allowed to execute")
            {
                let first = lower.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                return Err(DockerError::SudoRefused(first.chars().take(300).collect()));
            }
        }
        Ok(out)
    }
}

fn keep(buf: &mut Vec<u8>, data: &[u8], max: usize, truncated: &mut bool) {
    let room = max.saturating_sub(buf.len());
    if data.len() > room {
        *truncated = true;
    }
    buf.extend_from_slice(&data[..data.len().min(room)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_and_quoted() {
        assert_eq!(shell_quote("a'b"), r"'a'\''b'");
        assert_eq!(
            compose_args(ComposeAction::Ls, None, &[])
                .unwrap()
                .join(" "),
            "compose ls --all --format json"
        );
        let files = vec!["/srv/app/compose.yml".to_owned()];
        assert_eq!(
            compose_args(ComposeAction::Up, Some("web-1"), &files)
                .unwrap()
                .join(" "),
            "compose -p web-1 -f /srv/app/compose.yml up -d"
        );
        // Booby-trapped names and paths never reach a shell.
        for bad in ["; rm -rf /", "Web", "-p", "", "a b", "$(id)"] {
            assert!(
                compose_args(ComposeAction::Down, Some(bad), &[]).is_err(),
                "{bad}"
            );
        }
        for bad in ["relative.yml", "/a\nb", "/a\0b"] {
            let files = vec![bad.to_owned()];
            assert!(
                compose_args(ComposeAction::Pull, Some("p"), &files).is_err(),
                "{bad:?}"
            );
        }
        assert!(compose_args(ComposeAction::Ls, Some("p"), &[]).is_err());
        assert!(compose_args(ComposeAction::Restart, None, &[]).is_err());
        let many = vec!["/a.yml".to_owned(); MAX_COMPOSE_FILES + 1];
        assert!(compose_args(ComposeAction::Up, Some("p"), &many).is_err());
        // A path with a quote stays one quoted argument.
        let files = vec!["/srv/it's/compose.yml".to_owned()];
        let args = compose_args(ComposeAction::Down, Some("p"), &files).unwrap();
        assert_eq!(
            cli_command(&DockerRoute::Command(None), &args),
            r"docker 'compose' '-p' 'p' '-f' '/srv/it'\''s/compose.yml' 'down'"
        );
        let sudo = DockerRoute::Command(Some(Sudo::Password(Zeroizing::new("secret".into()))));
        let command = cli_command(&sudo, &args);
        assert!(command.starts_with("sudo -k -S -p '' docker "));
        assert!(!command.contains("secret"));
    }

    #[test]
    fn the_shell_command_takes_bash_or_sh_and_sudo_on_a_sudo_route() {
        let plain = shell_command(false, "web_1").unwrap();
        assert_eq!(
            plain,
            "docker exec -it 'web_1' sh -c 'command -v bash >/dev/null 2>&1 && exec bash || exec sh'"
        );
        let sudo = shell_command(true, "abc").unwrap();
        assert!(sudo.starts_with("sudo docker exec -it 'abc' "));
        assert_eq!(short_container(&"ab".repeat(32)), "abababababab");
        assert_eq!(short_container("web"), "web");
        for bad in ["; id", "-u", "", "a b", "a'b"] {
            assert!(shell_command(false, bad).is_err(), "{bad}");
        }
    }
}
