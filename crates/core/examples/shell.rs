//! Petit client SSH interactif en ligne de commande, pour tester le cœur sans interface.
//!
//! ```text
//! cargo run -p sshrust-core --example shell -- <SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]
//! ```
//!
//! Sans `--key` : mot de passe. Les secrets ne passent jamais en argument (visibles dans `ps`) :
//! variables `SSHRUST_PASSWORD` / `SSHRUST_PASSPHRASE`, sinon les valeurs jetables du conteneur
//! de test. Une mauvaise empreinte affiche la vraie.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use crossterm::terminal;
use sshrust_core::{Auth, HostKeyPolicy, Session, ShellEvent, Target, Zeroizing};
use tokio::sync::mpsc;

const USAGE: &str = "usage : shell <SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]";

/// Rétablit le terminal (mode normal) même en cas d'erreur ou de panique.
struct RawModeGuard;

impl RawModeGuard {
    fn enable() -> std::io::Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

fn parse_args() -> Result<(Target, Auth), String> {
    let mut args = std::env::args().skip(1);
    let fingerprint = args.next().ok_or(USAGE)?;
    let mut target = Target {
        host: "127.0.0.1".into(),
        port: 2222,
        user: "test".into(),
        host_key: HostKeyPolicy::Fingerprint(fingerprint),
    };
    let mut key = None;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--key" => key = Some(PathBuf::from(value)),
            "--user" => target.user = value,
            "--host" => target.host = value,
            "--port" => target.port = value.parse().map_err(|_| "port invalide")?,
            _ => return Err(USAGE.into()),
        }
    }
    let secret = |var: &str, default: &str| {
        Zeroizing::new(std::env::var(var).unwrap_or_else(|_| default.into()))
    };
    let auth = match key {
        None => Auth::Password(secret("SSHRUST_PASSWORD", "sshrust-test")),
        Some(path) => Auth::Key {
            path,
            passphrase: Some(secret("SSHRUST_PASSPHRASE", "sshrust-key-pass")),
        },
    };
    Ok((target, auth))
}

#[tokio::main]
async fn main() {
    let (target, auth) = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    match run(&target, &auth).await {
        Ok(code) => {
            eprintln!("[session fermée, code de sortie : {code:?}]");
            std::process::exit(code.map_or(1, |c| c as i32));
        }
        Err(e) => {
            eprintln!("erreur : {e}");
            std::process::exit(1);
        }
    }
}

async fn run(target: &Target, auth: &Auth) -> Result<Option<u32>, Box<dyn std::error::Error>> {
    let session = Session::connect(target, auth).await?;
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let mut shell = session.open_shell(cols.into(), rows.into()).await?;

    let guard = RawModeGuard::enable()?;

    // stdin est bloquant : un thread dédié lit les octets bruts (déjà encodés par le
    // terminal en mode raw) et les transmet tels quels.
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buf = [0u8; 1024];
        while let Ok(n @ 1..) = stdin.read(&mut buf) {
            if input_tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    // Sondage de la taille : portable (pas de SIGWINCH sous Windows) et suffisant pour un CLI.
    let mut resize_tick = tokio::time::interval(Duration::from_millis(250));
    let mut size = (cols, rows);
    let mut stdout = std::io::stdout();

    let mut lost = None;
    let exit_status = loop {
        tokio::select! {
            event = shell.next_event() => match event {
                Some(ShellEvent::Output(bytes)) => {
                    let _ = stdout.write_all(&bytes);
                    let _ = stdout.flush();
                }
                Some(ShellEvent::Closed { exit_status, reason }) => {
                    lost = reason.is_unexpected().then(|| reason.to_string());
                    break exit_status;
                }
                None => break None,
            },
            Some(bytes) = input_rx.recv() => shell.write(&bytes).await?,
            _ = resize_tick.tick() => {
                if let Ok(new) = terminal::size()
                    && new != size
                {
                    size = new;
                    shell.resize(new.0.into(), new.1.into()).await?;
                }
            }
        }
    };

    drop(guard);
    if let Some(lost) = lost {
        eprintln!("[{lost}]");
    }
    session.disconnect().await?;
    Ok(exit_status)
}
