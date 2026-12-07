//! Mesure du coût réel (scrypt, réglé par age) de la création et de l'ouverture du coffre.
//!
//! `cargo run --release -p sshrust-vault --example kdf_timing`

use std::time::Instant;

use sshrust_vault::Vault;
use sshrust_vault::secrecy::SecretString;

fn main() {
    let dir = std::env::temp_dir().join(format!("sshrust-kdf-timing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("vault.age");
    let _ = std::fs::remove_file(&path);
    let master = || SecretString::from("mot de passe de mesure".to_owned());

    let start = Instant::now();
    Vault::create(&path, master()).unwrap();
    println!("création  : {:.2} s", start.elapsed().as_secs_f64());

    let start = Instant::now();
    Vault::unlock(&path, master()).unwrap();
    println!("ouverture : {:.2} s", start.elapsed().as_secs_f64());

    std::fs::remove_file(&path).unwrap();
}
