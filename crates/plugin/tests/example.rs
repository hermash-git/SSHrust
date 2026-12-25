//! Bout en bout avec le VRAI plugin d'exemple (`examples/plugin-hello`) compilé depuis Rust :
//! chargement, page, permissions accordées et refusées, stockage gardé entre deux lancements.
//!
//! Demande la cible WebAssembly : `rustup target add wasm32-unknown-unknown`.
//! `cargo test -p sshrust-plugin --test example -- --ignored --nocapture`

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sshrust_plugin::api::{Event, HostInfo, Permission, UiEvent, View};
use sshrust_plugin::runtime::FUEL_PER_EVENT;
use sshrust_plugin::worker::Start;
use sshrust_plugin::{Manifest, Output, Plugin, Storage, Worker};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Compile l'exemple (dossier de compilation à part : celui des tests reste libre).
fn build() -> Vec<u8> {
    let target_dir = root().join("target/plugin-example");
    let status = std::process::Command::new(env!("CARGO"))
        .current_dir(root())
        .args([
            "build",
            "-p",
            "sshrust-plugin-hello",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target_dir)
        .status()
        .expect("cargo");
    assert!(status.success(), "the example plugin did not build");
    std::fs::read(target_dir.join("wasm32-unknown-unknown/release/sshrust_plugin_hello.wasm"))
        .unwrap()
}

fn texts(view: &View, out: &mut Vec<String>) {
    match view {
        View::Column { children } | View::Row { children } | View::Card { children } => {
            children.iter().for_each(|c| texts(c, out));
        }
        View::Text { text, .. } | View::Badge { text, .. } => out.push(text.clone()),
        View::Log { lines } => out.extend(lines.iter().cloned()),
        View::Table { rows, .. } => out.extend(rows.iter().flat_map(|r| r.cells.clone())),
        _ => {}
    }
}

struct Running {
    worker: Worker,
    outputs: mpsc::Receiver<Output>,
}

impl Running {
    fn start(wasm: &[u8], granted: Vec<Permission>, storage: &Path) -> Self {
        let (tx, outputs) = mpsc::channel();
        let hosts = vec![HostInfo {
            id: 1,
            name: "web-01".into(),
            address: "10.0.0.11".into(),
            port: 22,
            user: "deploy".into(),
            folder: Some("Prod".into()),
            protocol: "ssh".into(),
        }];
        let worker = Worker::spawn(
            Start {
                id: "hello".into(),
                wasm: wasm.to_vec(),
                lang: "fr".into(),
                granted,
                storage: Storage::open(storage),
                hosts: Arc::new(Mutex::new(hosts)),
                docker_hosts: Vec::new(),
                fuel: FUEL_PER_EVENT,
            },
            move |o| {
                let _ = tx.send(o);
            },
        )
        .unwrap();
        Self { worker, outputs }
    }

    /// Textes de la dernière page reçue avant un silence de 300 ms (réponses aux demandes
    /// comprises), et les refus vus.
    fn settle(&self) -> (Vec<String>, Vec<&'static str>) {
        let mut page = Vec::new();
        let mut refused = Vec::new();
        let first = self
            .outputs
            .recv_timeout(Duration::from_secs(30))
            .expect("output");
        let mut next = Some(first);
        while let Some(output) = next {
            match output {
                Output::View(view) => {
                    page.clear();
                    texts(&view, &mut page);
                }
                Output::Refused { request, .. } => refused.push(request),
                Output::Stopped(stop) => panic!("plugin stopped: {stop}"),
                Output::Docker(request) | Output::App(request) => {
                    panic!("unexpected request: {request:?}")
                }
                Output::Badge(_) => {}
            }
            next = self.outputs.recv_timeout(Duration::from_millis(300)).ok();
        }
        (page, refused)
    }

    fn click(&self, id: &str) {
        self.worker
            .send(Event::Ui(UiEvent::Click { id: id.into() }));
    }
}

#[test]
#[ignore = "builds the example plugin (wasm32-unknown-unknown target needed)"]
fn the_example_plugin_runs_keeps_its_counter_and_respects_permissions() {
    let wasm = build();
    println!("plugin.wasm: {} KiB", wasm.len() / 1024);

    // Manifeste de l'exemple accepté tel quel.
    let manifest = Manifest::parse(
        &std::fs::read_to_string(root().join("examples/plugin-hello/plugin.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest.permissions,
        vec![Permission::HostsRead, Permission::Storage]
    );

    let started = Instant::now();
    let plugin = Plugin::load(&wasm).expect("the example loads: no import, right exports");
    println!("loaded in {:?}", started.elapsed());
    drop(plugin);

    let dir = std::env::temp_dir().join(format!("sshrust-example-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let storage = dir.join("storage.json");

    // Toutes les permissions : compteur enregistré, hôtes affichés.
    let run = Running::start(
        &wasm,
        vec![Permission::HostsRead, Permission::Storage],
        &storage,
    );
    let (page, _) = run.settle();
    assert!(page.contains(&"Bonjour !".to_owned()), "{page:?}");
    assert!(page.contains(&"0".to_owned()));
    run.click("plus");
    run.click("plus");
    let (page, _) = run.settle();
    assert!(page.contains(&"2".to_owned()), "{page:?}");
    run.click("hosts");
    let (page, refused) = run.settle();
    assert!(refused.is_empty());
    assert!(page.contains(&"web-01".to_owned()), "{page:?}");
    assert!(page.contains(&"10.0.0.11:22".to_owned()));
    let started = Instant::now();
    for _ in 0..50 {
        run.click("plus");
    }
    let (page, _) = run.settle();
    println!(
        "50 clicks handled and saved in {:?} (with the 300 ms settle)",
        started.elapsed()
    );
    assert!(page.contains(&"52".to_owned()));
    drop(run);

    // Relancé : le compteur est revenu du stockage.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(Storage::open(&storage).get("count"), Some("52"));
    let run = Running::start(
        &wasm,
        vec![Permission::HostsRead, Permission::Storage],
        &storage,
    );
    let (page, _) = run.settle();
    assert!(page.contains(&"52".to_owned()), "{page:?}");
    drop(run);

    // Aucune permission : la liste des hôtes est refusée, rien n'est écrit.
    let empty = dir.join("none.json");
    let run = Running::start(&wasm, vec![], &empty);
    let _ = run.settle();
    run.click("plus");
    run.click("hosts");
    let (page, refused) = run.settle();
    assert_eq!(refused, vec!["hosts"]);
    assert!(!page.contains(&"web-01".to_owned()));
    assert!(
        page.iter().any(|t| t.starts_with("refusé : hosts")),
        "{page:?}"
    );
    assert!(!empty.exists());
}

/// Copie du modèle `templates/plugin` (dépôt à part chez l'auteur) où le SDK vient de ce
/// dépôt-ci plutôt que du tag git, puis compilation comme le fait son workflow.
fn build_template() -> (Vec<u8>, String) {
    let src = root().join("templates/plugin");
    let work = root().join("target/plugin-template");
    let copy = work.join("plugin");
    let _ = std::fs::remove_dir_all(&copy);
    std::fs::create_dir_all(copy.join("src")).unwrap();
    for file in ["plugin.toml", "src/lib.rs"] {
        std::fs::copy(src.join(file), copy.join(file)).unwrap();
    }
    let sdk = root().join("crates/plugin-sdk").canonicalize().unwrap();
    let cargo = std::fs::read_to_string(src.join("Cargo.toml")).unwrap();
    let line = cargo
        .lines()
        .find(|l| l.starts_with("sshrust-plugin-sdk"))
        .expect("SDK dependency in the template");
    assert!(
        line.contains("tag = \"v"),
        "the template pins a SSHRUST tag: {line}"
    );
    let cargo = cargo.replace(
        line,
        &format!(
            "sshrust-plugin-sdk = {{ path = {:?} }}",
            sdk.display().to_string()
        ),
    );
    std::fs::write(copy.join("Cargo.toml"), cargo).unwrap();
    let status = std::process::Command::new(env!("CARGO"))
        .current_dir(&copy)
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(work.join("build"))
        .status()
        .expect("cargo");
    assert!(status.success(), "the template did not build");
    let wasm =
        std::fs::read(work.join("build/wasm32-unknown-unknown/release/my_sshrust_plugin.wasm"))
            .unwrap();
    let manifest = std::fs::read_to_string(src.join("plugin.toml")).unwrap();
    (wasm, manifest)
}

#[test]
#[ignore = "builds the plugin template (wasm32-unknown-unknown target needed)"]
fn the_plugin_template_builds_loads_and_keeps_its_counter() {
    let (wasm, manifest) = build_template();
    println!("template plugin.wasm: {} KiB", wasm.len() / 1024);
    // Manifeste du modèle valide, une fois la clé de l'auteur mise.
    let key = "RWQqECAwQFBgcBl/ayPhbIUyxqvIOPrNXqeJvgx2spIDNAOb+os9No1h";
    let manifest = Manifest::parse(&manifest.replace("RWQ...replace-me...", key)).unwrap();
    assert_eq!(manifest.permissions, vec![Permission::Storage]);
    Plugin::load(&wasm).expect("the template loads: no import, right exports");

    let dir = std::env::temp_dir().join(format!("sshrust-template-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let storage = dir.join("storage.json");
    let run = Running::start(&wasm, vec![Permission::Storage], &storage);
    let (page, _) = run.settle();
    assert!(page.contains(&"Compteur".to_owned()), "{page:?}");
    run.click("plus");
    run.click("plus");
    let (page, refused) = run.settle();
    assert!(refused.is_empty());
    assert!(page.contains(&"2".to_owned()), "{page:?}");
    drop(run);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(Storage::open(&storage).get("count"), Some("2"));
}

/// Compile le plugin Docker officiel (`plugins/docker`).
fn build_docker() -> Vec<u8> {
    let target_dir = root().join("target/plugin-example");
    let status = std::process::Command::new(env!("CARGO"))
        .current_dir(root())
        .args([
            "build",
            "-p",
            "sshrust-plugin-docker",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target_dir)
        .status()
        .expect("cargo");
    assert!(status.success(), "the Docker plugin did not build");
    std::fs::read(target_dir.join("wasm32-unknown-unknown/release/sshrust_plugin_docker.wasm"))
        .unwrap()
}

#[test]
#[ignore = "builds the Docker plugin (wasm32-unknown-unknown target needed)"]
fn the_docker_plugin_loads_and_asks_docker_only_once_shown() {
    use sshrust_plugin::api::Request;

    let manifest = Manifest::parse(
        &std::fs::read_to_string(root().join("plugins/docker/plugin.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.api, "0.5");
    assert!(manifest.permissions.contains(&Permission::Docker));
    let wasm = build_docker();
    println!("docker plugin.wasm: {} KiB", wasm.len() / 1024);
    let mut plugin = Plugin::load(&wasm).unwrap();
    let init = plugin
        .handle(&Event::Init {
            api: "0.5".into(),
            lang: "en".into(),
            granted: vec![Permission::Docker],
            docker_hosts: vec![3],
        })
        .unwrap();
    assert!(
        !init
            .requests
            .iter()
            .any(|r| r.permission() == Some(Permission::Docker)),
        "no Docker request before the page is shown: {:?}",
        init.requests
    );
    let open = plugin
        .handle(&Event::Open {
            section: "main".into(),
        })
        .unwrap();
    let paths: Vec<&str> = open
        .requests
        .iter()
        .filter_map(|r| match r {
            Request::Docker { host: 3, path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(paths, ["/containers/json?all=1", "/version"]);

    // 600 conteneurs : la page reste dans les limites de calcul et de taille du bac à sable.
    let list: Vec<serde_json::Value> = (0..600)
        .map(|i| {
            serde_json::json!({
                "Id": format!("{i:064}"), "Names": [format!("/service-{i}")],
                "Image": "ghcr.io/example/service:1.0", "State": "running",
                "Status": "Up 2 hours (healthy)", "Ports": [],
                "Labels": {"com.docker.compose.project": format!("project-{}", i / 4)},
            })
        })
        .collect();
    let list_id = open.requests.iter().find_map(|r| match r {
        Request::Docker { id, path, .. } if path.starts_with("/containers") => Some(id.clone()),
        _ => None,
    });
    let started = std::time::Instant::now();
    let read = plugin
        .handle(&Event::DockerReply {
            id: list_id.unwrap(),
            status: 200,
            body: serde_json::Value::Array(list).to_string(),
        })
        .unwrap();
    println!("600 containers: {} ms", started.elapsed().as_millis());
    assert!(read.view.unwrap().size().0 > 1000);
}

#[test]
#[ignore = "builds the Tailscale plugin (wasm32-unknown-unknown target needed)"]
fn the_tailscale_plugin_loads_reads_the_status_and_sets_its_badge() {
    use sshrust_plugin::api::{Machine, Request, Tailnet};

    let manifest = Manifest::parse(
        &std::fs::read_to_string(root().join("plugins/tailscale/plugin.toml")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.api, "0.4");
    let target_dir = root().join("target/plugin-example");
    let status = std::process::Command::new(env!("CARGO"))
        .current_dir(root())
        .args([
            "build",
            "-p",
            "sshrust-plugin-tailscale",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
        ])
        .arg(&target_dir)
        .status()
        .expect("cargo");
    assert!(status.success(), "the Tailscale plugin did not build");
    let wasm = std::fs::read(
        target_dir.join("wasm32-unknown-unknown/release/sshrust_plugin_tailscale.wasm"),
    )
    .unwrap();
    println!("tailscale plugin.wasm: {} KiB", wasm.len() / 1024);
    let mut plugin = Plugin::load(&wasm).unwrap();
    let init = plugin
        .handle(&Event::Init {
            api: "0.4".into(),
            lang: "en".into(),
            granted: manifest.permissions.clone(),
            docker_hosts: Vec::new(),
        })
        .unwrap();
    let id = match &init.requests[..] {
        [Request::TailscaleStatus { id }, Request::Hosts] => id.clone(),
        other => panic!("{other:?}"),
    };
    let machine = |id: &str, online| Machine {
        id: id.into(),
        name: id.into(),
        dns_name: format!("{id}.ts.net"),
        online,
        ..Machine::default()
    };
    let answered = plugin
        .handle(&Event::TailscaleStatus {
            id,
            status: Some(Tailnet {
                state: "Running".into(),
                self_id: "a".into(),
                machines: vec![machine("a", true), machine("b", true), machine("c", false)],
                ..Tailnet::default()
            }),
            error: None,
        })
        .unwrap();
    assert_eq!(answered.badge.unwrap().text, "2 online");
}
