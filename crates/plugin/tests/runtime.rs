//! Bac à sable : chargement, limites de calcul et de mémoire, réponses vérifiées.

mod common;

use std::time::Instant;

use sshrust_plugin::api::{API, Event, Permission, View};
use sshrust_plugin::{LoadError, Plugin, RunError};

fn init() -> Event {
    Event::Init {
        api: API.into(),
        lang: "fr".into(),
        granted: vec![Permission::Storage],
        docker_hosts: Vec::new(),
    }
}

#[test]
fn a_well_formed_plugin_answers_with_a_page() {
    let wasm = common::replies(
        &[('i', r#"{"view":{"type":"text","text":"Bonjour"}}"#)],
        "{}",
    );
    let mut plugin = Plugin::load(&wasm).unwrap();
    let response = plugin.handle(&init()).unwrap();
    assert_eq!(
        response.view,
        Some(View::Text {
            text: "Bonjour".into(),
            style: Default::default()
        })
    );
    let response = plugin
        .handle(&Event::Open {
            section: "main".into(),
        })
        .unwrap();
    assert_eq!(response.view, None);
}

#[test]
fn an_endless_loop_is_stopped() {
    // Le vrai calcul permis : la durée affichée sert à le calibrer (~1 s en version optimisée).
    let mut plugin = Plugin::load(&common::handler("(loop (br 0)) (i64.const 0)")).unwrap();
    let started = Instant::now();
    assert_eq!(plugin.handle(&init()), Err(RunError::TooLong));
    let took = started.elapsed();
    println!("endless loop stopped after {took:?}");
    // La limite est un compte d’instructions, pas une durée : sur une machine chargée (tous
    // les tests en parallèle) l’horloge avance plus vite. La borne attrape seulement une vraie
    // régression (wasmi non optimisé : 250 s) ; wasmi est optimisé même en débogage.
    assert!(took.as_secs_f64() < 10.0, "stopped after {took:?}");
    assert!(plugin.is_stopped());
    assert_eq!(plugin.handle(&init()), Err(RunError::Stopped));
}

#[test]
fn growing_memory_past_the_limit_stops_the_plugin() {
    // 2 000 pages de 64 Kio = 125 Mio > 64 Mio.
    let mut plugin = Plugin::load(&common::handler(
        "(drop (memory.grow (i32.const 2000))) (i64.const 0)",
    ))
    .unwrap();
    assert_eq!(plugin.handle(&init()), Err(RunError::TooMuchMemory));
    // Une mémoire initiale trop grande est refusée dès le chargement.
    let big = wat::parse_str(
        r#"(module (memory (export "memory") 2000)
          (func (export "sshrust_api") (result i32) i32.const 1)
          (func (export "sshrust_alloc") (param i32) (result i32) i32.const 0)
          (func (export "sshrust_handle") (param i32 i32) (result i64) i64.const 0))"#,
    )
    .unwrap();
    assert!(matches!(Plugin::load(&big), Err(LoadError::Start(_))));
}

#[test]
fn imports_are_refused() {
    let wasm = wat::parse_str(
        r#"(module (import "env" "open_file" (func)) (import "wasi" "fd_write" (func))
          (memory (export "memory") 1))"#,
    )
    .unwrap();
    assert_eq!(
        Plugin::load(&wasm).err(),
        Some(LoadError::Imports("env.open_file, wasi.fd_write".into()))
    );
}

#[test]
fn a_start_function_is_refused() {
    let wasm = common::module(
        r#"(func $boot) (start $boot)
           (func (export "sshrust_handle") (param i32 i32) (result i64) i64.const 0)"#,
    );
    assert!(matches!(
        Plugin::load(&wasm),
        Err(LoadError::Invalid(_) | LoadError::Start(_))
    ));
}

#[test]
fn exports_and_api_version_are_checked() {
    let missing = common::module("");
    assert!(matches!(
        Plugin::load(&missing),
        Err(LoadError::Export(e)) if e.starts_with("sshrust_handle")
    ));
    let wrong_type =
        common::module(r#"(func (export "sshrust_handle") (param i32) (result i32) i32.const 0)"#);
    assert!(matches!(
        Plugin::load(&wrong_type),
        Err(LoadError::Export(_))
    ));
    let future = wat::parse_str(
        r#"(module (memory (export "memory") 1)
          (func (export "sshrust_api") (result i32) i32.const 2)
          (func (export "sshrust_alloc") (param i32) (result i32) i32.const 0)
          (func (export "sshrust_handle") (param i32 i32) (result i64) i64.const 0))"#,
    )
    .unwrap();
    assert_eq!(
        Plugin::load(&future).err(),
        Some(LoadError::Api {
            found: 2,
            supported: 1
        })
    );
    assert!(matches!(
        Plugin::load(b"not wasm"),
        Err(LoadError::Invalid(_))
    ));
}

#[test]
fn bad_responses_stop_the_plugin() {
    let cases = [
        // JSON invalide.
        common::replies(&[], "{not json"),
        // Demande inconnue (permission inventée).
        common::replies(&[], r#"{"requests":[{"type":"secrets_read"}]}"#),
        // Champ secret : n'existe pas en 0.1.
        common::replies(&[], r#"{"view":{"type":"password","id":"p"}}"#),
    ];
    for wasm in cases {
        let mut plugin = Plugin::load(&wasm).unwrap();
        assert!(matches!(
            plugin.handle(&init()),
            Err(RunError::BadResponse(_))
        ));
        assert!(plugin.is_stopped());
    }
    // Adresse hors de la mémoire, longueur au-delà de 4 Mio.
    for packed in [(1u64 << 40) | 10, 5 * 1024 * 1024] {
        let mut plugin =
            Plugin::load(&common::handler(&format!("(i64.const {})", packed as i64))).unwrap();
        assert!(matches!(
            plugin.handle(&init()),
            Err(RunError::BadResponse(_))
        ));
    }
}

#[test]
fn oversized_pages_are_refused() {
    let texts: Vec<String> = (0..5_001)
        .map(|_| r#"{"type":"space"}"#.to_owned())
        .collect();
    let wide = format!(
        r#"{{"view":{{"type":"column","children":[{}]}}}}"#,
        texts.join(",")
    );
    let deep = format!(
        r#"{{"view":{}{}{}}}"#,
        r#"{"type":"column","children":["#.repeat(40),
        r#"{"type":"space"}"#,
        "]}".repeat(40)
    );
    let long_text = format!(
        r#"{{"view":{{"type":"text","text":"{}"}}}}"#,
        "a".repeat(70_000)
    );
    let requests = format!(
        r#"{{"requests":[{}]}}"#,
        vec![r#"{"type":"hosts"}"#; 65].join(",")
    );
    for json in [wide, deep, long_text, requests] {
        let mut plugin = Plugin::load(&common::replies(&[], &json)).unwrap();
        assert!(
            matches!(plugin.handle(&init()), Err(RunError::BadResponse(_))),
            "{}",
            &json[..60]
        );
    }
}

#[test]
fn a_trap_is_reported_as_a_crash() {
    let mut plugin = Plugin::load(&common::handler("unreachable")).unwrap();
    assert!(matches!(plugin.handle(&init()), Err(RunError::Crashed(_))));
}

#[test]
fn endless_recursion_is_a_crash_of_the_plugin_not_of_sshrust() {
    let wasm = common::module(
        r#"(func $down (call $down))
           (func (export "sshrust_handle") (param i32 i32) (result i64)
             (call $down) (i64.const 0))"#,
    );
    let mut plugin = Plugin::load(&wasm).unwrap();
    assert!(matches!(
        plugin.handle(&init()),
        Err(RunError::Crashed(_) | RunError::TooLong)
    ));
}
