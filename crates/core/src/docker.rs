//! Docker Engine API through the SSH connection (step 28): SSHRUST opens a
//! `direct-streamlocal` channel to the Docker socket of the server and speaks HTTP/1.1 on it.
//! Nothing is installed on the server; the SSH session, its host key and its authentication
//! are the usual ones.
//!
//! When the server refuses the socket (`AllowStreamLocalForwarding no`, missing socket),
//! the same API goes through `docker system dial-stdio` run over SSH (Docker 18.09+), with
//! `sudo` only when the user said so; the sudo password is written to `sudo -S` and
//! never logged.
//!
//! One channel per request (`Connection: close`). Bodies framed by `Content-Length`,
//! `chunked` or the end of the channel; Docker's multiplexed log streams are split back into
//! plain bytes.

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use russh::ChannelMsg;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use crate::Session;

/// Default socket of the Docker daemon.
pub const DEFAULT_SOCKET: &str = "/var/run/docker.sock";
/// Largest request body a plugin may send.
pub const MAX_REQUEST_BODY: usize = 1024 * 1024;
/// Largest status line + headers accepted from the daemon.
const MAX_HEADERS: usize = 64 * 1024;
/// Largest path accepted.
const MAX_PATH: usize = 2048;

/// Command that carries the API over stdin/stdout.
const DIAL_STDIO: &str = "docker system dial-stdio";
/// Error output of the command kept to explain a failure.
const MAX_STDERR: usize = 4096;
/// Wait for the end of a failed command (to read why it failed).
const END_WAIT: Duration = Duration::from_secs(3);

/// How SSHRUST reaches the Docker daemon of a server.
#[derive(Clone, PartialEq, Eq)]
pub enum DockerRoute {
    /// `direct-streamlocal` channel to this socket.
    Socket(String),
    /// `docker system dial-stdio` run over SSH, through `sudo` if given.
    Command(Option<Sudo>),
}

/// How `sudo` is used in front of the command.
#[derive(Clone, PartialEq, Eq)]
pub enum Sudo {
    /// `sudo -n`: works only without a password (NOPASSWD or a recent password).
    NoPassword,
    /// `sudo -k -S -p ''`: the password is always asked, and read from the first line.
    Password(Zeroizing<String>),
}

impl std::fmt::Debug for DockerRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Socket(socket) => f.debug_tuple("Socket").field(socket).finish(),
            Self::Command(None) => f.write_str("Command"),
            Self::Command(Some(Sudo::NoPassword)) => f.write_str("Command(sudo -n)"),
            // Never the password.
            Self::Command(Some(Sudo::Password(_))) => f.write_str("Command(sudo -S)"),
        }
    }
}

impl DockerRoute {
    /// Command run on the server (`None` for the socket).
    pub fn command(&self) -> Option<&'static str> {
        match self {
            Self::Socket(_) => None,
            Self::Command(None) => Some(DIAL_STDIO),
            Self::Command(Some(Sudo::NoPassword)) => Some("sudo -n docker system dial-stdio"),
            Self::Command(Some(Sudo::Password(_))) => {
                Some("sudo -k -S -p '' docker system dial-stdio")
            }
        }
    }
}

/// Methods a plugin may use.
pub const METHODS: [&str; 5] = ["GET", "POST", "PUT", "DELETE", "HEAD"];

/// Why a Docker request failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DockerError {
    #[error("invalid Docker request: {0}")]
    Invalid(&'static str),
    #[error("the server refused to open the Docker socket {socket}: {reason}")]
    SocketRefused { socket: String, reason: String },
    #[error("invalid answer from the Docker daemon: {0}")]
    Protocol(&'static str),
    #[error("answer of the Docker daemon larger than {0} bytes")]
    TooLarge(usize),
    #[error("Docker connection error: {0}")]
    Io(String),
    #[error("the server refused to run a command for Docker")]
    CommandRefused,
    #[error("`docker system dial-stdio` is not available on the server: {0}")]
    NoDialStdio(String),
    #[error("permission denied by the Docker daemon: {0}")]
    PermissionDenied(String),
    #[error("sudo needs a password")]
    SudoPasswordNeeded,
    #[error("sudo refused the password or the user: {0}")]
    SudoRefused(String),
    #[error("the Docker command failed: {0}")]
    CommandFailed(String),
    #[error("stack file: {0}")]
    File(#[from] crate::stack_file::FileProblem),
}

impl DockerError {
    /// The daemon refuses this user: SSHRUST may offer `sudo`.
    pub fn wants_sudo(&self) -> bool {
        matches!(self, Self::PermissionDenied(_) | Self::SudoPasswordNeeded)
    }
}

impl From<std::io::Error> for DockerError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Answer of a simple request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerReply {
    pub status: u16,
    /// Body (multiplexed streams already split back).
    pub body: Vec<u8>,
}

/// Checks a request from a plugin: known method, absolute path of printable ASCII without
/// spaces, `..` or a fragment, small body. Nothing else ever reaches the HTTP line.
pub fn check_request(method: &str, path: &str, body: Option<&[u8]>) -> Result<(), DockerError> {
    if !METHODS.contains(&method) {
        return Err(DockerError::Invalid("unknown method"));
    }
    if !path.starts_with('/') || path.len() > MAX_PATH {
        return Err(DockerError::Invalid(
            "the path must start with / (2048 characters at most)",
        ));
    }
    if !path.bytes().all(|b| b.is_ascii_graphic()) || path.contains('#') {
        return Err(DockerError::Invalid(
            "the path holds a space, a control or a non-ASCII character",
        ));
    }
    if path.split(['/', '?']).any(|part| part == "..") {
        return Err(DockerError::Invalid("the path holds .."));
    }
    if body.is_some_and(|b| b.len() > MAX_REQUEST_BODY) {
        return Err(DockerError::Invalid("body larger than 1 MiB"));
    }
    Ok(())
}

fn request_bytes(method: &str, path: &str, body: Option<&[u8]>) -> Vec<u8> {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: docker\r\nUser-Agent: SSHRUST\r\nConnection: close\r\n"
    );
    if let Some(body) = body {
        head.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.unwrap_or_default());
    bytes
}

impl Session {
    /// Sends a request to the Docker daemon and reads the whole answer (at most `max` bytes
    /// of body).
    pub async fn docker_request(
        &self,
        route: &DockerRoute,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        max: usize,
    ) -> Result<DockerReply, DockerError> {
        let mut stream = self.docker_open(route, method, path, body).await?;
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await? {
            if out.len() + chunk.len() > max {
                return Err(DockerError::TooLarge(max));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(DockerReply {
            status: stream.status,
            body: out,
        })
    }

    /// Starts a request whose answer comes in pieces (logs with `follow`, stats, progress of
    /// an image download): read them with [`DockerStream::next`]; dropping the stream closes the
    /// channel.
    pub async fn docker_stream(
        &self,
        route: &DockerRoute,
        method: &str,
        path: &str,
    ) -> Result<DockerStream, DockerError> {
        self.docker_open(route, method, path, None).await
    }

    async fn docker_open(
        &self,
        route: &DockerRoute,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<DockerStream, DockerError> {
        check_request(method, path, body)?;
        let socket = match route {
            DockerRoute::Socket(socket) => socket,
            DockerRoute::Command(sudo) => {
                return self
                    .docker_command(route, sudo.as_ref(), method, path, body)
                    .await;
            }
        };
        let channel = self
            .handle
            .channel_open_direct_streamlocal(socket)
            .await
            .map_err(|e| DockerError::SocketRefused {
                socket: socket.to_owned(),
                reason: e.to_string(),
            })?;
        let mut io = channel.into_stream();
        io.write_all(&request_bytes(method, path, body)).await?;
        io.flush().await?;
        DockerStream::start(Box::new(io), method == "HEAD").await
    }

    /// The API through `docker system dial-stdio`: one session channel per request.
    async fn docker_command(
        &self,
        route: &DockerRoute,
        sudo: Option<&Sudo>,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<DockerStream, DockerError> {
        let command = route.command().unwrap_or(DIAL_STDIO);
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
        let mut stdin = write.make_writer();
        let (data_tx, data_rx) = mpsc::channel::<Vec<u8>>(16);
        let (end_tx, end_rx) = oneshot::channel::<CommandEnd>();
        tokio::spawn(async move {
            let mut end = CommandEnd::default();
            while let Some(msg) = read.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        if data_tx.send(data.to_vec()).await.is_err() {
                            break;
                        }
                    }
                    ChannelMsg::ExtendedData { data, ext: 1 } => {
                        let room = MAX_STDERR.saturating_sub(end.stderr.len());
                        end.stderr.extend_from_slice(&data[..data.len().min(room)]);
                    }
                    ChannelMsg::ExitStatus { exit_status } => end.status = Some(exit_status),
                    ChannelMsg::Failure => end.refused = true,
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            drop(data_tx);
            let _ = end_tx.send(end);
        });
        let mut first = Zeroizing::new(Vec::new());
        if let Some(Sudo::Password(password)) = sudo {
            first.extend_from_slice(password.as_bytes());
            first.push(b'\n');
        }
        first.extend_from_slice(&request_bytes(method, path, body));
        stdin.write_all(&first).await?;
        stdin.flush().await?;
        drop(first);
        let output: Box<dyn Io> = Box::new(CommandOutput {
            rx: data_rx,
            buf: Vec::new(),
            pos: 0,
        });
        match DockerStream::start(output, method == "HEAD").await {
            Ok(mut stream) => {
                stream._guard = Some(CloseGuard {
                    _stdin: Box::new(stdin),
                    close: Some(Box::new(move || {
                        tokio::spawn(async move {
                            let _ = write.close().await;
                        });
                    })),
                });
                Ok(stream)
            }
            Err(error) => {
                let _ = write.close().await;
                let end = tokio::time::timeout(END_WAIT, end_rx)
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                Err(end.explain(error))
            }
        }
    }
}

/// How the command ended (only read when it failed).
#[derive(Debug, Default)]
struct CommandEnd {
    stderr: Vec<u8>,
    status: Option<u32>,
    refused: bool,
}

impl CommandEnd {
    /// Turns the error output of `docker` or `sudo` into a typed error.
    fn explain(self, fallback: DockerError) -> DockerError {
        if self.refused {
            return DockerError::CommandRefused;
        }
        let text = String::from_utf8_lossy(&self.stderr);
        let lower = text.to_lowercase();
        let first = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect::<String>();
        if lower.contains("a password is required") {
            DockerError::SudoPasswordNeeded
        } else if lower.contains("incorrect password")
            || lower.contains("sorry, try again")
            || lower.contains("not in the sudoers")
            || lower.contains("not allowed to execute")
        {
            DockerError::SudoRefused(first)
        } else if lower.contains("permission denied") {
            DockerError::PermissionDenied(first)
        } else if self.status == Some(127)
            || lower.contains("command not found")
            || lower.contains("unknown command")
            || lower.contains("is not a docker command")
        {
            DockerError::NoDialStdio(first)
        } else if !first.is_empty() {
            DockerError::CommandFailed(first)
        } else {
            fallback
        }
    }
}

/// Standard output of the command, as an `AsyncRead`.
struct CommandOutput {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl AsyncRead for CommandOutput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.remaining());
                let start = self.pos;
                out.put_slice(&self.buf[start..start + n]);
                self.pos += n;
                return Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(bytes)) => {
                    self.buf = bytes;
                    self.pos = 0;
                }
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// Keeps the command's stdin open while the answer is read (closing it could end a
/// followed log), and closes the channel when the stream is dropped.
struct CloseGuard {
    _stdin: Box<dyn AsyncWrite + Send + Unpin>,
    close: Option<Box<dyn FnOnce() + Send>>,
}

impl Drop for CloseGuard {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            close();
        }
    }
}

trait Io: AsyncRead + Send + Unpin {}
impl<T: AsyncRead + Send + Unpin> Io for T {}

/// How the body ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(u64),
    Chunked { left: u64, done: bool },
    UntilEnd,
}

/// Body of an answer, read in pieces.
pub struct DockerStream {
    pub status: u16,
    reader: BufReader<Box<dyn Io>>,
    framing: Framing,
    /// Docker multiplexed stream (8-byte header before each frame).
    multiplexed: bool,
    /// Bytes of the body not yet split into frames.
    pending: Vec<u8>,
    finished: bool,
    /// Command channel to close with the stream (dial-stdio).
    _guard: Option<CloseGuard>,
}

impl std::fmt::Debug for DockerStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DockerStream")
            .field("status", &self.status)
            .field("framing", &self.framing)
            .finish_non_exhaustive()
    }
}

impl DockerStream {
    async fn start(io: Box<dyn Io>, head_only: bool) -> Result<Self, DockerError> {
        let mut reader = BufReader::new(io);
        let mut line = String::new();
        let mut read = 0;
        read += read_line(&mut reader, &mut line).await?;
        let status = parse_status(&line)?;
        let mut length = None;
        let mut chunked = false;
        let mut multiplexed = false;
        loop {
            line.clear();
            read += read_line(&mut reader, &mut line).await?;
            if read > MAX_HEADERS {
                return Err(DockerError::Protocol("headers too large"));
            }
            let header = line.trim_end_matches(['\r', '\n']);
            if header.is_empty() {
                break;
            }
            let Some((name, value)) = header.split_once(':') else {
                return Err(DockerError::Protocol("malformed header"));
            };
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => {
                    length = Some(
                        value
                            .parse::<u64>()
                            .map_err(|_| DockerError::Protocol("bad Content-Length"))?,
                    );
                }
                "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
                "content-type" => {
                    multiplexed = value.starts_with("application/vnd.docker.multiplexed-stream");
                }
                _ => {}
            }
        }
        // 1xx, 204, 304 and HEAD have no body.
        let empty = head_only || status == 204 || status == 304 || (100..200).contains(&status);
        let framing = if empty {
            Framing::Length(0)
        } else if chunked {
            Framing::Chunked {
                left: 0,
                done: false,
            }
        } else if let Some(length) = length {
            Framing::Length(length)
        } else {
            Framing::UntilEnd
        };
        Ok(Self {
            status,
            reader,
            framing,
            multiplexed,
            pending: Vec::new(),
            finished: false,
            _guard: None,
        })
    }

    /// Next piece of the body; `None` at the end.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, DockerError> {
        loop {
            if self.multiplexed {
                if let Some(frame) = self.take_frame()? {
                    return Ok(Some(frame));
                }
            } else if !self.pending.is_empty() {
                return Ok(Some(std::mem::take(&mut self.pending)));
            }
            if self.finished {
                if self.multiplexed && !self.pending.is_empty() {
                    return Err(DockerError::Protocol("truncated stream frame"));
                }
                return Ok(None);
            }
            match self.raw().await? {
                Some(bytes) => self.pending.extend_from_slice(&bytes),
                None => self.finished = true,
            }
        }
    }

    /// One frame of a multiplexed stream, if complete: `[type, 0, 0, 0, size u32 BE]`.
    fn take_frame(&mut self) -> Result<Option<Vec<u8>>, DockerError> {
        while self.pending.len() >= 8 {
            if self.pending[0] > 2 {
                return Err(DockerError::Protocol("bad stream frame"));
            }
            let size = u32::from_be_bytes([
                self.pending[4],
                self.pending[5],
                self.pending[6],
                self.pending[7],
            ]) as usize;
            if self.pending.len() < 8 + size {
                return Ok(None);
            }
            let frame = self.pending[8..8 + size].to_vec();
            self.pending.drain(..8 + size);
            if !frame.is_empty() {
                return Ok(Some(frame));
            }
        }
        Ok(None)
    }

    /// Next bytes of the body as framed by HTTP.
    async fn raw(&mut self) -> Result<Option<Vec<u8>>, DockerError> {
        let mut buf = vec![0; 16 * 1024];
        match &mut self.framing {
            Framing::Length(0) => Ok(None),
            Framing::Length(left) => {
                let want = buf.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
                let n = self.reader.read(&mut buf[..want]).await?;
                if n == 0 {
                    return Err(DockerError::Protocol("answer shorter than its length"));
                }
                *left -= n as u64;
                buf.truncate(n);
                Ok(Some(buf))
            }
            Framing::UntilEnd => {
                let n = self.reader.read(&mut buf).await?;
                if n == 0 {
                    return Ok(None);
                }
                buf.truncate(n);
                Ok(Some(buf))
            }
            Framing::Chunked { done: true, .. } => Ok(None),
            Framing::Chunked { left, done } => {
                if *left == 0 {
                    let mut line = String::new();
                    read_line(&mut self.reader, &mut line).await?;
                    let size = line.trim_end_matches(['\r', '\n']);
                    let size = size.split(';').next().unwrap_or_default().trim();
                    let size = u64::from_str_radix(size, 16)
                        .map_err(|_| DockerError::Protocol("bad chunk size"))?;
                    if size == 0 {
                        // Trailers, then the final empty line.
                        loop {
                            line.clear();
                            if read_line(&mut self.reader, &mut line).await? == 0
                                || line.trim_end_matches(['\r', '\n']).is_empty()
                            {
                                break;
                            }
                        }
                        *done = true;
                        return Ok(None);
                    }
                    *left = size;
                }
                let want = buf.len().min(usize::try_from(*left).unwrap_or(usize::MAX));
                let n = self.reader.read(&mut buf[..want]).await?;
                if n == 0 {
                    return Err(DockerError::Protocol("chunk cut short"));
                }
                *left -= n as u64;
                if *left == 0 {
                    let mut crlf = [0; 2];
                    self.reader.read_exact(&mut crlf).await?;
                    if crlf != *b"\r\n" {
                        return Err(DockerError::Protocol("chunk not followed by CRLF"));
                    }
                }
                buf.truncate(n);
                Ok(Some(buf))
            }
        }
    }
}

/// Reads one line (bounded); 0 at the end.
async fn read_line(
    reader: &mut BufReader<Box<dyn Io>>,
    line: &mut String,
) -> Result<usize, DockerError> {
    let mut bytes = Vec::new();
    let n = (&mut *reader)
        .take(MAX_HEADERS as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    if n == MAX_HEADERS && !bytes.ends_with(b"\n") {
        return Err(DockerError::Protocol("line too long"));
    }
    line.push_str(&String::from_utf8_lossy(&bytes));
    Ok(n)
}

fn parse_status(line: &str) -> Result<u16, DockerError> {
    let mut parts = line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        return Err(DockerError::Protocol("not an HTTP answer"));
    }
    parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..600).contains(code))
        .ok_or(DockerError::Protocol("bad status line"))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_all(answer: &[u8]) -> Result<(u16, Vec<Vec<u8>>), DockerError> {
        let io: Box<dyn Io> = Box::new(std::io::Cursor::new(answer.to_vec()));
        let mut stream = DockerStream::start(io, false).await?;
        let mut pieces = Vec::new();
        while let Some(piece) = stream.next().await? {
            pieces.push(piece);
        }
        Ok((stream.status, pieces))
    }

    #[test]
    fn requests_from_plugins_are_checked() {
        assert!(check_request("GET", "/v1.43/containers/json?all=1", None).is_ok());
        assert!(check_request("POST", "/containers/abc/start", Some(b"{}")).is_ok());
        assert!(check_request("CONNECT", "/x", None).is_err());
        assert!(check_request("GET", "containers/json", None).is_err());
        assert!(check_request("GET", "/a b", None).is_err());
        assert!(check_request("GET", "/a\r\nX-Evil: 1", None).is_err());
        assert!(check_request("GET", "/containers/../x", None).is_err());
        assert!(check_request("GET", "/é", None).is_err());
        assert!(check_request("POST", "/x", Some(&vec![b'a'; MAX_REQUEST_BODY + 1])).is_err());
        assert_eq!(
            request_bytes("POST", "/x", Some(b"{}")),
            b"POST /x HTTP/1.1\r\nHost: docker\r\nUser-Agent: SSHRUST\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".to_vec()
        );
    }

    #[tokio::test]
    async fn answers_are_read_with_every_framing() {
        let (status, body) = read_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello")
            .await
            .unwrap();
        assert_eq!((status, body.concat()), (200, b"hello".to_vec()));

        let (status, body) = read_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=y\r\nde\r\n0\r\n\r\n",
        )
        .await
        .unwrap();
        assert_eq!((status, body.concat()), (200, b"abcde".to_vec()));

        let (status, body) = read_all(b"HTTP/1.0 404 Not Found\r\n\r\nno such")
            .await
            .unwrap();
        assert_eq!((status, body.concat()), (404, b"no such".to_vec()));

        let (status, body) = read_all(b"HTTP/1.1 204 No Content\r\n\r\n").await.unwrap();
        assert_eq!((status, body.len()), (204, 0));

        assert!(read_all(b"SSH-2.0-x\r\n\r\n").await.is_err());
        assert!(
            read_all(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort")
                .await
                .is_err()
        );
        assert!(
            read_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn multiplexed_logs_are_split_back() {
        let mut body = Vec::new();
        for (kind, text) in [(1u8, &b"out line\n"[..]), (2, b"err line\n"), (1, b"")] {
            body.extend_from_slice(&[kind, 0, 0, 0]);
            body.extend_from_slice(&(text.len() as u32).to_be_bytes());
            body.extend_from_slice(text);
        }
        // Sent as chunks cut in the middle of a frame header.
        let mut answer = b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in body.chunks(5) {
            answer.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            answer.extend_from_slice(part);
            answer.extend_from_slice(b"\r\n");
        }
        answer.extend_from_slice(b"0\r\n\r\n");
        let (_, pieces) = read_all(&answer).await.unwrap();
        assert_eq!(pieces, vec![b"out line\n".to_vec(), b"err line\n".to_vec()]);

        let mut cut =
            b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\n\r\n"
                .to_vec();
        cut.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 9, b'x']);
        assert!(read_all(&cut).await.is_err());
    }
}
