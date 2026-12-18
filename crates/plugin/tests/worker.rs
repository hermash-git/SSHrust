//! Fil d'un plugin : demandes vérifiées contre les permissions, réponses renvoyées au plugin.

mod common;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sshrust_plugin::api::{HostInfo, Permission, View};
use sshrust_plugin::worker::Start;
use sshrust_plugin::{Output, RunError, Stop, Storage, Worker};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sshrust-plugin-worker-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn host() -> HostInfo {
    HostInfo {
        id: 7,
        name: "web".into(),
        address: "10.0.0.7".into(),
        port: 22,
        user: "admin".into(),
        folder: Some("Prod".into()),
        protocol: "ssh".into(),
    }
}

fn start(wasm: Vec<u8>, granted: Vec<Permission>, dir: &std::path::Path) -> mpsc::Receiver<Output> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn(
        Start {
            id: "test".into(),
            wasm,
            lang: "fr".into(),
            granted,
            storage: Storage::open(&dir.join("storage.json")),
            hosts: Arc::new(Mutex::new(vec![host()])),
            fuel: 20_000_000,
        },
        move |output| {
            let _ = tx.send(output);
        },
    )
    .unwrap();
    // Le fil reste en vie tant que le `Worker` existe : on le garde pour la durée du test.
    std::mem::forget(worker);
    rx
}

fn next(rx: &mpsc::Receiver<Output>) -> Output {
    rx.recv_timeout(Duration::from_secs(30)).expect("an output")
}

fn text(output: Output) -> String {
    match output {
        Output::View(View::Text { text, .. }) => text,
        other => panic!("expected a text page, got {other:?}"),
    }
}

/// Init → demande la liste des hôtes et une valeur ; chaque réponse affiche une page.
fn asking_plugin() -> Vec<u8> {
    common::replies(
        &[
            (
                'i',
                r#"{"view":{"type":"text","text":"init"},"requests":[{"type":"hosts"},
                   {"type":"storage_set","key":"n","value":"1"},{"type":"storage_get","key":"n"}]}"#,
            ),
            ('h', r#"{"view":{"type":"text","text":"hosts"}}"#),
            ('s', r#"{"view":{"type":"text","text":"stored"}}"#),
            ('r', r#"{"view":{"type":"text","text":"refused"}}"#),
        ],
        "{}",
    )
}

#[test]
fn granted_requests_are_answered_in_order() {
    let dir = temp_dir("granted");
    let rx = start(
        asking_plugin(),
        vec![Permission::HostsRead, Permission::Storage],
        &dir,
    );
    assert_eq!(text(next(&rx)), "init");
    assert_eq!(text(next(&rx)), "hosts");
    assert_eq!(text(next(&rx)), "stored");
    assert_eq!(Storage::open(&dir.join("storage.json")).get("n"), Some("1"));
}

#[test]
fn requests_without_permission_are_refused_and_nothing_is_written() {
    let dir = temp_dir("refused");
    let rx = start(asking_plugin(), vec![], &dir);
    assert_eq!(text(next(&rx)), "init");
    for expected in ["hosts", "storage_set", "storage_get"] {
        match next(&rx) {
            Output::Refused { request, .. } => assert_eq!(request, expected),
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    for _ in 0..3 {
        assert_eq!(text(next(&rx)), "refused");
    }
    assert!(!dir.join("storage.json").exists());
}

#[test]
fn an_endless_chain_of_requests_stops_the_plugin() {
    let dir = temp_dir("chain");
    let wasm = common::replies(&[], r#"{"requests":[{"type":"hosts"}]}"#);
    let rx = start(wasm, vec![Permission::HostsRead], &dir);
    assert_eq!(next(&rx), Output::Stopped(Stop::RequestLoop));
}

#[test]
fn a_plugin_that_never_answers_is_stopped_with_a_reason() {
    let dir = temp_dir("loop");
    let rx = start(common::handler("(loop (br 0)) (i64.const 0)"), vec![], &dir);
    assert_eq!(next(&rx), Output::Stopped(Stop::Run(RunError::TooLong)));
}
