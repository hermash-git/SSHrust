//! Connexion Docker des plugins, de bout en bout : la VRAIE tâche (`docker_link::stream`, comme
//! l'abonnement de l'app) ouvre une session SSH sur le serveur de test, puis joint un faux démon
//! Docker (socket Unix de cette machine) par des canaux `direct-streamlocal`. Puis, socket
//! absent, le repli `docker system dial-stdio` (faux `docker` et faux `sudo` du serveur de
//! test) et la question sudo. Enfin `docker compose` (arguments protégés, sudo) et l'onglet
//! « Shell dans le conteneur » (`docker exec -it` dans un PTY).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test docker_link -- --ignored --nocapture`

#![cfg(unix)]

use std::time::Duration;

use iced::futures::StreamExt;
use sshrust_app::docker_link::{self, DockerCommand, DockerEvent, SudoAnswer};
use sshrust_app::session::{self, Command, Connection, SecretSlot, SessionEvent};
use sshrust_core::docker_cli::{self, ComposeAction, UpOption};
use sshrust_core::{HostAuth, HostKeyPolicy, Protocol, Target, Zeroizing};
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

fn chunk(bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("{:x}\r\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\r\n");
    out
}

/// Conteneurs donnés par le faux démon (montages).
static CONTAINERS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Faux démon : `/version`, la liste [`CONTAINERS`], un volume, et un flux de journaux sans fin dont un « é » est coupé entre
/// deux morceaux.
async fn serve(mut conn: UnixStream) {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        if conn.read(&mut byte).await.unwrap_or(0) == 0 {
            return;
        }
        head.push(byte[0]);
    }
    let line = String::from_utf8_lossy(&head)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned();
    let known = if line.starts_with("GET /version ") {
        Some(r#"{"Version":"27.0.0","ApiVersion":"1.46"}"#.to_owned())
    } else if line.starts_with("GET /containers/json?all=1 ") {
        Some(CONTAINERS.lock().unwrap().clone())
    } else if line.starts_with("GET /volumes/vault_data ") {
        let folder = std::env::temp_dir().join(format!("sshrust-vault-{}", std::process::id()));
        Some(serde_json::json!({ "Mountpoint": folder }).to_string())
    } else {
        None
    };
    if let Some(body) = known {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let _ = conn.write_all(head.as_bytes()).await;
        let _ = conn.write_all(body.as_bytes()).await;
    } else if line.starts_with("POST /images/create?fromImage=big:1 ") {
        // Avancement d'un téléchargement : 1 Mo, plus que la limite d'une réponse simple.
        let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n";
        let _ = conn.write_all(head.as_bytes()).await;
        let line = format!("{{\"status\":\"{}\"}}\r\n", "x".repeat(1000));
        for i in 0..1000 {
            let _ = conn.write_all(&chunk(line.as_bytes())).await;
            if i % 40 == 0 {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        }
        let _ = conn.write_all(&chunk(b"{\"status\":\"done\"}\r\n")).await;
        let _ = conn.write_all(b"0\r\n\r\n").await;
    } else if line.starts_with("GET /containers/abc/logs?") {
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n";
        let _ = conn.write_all(head.as_bytes()).await;
        let e = "é".as_bytes();
        let _ = conn.write_all(&chunk(&[b"caf", &e[..1]].concat())).await;
        let _ = conn.flush().await;
        // Le temps qu'un envoi groupé parte entre les deux moitiés du caractère.
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = conn.write_all(&chunk(&[&e[1..], b"\n"].concat())).await;
        // Puis le flux reste ouvert jusqu'à l'annulation.
        loop {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if conn.write_all(&chunk(b"tick\n")).await.is_err() {
                return;
            }
        }
    } else {
        let _ = conn
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
            .await;
    }
}

async fn next(
    events: &mut (impl iced::futures::Stream<Item = (u64, DockerEvent)> + Unpin),
) -> DockerEvent {
    match tokio::time::timeout(Duration::from_secs(20), events.next()).await {
        Ok(Some((9, event))) => event,
        other => panic!("événement attendu : {other:?}"),
    }
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn plugins_reach_docker_through_the_link_task() {
    let dir = std::env::temp_dir().join(format!("sshrust-docker-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(conn));
        }
    });

    let connection = Connection {
        host_id: 9,
        target: target(),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: Protocol::Ssh,
        serial: None,
        exec: None,
        local: None,
    };
    let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
    let data = (9, connection, secret, socket.to_string_lossy().into_owned());
    let mut events = Box::pin(docker_link::stream(&data));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: false }
    ));
    let owner = (0, 1);

    // Requête simple.
    commands
        .send(DockerCommand::Call {
            owner,
            id: "v".into(),
            method: "GET".into(),
            path: "/version".into(),
            body: None,
        })
        .unwrap();
    match next(&mut events).await {
        DockerEvent::Reply {
            id, status, body, ..
        } => {
            assert_eq!((id.as_str(), status), ("v", 200));
            assert!(body.contains("\"ApiVersion\":\"1.46\""), "{body}");
        }
        other => panic!("réponse attendue : {other:?}"),
    }

    // Téléchargement d'une image : un POST suivi, sans limite sur la réponse entière.
    commands
        .send(DockerCommand::Stream {
            owner,
            id: "pull".into(),
            path: "/images/create?fromImage=big:1".into(),
            post: true,
        })
        .unwrap();
    let mut size = 0;
    let mut last = String::new();
    loop {
        match next(&mut events).await {
            DockerEvent::Data { data, .. } => {
                size += data.len();
                last = data;
            }
            DockerEvent::End { id, error, .. } => {
                assert_eq!((id.as_str(), error), ("pull", None));
                break;
            }
            other => panic!("avancement attendu : {other:?}"),
        }
    }
    assert!(size > 900_000, "{size}");
    assert!(last.ends_with("{\"status\":\"done\"}\r\n"), "{last:?}");

    // Même identifiant deux fois pendant un flux = refus ; caractère coupé recollé.
    let stream = DockerCommand::Stream {
        owner,
        id: "logs".into(),
        path: "/containers/abc/logs?follow=1&stdout=1".into(),
        post: false,
    };
    commands.send(stream.clone()).unwrap();
    commands.send(stream).unwrap();
    match next(&mut events).await {
        DockerEvent::End {
            id,
            error: Some(error),
            ..
        } => {
            assert_eq!(id, "logs");
            assert!(error.contains("already running"), "{error}");
        }
        other => panic!("refus attendu : {other:?}"),
    }
    let mut text = String::new();
    while !text.contains("tick") {
        match next(&mut events).await {
            DockerEvent::Data { id, data, .. } => {
                assert_eq!(id, "logs");
                assert!(!data.contains('\u{FFFD}'), "caractère abîmé : {data:?}");
                text.push_str(&data);
            }
            other => panic!("données attendues : {other:?}"),
        }
    }
    assert!(text.starts_with("café\n"), "{text:?}");
    println!("flux reçu : {text:?}");

    // Annulation : fin sans erreur, puis plus rien pour ce flux.
    commands
        .send(DockerCommand::Cancel {
            owner,
            id: "logs".into(),
        })
        .unwrap();
    loop {
        match next(&mut events).await {
            DockerEvent::Data { .. } => continue,
            DockerEvent::End { id, error, .. } => {
                assert_eq!((id.as_str(), error), ("logs", None));
                break;
            }
            other => panic!("fin attendue : {other:?}"),
        }
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(800), events.next())
            .await
            .is_err(),
        "plus rien après l'annulation"
    );

    // Socket absent : repli par `docker system dial-stdio` (faux `docker` pointé sur ce démon).
    drop(events);
    let run = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("sshtest/run");
    let _fake = FakeDocker(run.clone());
    std::fs::write(
        run.join("fakedocker.target"),
        socket.to_string_lossy().as_bytes(),
    )
    .unwrap();
    let missing = dir.join("missing.sock").to_string_lossy().into_owned();
    let open = |data: &(u64, Connection, SecretSlot, String)| {
        let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
        (9, data.1.clone(), secret, missing.clone())
    };
    let version = |id: &str| DockerCommand::Call {
        owner,
        id: id.into(),
        method: "GET".into(),
        path: "/version".into(),
        body: None,
    };
    let fallback = open(&data);
    let mut events = Box::pin(docker_link::stream(&fallback));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    commands.send(version("x")).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: false }
    ));
    match next(&mut events).await {
        DockerEvent::Reply { id, status, .. } => assert_eq!((id.as_str(), status), ("x", 200)),
        other => panic!("réponse par dial-stdio attendue : {other:?}"),
    }
    println!("repli dial-stdio : OK");

    // Démon qui refuse l'utilisateur : SSHRUST demande sudo ; mauvais mot de passe redemandé,
    // la demande en attente part après le bon.
    drop(events);
    std::fs::write(run.join("fakedocker.mode"), "denied").unwrap();
    let uid = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").unwrap().uid()
    };
    let _ = std::fs::remove_file(format!("/tmp/fake-sudo-{uid}"));
    let denied = open(&data);
    let mut events = Box::pin(docker_link::stream(&denied));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    commands.send(version("s")).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::NeedSudo {
            retry: false,
            files: false
        }
    ));
    let answer = |p: &str| DockerCommand::Sudo(SudoAnswer(Some(Zeroizing::new(p.into()))));
    assert!(!format!("{:?}", answer("sshrust-test")).contains("sshrust-test"));
    commands.send(answer("wrong")).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::NeedSudo {
            retry: true,
            files: false
        }
    ));
    commands.send(answer("sshrust-test")).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: true }
    ));
    match next(&mut events).await {
        DockerEvent::Reply { id, status, .. } => assert_eq!((id.as_str(), status), ("s", 200)),
        other => panic!("réponse par sudo attendue : {other:?}"),
    }
    println!("sudo : OK");

    // Sans sudo : la demande dit « permission denied ».
    drop(events);
    let refused = open(&data);
    let mut events = Box::pin(docker_link::stream(&refused));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    commands.send(version("n")).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::NeedSudo {
            retry: false,
            files: false
        }
    ));
    commands
        .send(DockerCommand::Sudo(SudoAnswer(None)))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: false }
    ));
    match next(&mut events).await {
        DockerEvent::End {
            error: Some(error), ..
        } => {
            assert!(error.contains("permission denied"), "{error}");
            println!("sans sudo : {error}");
        }
        other => panic!("refus attendu : {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn compose_arguments_are_quoted_and_the_shell_tab_runs_docker_exec() {
    let dir = std::env::temp_dir().join(format!("sshrust-docker-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(conn));
        }
    });
    let run = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("sshtest/run");
    let _fake = FakeDocker(run.clone());
    let calls = run.join("fakedocker-calls.log");
    let _ = std::fs::remove_file(&calls);
    let connection = Connection {
        host_id: 9,
        target: target(),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: Protocol::Ssh,
        serial: None,
        exec: None,
        local: None,
    };
    let open = |socket: String| {
        let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
        (9, connection.clone(), secret, socket)
    };
    let owner = (0, 1);
    let compose =
        |id: &str, action, project: Option<&str>, files: &[&str]| DockerCommand::Compose {
            owner,
            id: id.into(),
            action,
            project: project.map(str::to_owned),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
            options: Vec::new(),
            live: false,
            draft: None,
        };
    let last_call = || {
        let log = std::fs::read_to_string(&calls).unwrap_or_default();
        log.lines().last().unwrap_or_default().to_owned()
    };

    let data = open(socket.to_string_lossy().into_owned());
    let mut events = Box::pin(docker_link::stream(&data));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: false }
    ));
    commands
        .send(compose("ls", ComposeAction::Ls, None, &[]))
        .unwrap();
    match next(&mut events).await {
        DockerEvent::Output {
            id, status, stdout, ..
        } => {
            assert_eq!((id.as_str(), status), ("ls", Some(0)));
            assert!(stdout.contains("\"Name\":\"web\""), "{stdout}");
        }
        other => panic!("sortie de compose ls attendue : {other:?}"),
    }
    // Un chemin avec une apostrophe et des espaces arrive en UN argument, tel quel.
    let file = "/srv/it's mine/compose.yml";
    commands
        .send(compose("up", ComposeAction::Up, Some("web"), &[file]))
        .unwrap();
    match next(&mut events).await {
        DockerEvent::Output { status, stderr, .. } => {
            assert_eq!(status, Some(0), "{stderr}");
            assert!(stderr.contains("web-1  Started"), "{stderr}");
        }
        other => panic!("sortie de compose up attendue : {other:?}"),
    }
    let expected =
        serde_json::to_string(&["compose", "-p", "web", "-f", file, "up", "-d"]).unwrap();
    assert_eq!(last_call(), expected);
    // Projet piégé : refusé AVANT le serveur (aucun appel de plus au faux `docker`).
    commands
        .send(compose(
            "evil",
            ComposeAction::Down,
            Some("; rm -rf /"),
            &[],
        ))
        .unwrap();
    match next(&mut events).await {
        DockerEvent::End {
            id,
            error: Some(error),
            ..
        } => {
            assert_eq!(id, "evil");
            assert!(error.contains("project name"), "{error}");
        }
        other => panic!("refus attendu : {other:?}"),
    }
    assert_eq!(last_call(), expected);
    println!("compose : OK ({expected})");

    // Démon qui refuse l'utilisateur : compose passe par sudo, mot de passe sur l'entrée.
    drop(events);
    std::fs::write(run.join("fakedocker.mode"), "denied").unwrap();
    let missing = dir.join("missing.sock").to_string_lossy().into_owned();
    let denied = open(missing);
    let mut events = Box::pin(docker_link::stream(&denied));
    let commands = match next(&mut events).await {
        DockerEvent::Ready(commands) => commands,
        other => panic!("Ready attendu : {other:?}"),
    };
    commands
        .send(compose("ls", ComposeAction::Ls, None, &[]))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::NeedSudo {
            retry: false,
            files: false
        }
    ));
    commands
        .send(DockerCommand::Sudo(SudoAnswer(Some(Zeroizing::new(
            "sshrust-test".into(),
        )))))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Route { sudo: true }
    ));
    match next(&mut events).await {
        DockerEvent::Output { status, stdout, .. } => {
            assert_eq!(status, Some(0));
            assert!(stdout.contains("web"), "{stdout}");
        }
        other => panic!("compose ls par sudo attendu : {other:?}"),
    }
    assert!(
        !std::fs::read_to_string(&calls)
            .unwrap()
            .contains("sshrust-test")
    );
    println!("compose par sudo : OK");
    drop(events);
    let _ = std::fs::remove_file(run.join("fakedocker.mode"));

    // Onglet « Shell dans le conteneur » : la VRAIE tâche de session lance `docker exec -it`
    // dans un PTY (le faux `docker` refuse sans terminal, comme le vrai).
    let mut shell = connection.clone();
    shell.exec = Some(docker_cli::shell_command(false, "abc123").unwrap());
    let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
    let mut events = Box::pin(session::stream(&(5, shell, secret)));
    let commands = loop {
        match tokio::time::timeout(Duration::from_secs(20), events.next()).await {
            Ok(Some((5, SessionEvent::Ready(commands, _)))) => break commands,
            Ok(Some(_)) => {}
            other => panic!("Ready attendu : {other:?}"),
        }
    };
    commands
        .send(Command::Write(b"echo container=$FAKE_CONTAINER\r".to_vec()))
        .unwrap();
    let mut screen = String::new();
    while !screen.contains("container=abc123") {
        match tokio::time::timeout(Duration::from_secs(20), events.next()).await {
            Ok(Some((5, SessionEvent::Output(bytes)))) => {
                screen.push_str(&String::from_utf8_lossy(&bytes));
            }
            Ok(Some(_)) => {}
            other => panic!("sortie attendue, écran : {screen:?} ({other:?})"),
        }
    }
    commands.send(Command::Write(b"exit\r".to_vec())).unwrap();
    loop {
        match tokio::time::timeout(Duration::from_secs(20), events.next()).await {
            Ok(Some((5, SessionEvent::Closed(..)))) => break,
            Ok(Some(_)) => {}
            other => panic!("fin du shell attendue : {other:?}"),
        }
    }
    let exec = last_call();
    assert!(
        exec.starts_with(r#"["exec","-it","abc123","sh","-c","#),
        "{exec}"
    );
    println!("shell dans le conteneur : OK ({exec})");
    let _ = std::fs::remove_file(&calls);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_stack_is_read_checked_saved_and_deployed_live() {
    let dir = std::env::temp_dir().join(format!("sshrust-stack-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(conn));
        }
    });
    let run = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("sshtest/run");
    let _fake = FakeDocker(run.clone());
    let compose = dir.join("compose.yml");
    let file = compose.to_string_lossy().into_owned();
    let text = "services:\n  web:\n    image: nginx\n    networks: [front]\nnetworks:\n  front:\n";
    std::fs::write(&compose, text).unwrap();
    let stacks = run.join("fakecompose.json");
    let list = serde_json::json!([{ "Name": "site", "Status": "running(1)", "ConfigFiles": file, "Vanish": true }]);
    std::fs::write(&stacks, list.to_string()).unwrap();
    let connection = Connection {
        host_id: 9,
        target: target(),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: Protocol::Ssh,
        serial: None,
        exec: None,
        local: None,
    };
    let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
    let data = (9, connection, secret, socket.to_string_lossy().into_owned());
    let mut events = Box::pin(docker_link::stream(&data));
    let DockerEvent::Ready(commands) = next(&mut events).await else {
        panic!("Ready attendu")
    };
    assert!(matches!(next(&mut events).await, DockerEvent::Route { .. }));
    let owner = (0, 1);
    let read = |project: &str, file: &str| DockerCommand::StackRead {
        owner,
        id: "read".into(),
        project: project.into(),
        file: file.into(),
    };
    let write = |content: &str, version: &str| DockerCommand::StackWrite {
        owner,
        id: "write".into(),
        project: "site".into(),
        file: file.clone(),
        content: content.into(),
        version: Some(version.into()),
    };
    let run_compose = |action, options: Vec<UpOption>, live, draft| DockerCommand::Compose {
        owner,
        id: "compose".into(),
        action,
        project: Some("site".into()),
        files: vec![file.clone()],
        options,
        live,
        draft,
    };

    // Lu ; un fichier qui n'est pas à la stack est refusé, le `.env` absent est dit absent.
    commands.send(read("site", &file)).unwrap();
    let DockerEvent::StackFile {
        found: Some((content, version)),
        ..
    } = next(&mut events).await
    else {
        panic!("fichier attendu")
    };
    assert_eq!(content, text);
    let secret_file = dir.join("autre.yml").to_string_lossy().into_owned();
    std::fs::write(&secret_file, "x: 1\n").unwrap();
    for (project, wrong) in [("site", secret_file.as_str()), ("autre", file.as_str())] {
        commands.send(read(project, wrong)).unwrap();
        match next(&mut events).await {
            DockerEvent::End { error: Some(e), .. } => {
                assert!(e.contains("not one of the files of this stack"), "{e}");
            }
            other => panic!("refus attendu : {other:?}"),
        }
    }
    let env = dir.join(".env").to_string_lossy().into_owned();
    commands.send(read("site", &env)).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::StackFile { found: None, .. }
    ));

    // Brouillon vérifié sans rien écrire.
    let draft = text.replace("[front]", "[frnt]");
    commands
        .send(run_compose(
            ComposeAction::Config,
            Vec::new(),
            false,
            Some((file.clone(), draft)),
        ))
        .unwrap();
    match next(&mut events).await {
        DockerEvent::Output { status, stderr, .. } => {
            assert_ne!(status, Some(0));
            assert!(stderr.contains("undefined network frnt"), "{stderr}");
        }
        other => panic!("vérification attendue : {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&compose).unwrap(), text);

    // Enregistré, puis conflit quand le fichier a changé.
    let new = format!("{text}# fin\n");
    commands.send(write(&new, &version)).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::StackSaved {
            version: Some(_),
            ..
        }
    ));
    commands.send(write("perdu\n", &version)).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::StackSaved { version: None, .. }
    ));
    assert_eq!(std::fs::read_to_string(&compose).unwrap(), new);

    // Arrêtée, la stack quitte `compose ls` : son fichier reste ouvert à cette connexion.
    commands
        .send(run_compose(ComposeAction::Down, Vec::new(), false, None))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Output {
            status: Some(0),
            ..
        }
    ));
    commands.send(read("site", &file)).unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::StackFile { found: Some(_), .. }
    ));

    // Déployée : la sortie arrive en plusieurs fois, avant la fin.
    let options = vec![UpOption::PullAlways, UpOption::RemoveOrphans];
    commands
        .send(run_compose(ComposeAction::Up, options, true, None))
        .unwrap();
    let mut pieces = Vec::new();
    loop {
        match next(&mut events).await {
            DockerEvent::Data { data, .. } => pieces.push(data),
            DockerEvent::Output {
                status,
                stdout,
                stderr,
                ..
            } => {
                assert_eq!(status, Some(0));
                assert!(stdout.is_empty() && stderr.is_empty());
                break;
            }
            other => panic!("sortie en direct attendue : {other:?}"),
        }
    }
    assert!(pieces.len() >= 4, "{pieces:?}");
    assert!(pieces.concat().ends_with("site-web-1  Started\n"));
    let calls = std::fs::read_to_string(run.join("fakedocker-calls.log")).unwrap();
    let last = calls.lines().last().unwrap();
    assert!(
        last.ends_with(r#""up","-d","--pull","always","--remove-orphans"]"#),
        "{last}"
    );
    let _ = std::fs::remove_file(&stacks);
    let _ = std::fs::remove_file(run.join("fakedocker-calls.log"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Remet le faux `docker` du serveur de test dans son état normal.
struct FakeDocker(std::path::PathBuf);

impl Drop for FakeDocker {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("fakedocker.target"));
        let _ = std::fs::remove_file(self.0.join("fakedocker.mode"));
        let _ = std::fs::remove_file(self.0.join("fakecompose.json"));
    }
}

/// Stacks créées par un outil dans un conteneur : `compose ls` donne le chemin vu dans ce
/// conteneur. Lues, écrites et déployées à leur vrai emplacement, par sudo s'il le faut.
#[tokio::test]
#[ignore = "nécessite le serveur SSH de test, son faux docker et son faux sudo"]
async fn stacks_of_a_tool_in_a_container_are_opened_where_they_really_are() {
    use std::os::unix::fs::PermissionsExt;
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("sshrust-place-{pid}"));
    let volume = std::env::temp_dir().join(format!("sshrust-vault-{pid}"));
    for old in [&dir, &volume] {
        let _ = std::fs::remove_dir_all(old);
    }
    let real = dir.join("host/stacks/Pi/cloudflare");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::create_dir_all(volume.join("safe")).unwrap();
    let compose = real.join("compose.yaml");
    std::fs::write(&compose, "services: {}\n").unwrap();
    let locked = volume.join("safe/compose.yaml");
    std::fs::write(&locked, "services: { safe: {} }\n").unwrap();
    std::fs::set_permissions(&locked, PermissionsExt::from_mode(0o000)).unwrap();

    let socket = dir.join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(serve(conn));
        }
    });
    *CONTAINERS.lock().unwrap() = serde_json::json!([
        { "Names": ["/dockhand"], "State": "running", "Mounts": [
            { "Type": "bind", "Source": dir.join("host"), "Destination": "/app/data" },
            { "Type": "volume", "Name": "vault_data", "Source": "", "Destination": "/vault" },
        ]},
    ])
    .to_string();
    let run = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("sshtest/run");
    let _fake = FakeDocker(run.clone());
    let list = serde_json::json!([
        { "Name": "cloudflare", "Status": "running(1)", "ConfigFiles": "/app/data/stacks/Pi/cloudflare/compose.yaml" },
        { "Name": "safe", "Status": "running(1)", "ConfigFiles": "/vault/safe/compose.yaml" },
        { "Name": "far", "Status": "running(1)", "ConfigFiles": "/elsewhere/far/compose.yaml" },
    ]);
    std::fs::write(run.join("fakecompose.json"), list.to_string()).unwrap();
    let unlock = run.join("fakesudo.unlock");
    std::fs::write(&unlock, locked.to_str().unwrap()).unwrap();

    let connection = Connection {
        host_id: 9,
        target: target(),
        auth: HostAuth::Password,
        jumps: Vec::new(),
        log: None,
        protocol: Protocol::Ssh,
        serial: None,
        exec: None,
        local: None,
    };
    let secret = SecretSlot::new(Some(Zeroizing::new("sshrust-test".into())));
    let data = (9, connection, secret, socket.to_string_lossy().into_owned());
    let mut events = Box::pin(docker_link::stream(&data));
    let DockerEvent::Ready(commands) = next(&mut events).await else {
        panic!("Ready attendu")
    };
    assert!(matches!(next(&mut events).await, DockerEvent::Route { .. }));
    let owner = (0, 1);
    let read = |project: &str, file: &str| DockerCommand::StackRead {
        owner,
        id: "read".into(),
        project: project.into(),
        file: file.into(),
    };
    let run_compose = |project: &str, file: &str, action| DockerCommand::Compose {
        owner,
        id: "compose".into(),
        action,
        project: Some(project.into()),
        files: vec![file.into()],
        options: Vec::new(),
        live: false,
        draft: None,
    };
    let last_call = || {
        let log = std::fs::read_to_string(run.join("fakedocker-calls.log")).unwrap();
        log.lines().last().unwrap().to_owned()
    };

    // Dossier monté : le vrai fichier, et le conteneur d'où vient le chemin.
    let file = "/app/data/stacks/Pi/cloudflare/compose.yaml";
    commands.send(read("cloudflare", file)).unwrap();
    let DockerEvent::StackFile {
        found: Some((content, version)),
        place,
        ..
    } = next(&mut events).await
    else {
        panic!("fichier attendu")
    };
    assert_eq!(content, "services: {}\n");
    assert_eq!(place.path, compose.to_str().unwrap());
    assert_eq!(place.container.as_deref(), Some("dockhand"));
    let env = "/app/data/stacks/Pi/cloudflare/.env";
    commands.send(read("cloudflare", env)).unwrap();
    match next(&mut events).await {
        DockerEvent::StackFile {
            found: None, place, ..
        } => assert_eq!(place.path, real.join(".env").to_str().unwrap()),
        other => panic!("pas de .env attendu : {other:?}"),
    }
    commands
        .send(DockerCommand::StackWrite {
            owner,
            id: "write".into(),
            project: "cloudflare".into(),
            file: file.into(),
            content: "services: { web: {} }\n".into(),
            version: Some(version),
        })
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::StackSaved {
            version: Some(_),
            ..
        }
    ));
    assert_eq!(
        std::fs::read_to_string(&compose).unwrap(),
        "services: { web: {} }\n"
    );
    commands
        .send(run_compose("cloudflare", file, ComposeAction::Up))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Output {
            status: Some(0),
            ..
        }
    ));
    let call = last_call();
    assert!(call.contains(compose.to_str().unwrap()), "{call}");
    assert!(!call.contains("/app/data"), "{call}");

    // Volume réservé à root : SSHRUST demande sudo, refuse un mauvais mot de passe, puis lit
    // et lance compose par sudo sans redemander.
    let safe = "/vault/safe/compose.yaml";
    let answer = |p: &str| DockerCommand::Sudo(SudoAnswer(Some(Zeroizing::new(p.into()))));
    commands.send(read("safe", safe)).unwrap();
    for (retry, password) in [(false, "mauvais"), (true, "sshrust-test")] {
        match next(&mut events).await {
            DockerEvent::NeedSudo { retry: r, files } => assert_eq!((r, files), (retry, true)),
            other => panic!("question sudo attendue : {other:?}"),
        }
        commands.send(answer(password)).unwrap();
    }
    match next(&mut events).await {
        DockerEvent::StackFile {
            found: Some((content, _)),
            place,
            ..
        } => {
            assert_eq!(content, "services: { safe: {} }\n");
            assert!(place.sudo);
        }
        other => panic!("fichier attendu : {other:?}"),
    }
    commands
        .send(run_compose("safe", safe, ComposeAction::Config))
        .unwrap();
    match next(&mut events).await {
        DockerEvent::Output { status, stderr, .. } => assert_eq!(status, Some(0), "{stderr}"),
        other => panic!("vérification attendue : {other:?}"),
    }

    // Outil sur une autre machine : dit clairement, et l'arrêt marche par le nom.
    let far = "/elsewhere/far/compose.yaml";
    for command in [read("far", far), run_compose("far", far, ComposeAction::Up)] {
        commands.send(command).unwrap();
        match next(&mut events).await {
            DockerEvent::End { error: Some(e), .. } => {
                assert!(e.contains("no such folder on this server"), "{e}");
            }
            other => panic!("refus attendu : {other:?}"),
        }
    }
    commands
        .send(run_compose("far", far, ComposeAction::Down))
        .unwrap();
    assert!(matches!(
        next(&mut events).await,
        DockerEvent::Output {
            status: Some(0),
            ..
        }
    ));
    assert_eq!(last_call(), r#"["compose","-p","far","down"]"#);
    let _ = std::fs::remove_file(&unlock);
    for old in [&dir, &volume] {
        let _ = std::fs::remove_dir_all(old);
    }
}
