//! Docker Engine API through SSH, end to end: a fake Docker daemon listens on a Unix socket
//! of this machine, the real test sshd forwards the `direct-streamlocal` channel to it.
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test docker_api -- --ignored --nocapture`

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sshrust_core::docker::DockerError;
use sshrust_core::{Auth, HostKeyPolicy, Session, Target, Zeroizing};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

fn target() -> Target {
    Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(
            std::env::var("SSHRUST_TEST_FP")
                .ok()
                .filter(|fp| !fp.is_empty())
                .expect("SSHRUST_TEST_FP absente ou vide (voir docker/README.md)"),
        ),
    }
}

fn frame(kind: u8, text: &str) -> Vec<u8> {
    let mut out = vec![kind, 0, 0, 0];
    out.extend_from_slice(&(text.len() as u32).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out
}

fn chunk(bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("{:x}\r\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\r\n");
    out
}

/// Fake daemon: a few recorded answers of the Docker Engine API.
async fn serve(mut conn: UnixStream, closed: Arc<AtomicUsize>) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if conn.read(&mut byte).await.unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let line = head.lines().next().unwrap_or_default().to_owned();
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("Content-Length: "))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    let _ = conn.read_exact(&mut body).await;
    match line.as_str() {
        "GET /version HTTP/1.1" => {
            let json = r#"{"Version":"27.3.1","ApiVersion":"1.47","Os":"linux"}"#;
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                json.len()
            );
            let _ = conn.write_all(answer.as_bytes()).await;
        }
        "GET /containers/json?all=1 HTTP/1.1" => {
            let json = r#"[{"Id":"abc123","Names":["/web"],"State":"running"},{"Id":"def456","Names":["/db"],"State":"exited"}]"#;
            let mut answer =
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"
                    .to_vec();
            let (a, b) = json.split_at(20);
            answer.extend(chunk(a.as_bytes()));
            answer.extend(chunk(b.as_bytes()));
            answer.extend_from_slice(b"0\r\n\r\n");
            let _ = conn.write_all(&answer).await;
        }
        "POST /containers/def456/start HTTP/1.1" => {
            assert_eq!(body, b"{}");
            let _ = conn.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").await;
        }
        "GET /containers/abc123/logs?follow=1&stdout=1&stderr=1 HTTP/1.1" => {
            let _ = conn
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await;
            for i in 1..=3 {
                let kind = if i == 2 { 2 } else { 1 };
                let _ = conn
                    .write_all(&chunk(&frame(kind, &format!("line {i}\n"))))
                    .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // `follow`: the daemon keeps the answer open until the client goes away.
            let mut rest = [0; 64];
            while conn.read(&mut rest).await.unwrap_or(0) > 0 {}
            closed.fetch_add(1, Ordering::SeqCst);
        }
        _ => {
            let json = r#"{"message":"page not found"}"#;
            let answer = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                json.len()
            );
            let _ = conn.write_all(answer.as_bytes()).await;
        }
    }
}

struct Socket(PathBuf);

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[tokio::test]
#[ignore = "needs the test sshd"]
async fn the_docker_api_is_reached_through_ssh() {
    let socket =
        Socket(std::env::temp_dir().join(format!("sshrust-docker-{}.sock", std::process::id())));
    let _ = std::fs::remove_file(&socket.0);
    let listener = UnixListener::bind(&socket.0).unwrap();
    let closed = Arc::new(AtomicUsize::new(0));
    let counter = closed.clone();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(conn, counter.clone()));
        }
    });
    let path = socket.0.to_str().unwrap();

    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    let session = Session::connect(&target(), &auth)
        .await
        .expect("connection");

    let reply = session
        .docker_request(path, "GET", "/version", None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    assert!(String::from_utf8_lossy(&reply.body).contains("\"ApiVersion\":\"1.47\""));

    let reply = session
        .docker_request(path, "GET", "/containers/json?all=1", None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    let text = String::from_utf8(reply.body).unwrap();
    assert!(
        text.starts_with("[{\"Id\":\"abc123\"") && text.ends_with("}]"),
        "{text}"
    );

    let reply = session
        .docker_request(
            path,
            "POST",
            "/containers/def456/start",
            Some(b"{}"),
            1 << 20,
        )
        .await
        .unwrap();
    assert_eq!((reply.status, reply.body.len()), (204, 0));

    let reply = session
        .docker_request(path, "GET", "/nothing", None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(reply.status, 404);

    assert_eq!(
        session
            .docker_request(path, "GET", "/containers/json?all=1", None, 16)
            .await,
        Err(DockerError::TooLarge(16))
    );

    // Logs followed: pieces arrive as they are written, closing the stream ends the
    // request on the daemon side.
    let mut stream = session
        .docker_stream(path, "/containers/abc123/logs?follow=1&stdout=1&stderr=1")
        .await
        .unwrap();
    let mut lines = Vec::new();
    while lines.len() < 3 {
        let piece = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("piece in time")
            .unwrap()
            .expect("not finished");
        lines.push(String::from_utf8(piece).unwrap());
    }
    assert_eq!(lines, ["line 1\n", "line 2\n", "line 3\n"]);
    drop(stream);
    for _ in 0..50 {
        if closed.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        closed.load(Ordering::SeqCst),
        1,
        "the daemon saw the stream closed"
    );

    // No socket there: refused by the server, the session stays usable.
    let missing = session
        .docker_request("/nonexistent/docker.sock", "GET", "/version", None, 1 << 20)
        .await;
    assert!(
        matches!(missing, Err(DockerError::SocketRefused { .. })),
        "{missing:?}"
    );
    let reply = session
        .docker_request(path, "GET", "/version", None, 1 << 20)
        .await
        .unwrap();
    assert_eq!(reply.status, 200);
    let _ = session.disconnect().await;
}
