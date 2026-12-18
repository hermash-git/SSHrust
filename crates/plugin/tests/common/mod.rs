//! Petits plugins de test écrits en texte WebAssembly.

#![allow(dead_code)]

/// Échappe un texte pour une chaîne WAT (tout en `\hh`, sans surprise).
fn wat_string(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:02x}")).collect()
}

/// Plugin qui répond un JSON fixe selon le type de l'événement : la lettre lue est le 1er
/// caractère du type (`{"type":"init"…` → `i`), `default` pour les autres.
pub fn replies(by_kind: &[(char, &str)], default: &str) -> Vec<u8> {
    let mut data = String::new();
    let mut branches = String::new();
    let mut at = 1024usize;
    let mut place = |json: &str, data: &mut String| {
        data.push_str(&format!(
            "(data (i32.const {at}) \"{}\")\n",
            wat_string(json.as_bytes())
        ));
        let packed = ((at as u64) << 32) | json.len() as u64;
        at += json.len() + 16;
        packed as i64
    };
    for (kind, json) in by_kind {
        let packed = place(json, &mut data);
        branches.push_str(&format!(
            "(if (i32.eq (local.get $c) (i32.const {})) (then (return (i64.const {packed}))))\n",
            *kind as u32
        ));
    }
    let fallback = place(default, &mut data);
    let wat = format!(
        r#"(module
  (memory (export "memory") 4)
  {data}
  (func (export "sshrust_api") (result i32) i32.const 1)
  (func (export "sshrust_alloc") (param i32) (result i32) i32.const 131072)
  (func (export "sshrust_handle") (param $p i32) (param $l i32) (result i64)
    (local $c i32)
    (local.set $c (i32.load8_u offset=9 (local.get $p)))
    {branches}
    (i64.const {fallback})))"#
    );
    wat::parse_str(&wat).expect("valid WAT")
}

/// Plugin dont `sshrust_handle` a ce corps (doit laisser un i64).
pub fn handler(body: &str) -> Vec<u8> {
    module(&format!(
        r#"(func (export "sshrust_handle") (param $p i32) (param $l i32) (result i64) {body})"#
    ))
}

/// Module complet avec mémoire, `sshrust_api` (1) et `sshrust_alloc`, plus `extra`.
pub fn module(extra: &str) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
  (memory (export "memory") 4)
  (func (export "sshrust_api") (result i32) i32.const 1)
  (func (export "sshrust_alloc") (param i32) (result i32) i32.const 131072)
  {extra})"#
    ))
    .expect("valid WAT")
}
