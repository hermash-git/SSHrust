//! Fil d'un plugin : demandes vérifiées contre les permissions, réponses renvoyées au plugin.

mod common;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sshrust_plugin::api::{HostInfo, Permission, Request, View};
use sshrust_plugin::worker::Start;
use sshrust_plugin::{Output, Refusal, RunError, Stop, Storage, Worker};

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
    start_docker(wasm, granted, Vec::new(), dir)
}

fn start_docker(
    wasm: Vec<u8>,
    granted: Vec<Permission>,
    docker_hosts: Vec<u64>,
    dir: &std::path::Path,
) -> mpsc::Receiver<Output> {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn(
        Start {
            id: "test".into(),
            wasm,
            lang: "fr".into(),
            granted,
            docker_hosts,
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

/// Init → une requête Docker vers l’hôte 7 puis vers l’hôte 8.
fn docker_plugin() -> Vec<u8> {
    common::replies(
        &[
            (
                'i',
                r#"{"view":{"type":"text","text":"init"},"requests":[
                   {"type":"docker","id":"a","host":7,"method":"GET","path":"/version"},
                   {"type":"docker","id":"b","host":8,"method":"GET","path":"/version"}]}"#,
            ),
            ('r', r#"{"view":{"type":"text","text":"refused"}}"#),
        ],
        "{}",
    )
}

#[test]
fn docker_requests_go_out_only_for_ticked_hosts() {
    let dir = temp_dir("docker");
    let rx = start_docker(docker_plugin(), vec![Permission::Docker], vec![7], &dir);
    assert_eq!(text(next(&rx)), "init");
    match next(&rx) {
        Output::Docker(Request::Docker { id, host, .. }) => {
            assert_eq!((id.as_str(), host), ("a", 7))
        }
        other => panic!("expected the request for host 7, got {other:?}"),
    }
    assert_eq!(
        next(&rx),
        Output::Refused {
            request: "docker",
            reason: Refusal::DockerHost(8)
        }
    );
    assert_eq!(text(next(&rx)), "refused");

    // Sans la permission, même un hôte coché est refusé.
    let rx = start_docker(docker_plugin(), vec![], vec![7, 8], &dir);
    assert_eq!(text(next(&rx)), "init");
    for _ in 0..2 {
        match next(&rx) {
            Output::Refused {
                request: "docker",
                reason: Refusal::NotGranted(Permission::Docker),
            } => {}
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
}

/// Init → pastille, état Tailscale et hôtes proposés (API 0.4).
fn tailscale_plugin() -> Vec<u8> {
    common::replies(
        &[(
            'i',
            r#"{"view":{"type":"text","text":"init"},"badge":{"text":"3 en ligne","tone":"success"},
               "requests":[{"type":"tailscale_status","id":"s"},
               {"type":"propose_hosts","hosts":[{"key":"n1","name":"web","address":"web.ts.net"}]}]}"#,
        )],
        "{}",
    )
}

#[test]
fn tailscale_and_proposed_hosts_go_to_the_app_only_with_their_permission() {
    let dir = temp_dir("tailscale");
    let rx = start(
        tailscale_plugin(),
        vec![Permission::TailscaleRead, Permission::HostsPropose],
        &dir,
    );
    assert_eq!(text(next(&rx)), "init");
    match next(&rx) {
        Output::Badge(badge) => assert_eq!(badge.text, "3 en ligne"),
        other => panic!("expected the badge, got {other:?}"),
    }
    assert!(matches!(
        next(&rx),
        Output::App(Request::TailscaleStatus { id }) if id == "s"
    ));
    match next(&rx) {
        Output::App(Request::ProposeHosts { hosts }) => assert_eq!(hosts[0].port, 22),
        other => panic!("expected the proposal, got {other:?}"),
    }

    let rx = start(tailscale_plugin(), vec![], &dir);
    assert_eq!(text(next(&rx)), "init");
    assert!(
        matches!(next(&rx), Output::Badge(_)),
        "pastille sans permission"
    );
    for (request, permission) in [
        ("tailscale_status", Permission::TailscaleRead),
        ("propose_hosts", Permission::HostsPropose),
    ] {
        assert_eq!(
            next(&rx),
            Output::Refused {
                request,
                reason: Refusal::NotGranted(permission)
            }
        );
    }
}
