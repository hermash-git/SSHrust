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
    /// `compose config -q`: checks the files and prints only the errors (the resolved file
    /// would hold the values of `.env`).
    Config,
}

/// Options of `compose up` a plugin may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpOption {
    PullAlways,
    Build,
    ForceRecreate,
    RemoveOrphans,
}

impl UpOption {
    fn words(self) -> &'static [&'static str] {
        match self {
            Self::PullAlways => &["--pull", "always"],
            Self::Build => &["--build"],
            Self::ForceRecreate => &["--force-recreate"],
            Self::RemoveOrphans => &["--remove-orphans"],
        }
    }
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
pub(crate) fn is_compose_file(path: &str) -> bool {
    path.starts_with('/') && path.len() <= MAX_PATH && !path.chars().any(char::is_control)
}

/// Folder of an absolute path.
pub fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((folder, _)) => folder,
    }
}

/// Arguments of `docker compose` for an action (checked). `draft`: with `config`, the one of
/// `files` whose text is given on stdin instead of being read on the server.
pub fn compose_args(
    action: ComposeAction,
    project: Option<&str>,
    files: &[String],
    options: &[UpOption],
    draft: Option<&str>,
) -> Result<Vec<String>, DockerError> {
    if !options.is_empty() && action != ComposeAction::Up {
        return Err(DockerError::Invalid("options are for `up` only"));
    }
    if draft.is_some() && action != ComposeAction::Config {
        return Err(DockerError::Invalid("a draft is for `config` only"));
    }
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
    if let Some(draft) = draft {
        if files.iter().filter(|f| *f == draft).count() != 1 {
            return Err(DockerError::Invalid("the draft must be one of the files"));
        }
        // Read from stdin, a file has no folder: relative paths and `.env` would be lost.
        args.extend([
            "--project-directory".to_owned(),
            parent(&files[0]).to_owned(),
        ]);
    }
    for file in files {
        let file = if draft == Some(file) { "-" } else { file };
        args.extend(["-f".to_owned(), file.to_owned()]);
    }
    let words: &[&str] = match action {
        ComposeAction::Ls => unreachable!(),
        ComposeAction::Up => &["up", "-d"],
        ComposeAction::Down => &["down"],
        ComposeAction::Restart => &["restart"],
        ComposeAction::Pull => &["pull"],
        ComposeAction::Config => &["config", "-q"],
    };
    let mut used: Vec<UpOption> = Vec::new();
    for option in options {
        if !used.contains(option) {
            used.push(*option);
        }
    }
    let words = words.iter().chain(used.iter().flat_map(|o| o.words()));
    args.extend(words.map(|w| (*w).to_owned()));
    Ok(args)
}

/// `docker` with every argument quoted, through `sudo` as the route says. The password, if
/// any, is NOT in the command: it is written on stdin.
pub fn cli_command(route: &DockerRoute, args: &[String]) -> String {
    let sudo = match route {
        DockerRoute::Socket(_) => None,
        DockerRoute::Command(sudo) => sudo.as_ref(),
    };
    with_sudo(sudo, "docker", args)
}

/// `program` (a fixed word) and its quoted arguments, through `sudo` if asked.
pub(crate) fn with_sudo(sudo: Option<&Sudo>, program: &str, args: &[String]) -> String {
    let mut command = match sudo {
        None => String::new(),
        Some(Sudo::NoPassword) => "sudo -n ".to_owned(),
        Some(Sudo::Password(_)) => "sudo -k -S -p '' ".to_owned(),
    };
    command.push_str(program);
    for arg in args {
        command.push(' ');
        command.push_str(&shell_quote(arg));
    }
    command
}

/// The password, if `sudo` did not read it (a rule without password for this very command),
/// would be read by the command as the start of its input and could come back in an error.
fn hide(out: &mut Vec<u8>, password: &str) {
    if password.is_empty() || out.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(out);
    if text.contains(password) {
        *out = text.replace(password, "•••").into_bytes();
    }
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
        self.docker_cli_with(route, args, &[], max, &mut |_| {})
            .await
    }

    /// Same as [`Session::docker_cli`], with `input` given on stdin and every piece of
    /// output (stdout and stderr, in order) handed to `live` as it arrives.
    pub async fn docker_cli_with(
        &self,
        route: &DockerRoute,
        args: &[String],
        input: &[u8],
        max: usize,
        live: &mut (dyn FnMut(&[u8]) + Send),
    ) -> Result<CliOutput, DockerError> {
        let sudo = match route {
            DockerRoute::Socket(_) => None,
            DockerRoute::Command(sudo) => sudo.as_ref(),
        };
        self.run_command(sudo, cli_command(route, args), input, max, live)
            .await
    }

    /// Runs a command already quoted. `sudo` says how it was prefixed: its password goes on
    /// the first line of stdin, before `input`.
    pub(crate) async fn run_command(
        &self,
        sudo: Option<&Sudo>,
        command: String,
        input: &[u8],
        max: usize,
        live: &mut (dyn FnMut(&[u8]) + Send),
    ) -> Result<CliOutput, DockerError> {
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
            if let Some(Sudo::Password(password)) = sudo {
                let mut line = Zeroizing::new(password.as_bytes().to_vec());
                line.push(b'\n');
                stdin.write_all(&line).await?;
                stdin.flush().await?;
            }
            // A command that stops before reading everything is judged on its status.
            if !input.is_empty() && stdin.write_all(input).await.is_ok() {
                let _ = stdin.flush().await;
            }
        }
        let _ = write.eof().await;
        let mut out = CliOutput::default();
        let read_all = async {
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        live(&data);
                        keep(&mut out.stdout, &data, max, &mut out.truncated)
                    }
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        live(&data);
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
        if !input.is_empty()
            && let Some(Sudo::Password(password)) = sudo
        {
            hide(&mut out.stdout, password);
            hide(&mut out.stderr, password);
        }
        if out.status != Some(0) && sudo.is_some() {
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
            compose_args(ComposeAction::Ls, None, &[], &[], None)
                .unwrap()
                .join(" "),
            "compose ls --all --format json"
        );
        let files = vec!["/srv/app/compose.yml".to_owned()];
        assert_eq!(
            compose_args(ComposeAction::Up, Some("web-1"), &files, &[], None)
                .unwrap()
                .join(" "),
            "compose -p web-1 -f /srv/app/compose.yml up -d"
        );
        // Booby-trapped names and paths never reach a shell.
        for bad in ["; rm -rf /", "Web", "-p", "", "a b", "$(id)"] {
            assert!(
                compose_args(ComposeAction::Down, Some(bad), &[], &[], None).is_err(),
                "{bad}"
            );
        }
        for bad in ["relative.yml", "/a\nb", "/a\0b"] {
            let files = vec![bad.to_owned()];
            assert!(
                compose_args(ComposeAction::Pull, Some("p"), &files, &[], None).is_err(),
                "{bad:?}"
            );
        }
        assert!(compose_args(ComposeAction::Ls, Some("p"), &[], &[], None).is_err());
        assert!(compose_args(ComposeAction::Restart, None, &[], &[], None).is_err());
        let many = vec!["/a.yml".to_owned(); MAX_COMPOSE_FILES + 1];
        assert!(compose_args(ComposeAction::Up, Some("p"), &many, &[], None).is_err());
        // A path with a quote stays one quoted argument.
        let files = vec!["/srv/it's/compose.yml".to_owned()];
        let args = compose_args(ComposeAction::Down, Some("p"), &files, &[], None).unwrap();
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
    fn up_options_and_drafts_are_a_closed_list() {
        let files = vec![
            "/srv/web/compose.yml".to_owned(),
            "/srv/web/prod.yml".to_owned(),
        ];
        let up = |options: &[UpOption]| {
            compose_args(ComposeAction::Up, Some("web"), &files[..1], options, None)
                .unwrap()
                .join(" ")
        };
        assert_eq!(
            up(&[
                UpOption::PullAlways,
                UpOption::RemoveOrphans,
                UpOption::PullAlways
            ]),
            "compose -p web -f /srv/web/compose.yml up -d --pull always --remove-orphans"
        );
        let config = |draft: &str| {
            compose_args(ComposeAction::Config, Some("web"), &files, &[], Some(draft))
        };
        assert_eq!(
            config("/srv/web/prod.yml").unwrap().join(" "),
            "compose -p web --project-directory /srv/web -f /srv/web/compose.yml -f - config -q"
        );
        assert!(config("/etc/passwd").is_err());
        let build = [UpOption::Build];
        assert!(compose_args(ComposeAction::Down, Some("web"), &files, &build, None).is_err());
        let draft = Some("/srv/web/prod.yml");
        assert!(compose_args(ComposeAction::Up, Some("web"), &files, &[], draft).is_err());
        assert_eq!(parent("/compose.yml"), "/");
    }

    #[test]
    fn a_password_never_comes_back_in_the_output() {
        let mut out = b"yaml: line 1: hunter2 found".to_vec();
        hide(&mut out, "hunter2");
        assert!(!String::from_utf8(out).unwrap().contains("hunter2"));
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
