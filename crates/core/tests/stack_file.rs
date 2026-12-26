//! Compose stack files read and written through SSH, end to end, on files of this machine
//! (the test sshd runs here as the same user). The last test needs the fake `sudo` of the test
//! server (`docker/sudo/fake-sudo`).
//!
//! `SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-core --test stack_file -- --ignored`

#![cfg(unix)]

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sshrust_core::docker::{DockerError, DockerRoute, Sudo};
use sshrust_core::stack_file::{FileProblem, MAX_STACK_FILE, Probe, Written};
use sshrust_core::{Auth, HostKeyPolicy, Session, Target, Zeroizing};

async fn session() -> Session {
    let target = Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(
            std::env::var("SSHRUST_TEST_FP")
                .ok()
                .filter(|fp| !fp.is_empty())
                .expect("SSHRUST_TEST_FP absente ou vide (voir docker/README.md)"),
        ),
    };
    let auth = Auth::Password(Zeroizing::new("sshrust-test".into()));
    Session::connect(&target, &auth).await.unwrap()
}

/// Folder whose name would break a badly quoted command.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sshrust-stack {name}'s $(id) {}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn socket() -> DockerRoute {
    DockerRoute::Socket("/unused.sock".into())
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn a_stack_file_is_read_written_in_place_and_never_overwritten_blindly() {
    let session = session().await;
    let dir = folder("write");
    let file = dir.join("compose.yml");
    let path = file.to_str().unwrap();
    let text = "services:\r\n  web:\r\n    image: 'nginx' # é \\ $HOME `id`\r\n\r\n";
    std::fs::write(&file, text).unwrap();
    std::fs::set_permissions(&file, PermissionsExt::from_mode(0o640)).unwrap();
    let inode = std::fs::metadata(&file).unwrap().ino();

    let read = session.read_stack_file(&socket(), path).await.unwrap();
    let read = read.unwrap();
    assert_eq!(read.content, text);

    // Written: same bytes, same file (inode, rights).
    let new = format!("{text}# fin sans retour à la ligne");
    let saved = session
        .write_stack_file(&socket(), path, &new, Some(&read.version))
        .await
        .unwrap();
    let Written::Saved(version) = saved else {
        panic!("{saved:?}")
    };
    assert_eq!(std::fs::read_to_string(&file).unwrap(), new);
    assert_eq!(
        (std::fs::metadata(&file).unwrap().ino(), mode(&file)),
        (inode, 0o640)
    );
    let again = session.read_stack_file(&socket(), path).await.unwrap();
    assert_eq!(again.unwrap().version, version);

    // Changed on the server since: nothing is written, with an old version or none.
    std::fs::write(&file, "changed: by someone else\n").unwrap();
    for expected in [Some(version.as_str()), None] {
        let result = session
            .write_stack_file(&socket(), path, "mine\n", expected)
            .await
            .unwrap();
        assert_eq!(result, Written::Changed);
    }
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "changed: by someone else\n"
    );

    // Emptying a file, and the largest one.
    let read = session.read_stack_file(&socket(), path).await.unwrap();
    let mut version = read.unwrap().version;
    for content in [String::new(), "é".repeat(MAX_STACK_FILE / 2)] {
        match session
            .write_stack_file(&socket(), path, &content, Some(&version))
            .await
            .unwrap()
        {
            Written::Saved(new) => version = new,
            Written::Changed => panic!("changed"),
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    }
    let left = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(left, 1, "no temporary file in the stack folder");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test"]
async fn an_env_file_is_created_private_and_bad_files_are_refused() {
    let session = session().await;
    let dir = folder("env");
    let env = dir.join(".env");
    let path = env.to_str().unwrap();
    assert_eq!(
        session.read_stack_file(&socket(), path).await.unwrap(),
        None
    );
    // Asked with a version, it should exist.
    let gone = session
        .write_stack_file(&socket(), path, "A=1\n", Some("00"))
        .await;
    assert_eq!(gone.unwrap(), Written::Changed);
    let saved = session
        .write_stack_file(&socket(), path, "TOKEN=s3cret\n", None)
        .await
        .unwrap();
    assert!(matches!(saved, Written::Saved(_)));
    assert_eq!(std::fs::read_to_string(&env).unwrap(), "TOKEN=s3cret\n");
    assert_eq!(mode(&env), 0o600);

    let problem = |result: Result<_, DockerError>| match result {
        Err(DockerError::File(problem)) => problem,
        Err(other) => panic!("{other}"),
        Ok::<Option<sshrust_core::stack_file::StackFile>, _>(file) => panic!("{file:?}"),
    };
    let read = async |name: &str| {
        let path = dir.join(name);
        problem(
            session
                .read_stack_file(&socket(), path.to_str().unwrap())
                .await,
        )
    };
    std::fs::write(dir.join("big.yml"), "x".repeat(MAX_STACK_FILE + 1)).unwrap();
    std::fs::write(dir.join("latin.yml"), b"caf\xe9\n").unwrap();
    std::fs::write(dir.join("binary.yml"), b"a\0b").unwrap();
    std::fs::create_dir(dir.join("folder.yml")).unwrap();
    std::os::unix::fs::symlink("/nowhere", dir.join("dead.yml")).unwrap();
    assert_eq!(read("big.yml").await, FileProblem::TooLarge);
    assert_eq!(read("latin.yml").await, FileProblem::NotText);
    assert_eq!(read("binary.yml").await, FileProblem::NotText);
    assert_eq!(read("folder.yml").await, FileProblem::NotAFile);
    assert_eq!(read("dead.yml").await, FileProblem::NotAFile);
    assert_eq!(read("missing/compose.yml").await, FileProblem::Missing);
    // A folder this user cannot enter may hide the file: refused, not missing.
    let hidden = dir.join("hidden");
    std::fs::create_dir(&hidden).unwrap();
    std::fs::set_permissions(&hidden, PermissionsExt::from_mode(0o000)).unwrap();
    for name in ["hidden/compose.yml", "hidden/deep/compose.yml"] {
        assert_eq!(read(name).await, FileProblem::SudoPassword, "{name}");
    }
    std::fs::set_permissions(&hidden, PermissionsExt::from_mode(0o700)).unwrap();
    let probe = async |name: &str| {
        let path = dir.join(name);
        session
            .probe_stack_file(&socket(), path.to_str().unwrap())
            .await
            .unwrap()
    };
    assert_eq!(probe("latin.yml").await, Probe::File(false));
    assert_eq!(probe("other.yml").await, Probe::NoFile);
    assert_eq!(probe("missing/compose.yml").await, Probe::Nothing);
    let big = session
        .write_stack_file(&socket(), path, &"x".repeat(MAX_STACK_FILE + 1), None)
        .await;
    assert!(matches!(big, Err(DockerError::File(FileProblem::TooLarge))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
#[ignore = "nécessite le serveur SSH de test et son faux sudo"]
async fn a_refused_file_goes_through_the_sudo_of_docker_and_its_password_stays_out() {
    let session = session().await;
    let dir = folder("sudo");
    let file = dir.join("compose.yml");
    let path = file.to_str().unwrap();
    std::fs::write(&file, "services: {}\n").unwrap();
    let lock = |mode| std::fs::set_permissions(&file, PermissionsExt::from_mode(mode)).unwrap();
    // The fake sudo gives no privilege: it opens the file named here for its command only.
    let run = PathBuf::from(std::env::var("HOME").unwrap()).join("sshtest/run");
    let unlock = run.join("fakesudo.unlock");
    lock(0o000);
    let sudo = DockerRoute::Command(Some(Sudo::Password(Zeroizing::new("sshrust-test".into()))));

    std::fs::write(&unlock, path).unwrap();
    // No sudo on this route and `sudo -n` asks a password: refused.
    let refused = session
        .read_stack_file(&DockerRoute::Command(None), path)
        .await;
    assert!(
        matches!(refused, Err(DockerError::File(FileProblem::SudoPassword))),
        "{refused:?}"
    );
    assert_eq!(
        session.probe_stack_file(&sudo, path).await.unwrap(),
        Probe::File(true)
    );
    let wrong = Sudo::Password(Zeroizing::new("wrong".into()));
    assert!(matches!(
        session.check_file_sudo(&wrong).await,
        Err(DockerError::SudoRefused(_))
    ));
    let right = Sudo::Password(Zeroizing::new("sshrust-test".into()));
    session.check_file_sudo(&right).await.unwrap();
    let read = session.read_stack_file(&sudo, path).await.unwrap().unwrap();
    assert_eq!(read.content, "services: {}\n");
    let saved = session
        .write_stack_file(&sudo, path, "services: { web: {} }\n", Some(&read.version))
        .await
        .unwrap();
    assert!(matches!(saved, Written::Saved(_)));

    // A sudo that does not read its password (rule without password): the script gets it as
    // its first line and stops, the file keeps its text.
    std::fs::write(run.join("fakesudo.nopasswd"), "").unwrap();
    let version = session.read_stack_file(&sudo, path).await.unwrap().unwrap();
    let kept = session
        .write_stack_file(&sudo, path, "x: 1\n", Some(&version.version))
        .await;
    let _ = std::fs::remove_file(run.join("fakesudo.nopasswd"));
    let _ = std::fs::remove_file(&unlock);
    assert!(
        matches!(kept, Err(DockerError::File(FileProblem::NotWritten))),
        "{kept:?}"
    );
    lock(0o600);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "services: { web: {} }\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
