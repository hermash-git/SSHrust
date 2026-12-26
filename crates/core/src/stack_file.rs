//! Files of a compose stack (`compose.yaml`, `.env`) read and written over SSH with `sh` and
//! `cat`: nothing to install, and the same `sudo` as Docker when the user cannot open them.
//!
//! WHICH files may be opened is decided by the caller (the app asks `docker compose ls`). A
//! write keeps the file itself (owner, rights, links): the new text is sent whole to a
//! temporary file and counted first, then copied into place; the old text is put back if that
//! copy fails.

use sha2::{Digest, Sha256};

use crate::Session;
use crate::docker::{DockerError, DockerRoute, Sudo};
use crate::docker_cli::{CliOutput, is_compose_file, with_sudo};

/// Largest file opened or written (a plugin page holds at most 64 KiB in one text).
pub const MAX_STACK_FILE: usize = 60 * 1024;

/// Why a stack file could not be read or written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileProblem {
    #[error("permission denied or missing folder")]
    Denied,
    /// Refused to this user, and `sudo` asks for a password: the caller may ask the user.
    #[error("permission denied, sudo asks for a password")]
    SudoPassword,
    /// Its folder does not exist: often a path INSIDE the container of the tool that made
    /// the stack.
    #[error("no such folder on this server")]
    Missing,
    #[error("several containers have a file at this path")]
    Ambiguous,
    #[error("not a regular file")]
    NotAFile,
    #[error("too large (60 KiB at most)")]
    TooLarge,
    #[error("not a UTF-8 text")]
    NotText,
    #[error("not one of the files of this stack")]
    NotInStack,
    #[error("the server could not write it, nothing was changed")]
    NotWritten,
    /// The old text could not be put back either: it is in this file on the server.
    #[error("the write failed half way, the previous text is kept in {0}")]
    Damaged(String),
}

/// A stack file as read on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFile {
    pub content: String,
    /// SHA-256 of the bytes, in hexadecimal.
    pub version: String,
}

/// Result of a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// New version.
    Saved(String),
    /// The file is no longer the one that was read: nothing was written.
    Changed,
}

/// What is at the path of a stack file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// A file that can be read, through `sudo` if `true`.
    File(bool),
    /// Its folder exists, not the file.
    NoFile,
    /// Its folder does not exist, or this is not a regular file.
    Nothing,
}

const MISSING: u32 = 43;
const ABSENT: u32 = 44;
const NOT_A_FILE: u32 = 45;
const DENIED: u32 = 46;
const TOO_LARGE: u32 = 47;
const CHANGED: u32 = 48;
const DAMAGED: u32 = 51;

/// First line of the input of [`WRITE`]. If `sudo` did not read its password (a rule without
/// password for this command), the script gets it instead and stops: it never lands in a file.
const MARK: &str = "sshrust-file";

// The scripts hold no quote `'`, backslash nor `!`: they stay one argument in any login shell.
macro_rules! find {
    () => {
        r#"f=$1; d=${f%/*}; if [ -e "$f" ]; then :; elif [ -h "$f" ]; then exit 45; elif [ -x "${d:-/}" ]; then exit 44; else a=$d; until [ -z "$a" ] || [ -e "$a" ]; do a=${a%/*}; done; [ "$a" = "$d" ] && exit 46; [ -x "${a:-/}" ] && exit 43; exit 46; fi; [ -f "$f" ] || exit 45; [ -r "$f" ] || exit 46;"#
    };
}

const PROBE: &str = concat!(find!(), " exit 0");

const READ: &str = concat!(
    find!(),
    r#" [ "$(wc -c < "$f")" -le "$2" ] || exit 47; exec cat < "$f""#
);

const WRITE: &str = r#"umask 077; trap "" HUP; f=$1; d=${f%/*}; d=${d:-/}; IFS= read -r m; [ "$m" = "$4" ] || exit 49; if [ "$3" = new ]; then [ -e "$f" ] && exit 48; [ -h "$f" ] && exit 45; [ -w "$d" ] && [ -x "$d" ] || exit 46; else [ -f "$f" ] || exit 48; [ -r "$f" ] && [ -w "$f" ] || exit 46; fi; t=$(mktemp) || exit 49; b=$(mktemp) || { rm -f "$t"; exit 49; }; cat > "$t"; [ "$(wc -c < "$t")" -eq "$2" ] || { rm -f "$t" "$b"; exit 49; }; if [ "$3" = new ]; then if cat < "$t" > "$f"; then chown "$(stat -c %u:%g "$d" 2>/dev/null)" "$f" 2>/dev/null; rm -f "$t" "$b"; exit 0; fi; rm -f "$f" "$t" "$b"; exit 49; fi; cat < "$f" > "$b" || { rm -f "$t" "$b"; exit 49; }; if cat < "$t" > "$f"; then rm -f "$t" "$b"; exit 0; fi; rm -f "$t"; if cat < "$b" > "$f"; then rm -f "$b"; exit 49; fi; echo "$b"; exit 51"#;

fn version(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Problem told by the status of a script (`None`: success).
fn problem(out: &CliOutput) -> Option<FileProblem> {
    Some(match out.status {
        Some(0) => return None,
        Some(MISSING) => FileProblem::Missing,
        Some(NOT_A_FILE) => FileProblem::NotAFile,
        Some(DENIED) => FileProblem::Denied,
        Some(TOO_LARGE) => FileProblem::TooLarge,
        Some(DAMAGED) => FileProblem::Damaged(
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect(),
        ),
        _ => FileProblem::NotWritten,
    })
}

impl Session {
    /// Runs a script as the user; if the file is refused, again with the `sudo` of the route,
    /// or with a `sudo` that asks no password ([`FileProblem::SudoPassword`] if it does).
    /// `true`: `sudo` was used.
    async fn file_script(
        &self,
        route: &DockerRoute,
        script: &str,
        args: &[&str],
        input: &[u8],
    ) -> Result<(CliOutput, bool), DockerError> {
        let words: Vec<String> = ["-c", script, "sshrust"]
            .iter()
            .chain(args)
            .map(|w| (*w).to_owned())
            .collect();
        let max = MAX_STACK_FILE + 1;
        let own = self
            .run_command(None, with_sudo(None, "sh", &words), input, max, &mut |_| {})
            .await?;
        if own.status != Some(DENIED) {
            return Ok((own, false));
        }
        let sudo = match route {
            DockerRoute::Command(Some(sudo)) => sudo,
            _ => &Sudo::NoPassword,
        };
        let command = with_sudo(Some(sudo), "sh", &words);
        match self
            .run_command(Some(sudo), command, input, max, &mut |_| {})
            .await
        {
            // Without `sudo` at all, the shell answers 127 (126: not allowed).
            Ok(out) if !matches!(out.status, Some(1 | 126 | 127) | None) => Ok((out, true)),
            Err(DockerError::SudoPasswordNeeded) => Err(FileProblem::SudoPassword.into()),
            Ok(_) | Err(DockerError::SudoRefused(_)) => Ok((own, false)),
            Err(e) => Err(e),
        }
    }

    /// Tries a `sudo` for the stack files (the password, if any, was just typed).
    pub async fn check_file_sudo(&self, sudo: &Sudo) -> Result<(), DockerError> {
        let command = with_sudo(Some(sudo), "sh", &["-c".to_owned(), ":".to_owned()]);
        let out = self
            .run_command(Some(sudo), command, &[], 4096, &mut |_| {})
            .await?;
        match out.status {
            Some(0) => Ok(()),
            _ => Err(DockerError::CommandFailed(
                String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(300)
                    .collect(),
            )),
        }
    }

    /// Looks for a stack file without reading it.
    pub async fn probe_stack_file(
        &self,
        route: &DockerRoute,
        path: &str,
    ) -> Result<Probe, DockerError> {
        if !is_compose_file(path) {
            return Err(DockerError::Invalid("invalid stack file path"));
        }
        let (out, sudo) = self.file_script(route, PROBE, &[path], &[]).await?;
        Ok(match out.status {
            Some(0) => Probe::File(sudo),
            Some(ABSENT) => Probe::NoFile,
            Some(MISSING | NOT_A_FILE) => Probe::Nothing,
            _ => return Err(FileProblem::Denied.into()),
        })
    }

    /// Reads a stack file; `None` if it does not exist (its folder does).
    pub async fn read_stack_file(
        &self,
        route: &DockerRoute,
        path: &str,
    ) -> Result<Option<StackFile>, DockerError> {
        if !is_compose_file(path) {
            return Err(DockerError::Invalid("invalid stack file path"));
        }
        let max = MAX_STACK_FILE.to_string();
        let (out, _) = self.file_script(route, READ, &[path, &max], &[]).await?;
        if out.status == Some(ABSENT) {
            return Ok(None);
        }
        if let Some(problem) = problem(&out) {
            return Err(match problem {
                FileProblem::NotWritten => FileProblem::Denied,
                other => other,
            }
            .into());
        }
        if out.truncated {
            return Err(FileProblem::TooLarge.into());
        }
        let version = version(&out.stdout);
        let content = String::from_utf8(out.stdout).map_err(|_| FileProblem::NotText)?;
        if content.contains('\0') {
            return Err(FileProblem::NotText.into());
        }
        Ok(Some(StackFile { content, version }))
    }

    /// Writes a stack file only if it is still at version `expected` (`None`: it must not
    /// exist yet; it is then created for its owner alone).
    pub async fn write_stack_file(
        &self,
        route: &DockerRoute,
        path: &str,
        content: &str,
        expected: Option<&str>,
    ) -> Result<Written, DockerError> {
        if content.len() > MAX_STACK_FILE {
            return Err(FileProblem::TooLarge.into());
        }
        if content.contains('\0') {
            return Err(FileProblem::NotText.into());
        }
        let current = match self.read_stack_file(route, path).await {
            Ok(current) => current,
            // Grown or turned into something else since it was read.
            Err(DockerError::File(
                FileProblem::TooLarge | FileProblem::NotText | FileProblem::NotAFile,
            )) if expected.is_some() => return Ok(Written::Changed),
            Err(e) => return Err(e),
        };
        if current.as_ref().map(|c| c.version.as_str()) != expected {
            return Ok(Written::Changed);
        }
        let mode = if current.is_some() { "old" } else { "new" };
        let mut input = format!("{MARK}\n").into_bytes();
        input.extend_from_slice(content.as_bytes());
        let size = content.len().to_string();
        let (out, _) = self
            .file_script(route, WRITE, &[path, &size, mode, MARK], &input)
            .await?;
        if out.status == Some(CHANGED) {
            return Ok(Written::Changed);
        }
        match problem(&out) {
            Some(problem) => Err(problem.into()),
            None => Ok(Written::Saved(version(content.as_bytes()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_stay_one_argument_in_any_shell() {
        for script in [PROBE, READ, WRITE] {
            assert!(!script.contains(['\'', '\\', '!', '\n']), "{script}");
        }
        assert_eq!(
            version(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
