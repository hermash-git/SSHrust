//! Point d'entrée de SSHRUST.
//!
//! TEMPORAIRE (jusqu'à la liste d'hôtes de l'étape 4) : une cible de test peut être passée
//! en argument, `sshrust <SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]`.
//! Secrets : `SSHRUST_PASSWORD` / `SSHRUST_PASSPHRASE`, sinon ceux du conteneur de test.

use sshrust_app::app::{App, WINDOW};
use sshrust_app::fonts;
use sshrust_app::session::Connection;
use sshrust_core::Target;

const USAGE: &str = "usage : sshrust [<SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]]";

fn parse_args() -> Result<Option<Connection>, String> {
    let mut args = std::env::args().skip(1);
    let Some(fingerprint) = args.next() else {
        return Ok(None);
    };
    let mut connection = Connection {
        target: Target {
            host: "127.0.0.1".into(),
            port: 2222,
            user: "test".into(),
            host_fingerprint: fingerprint,
        },
        key: None,
    };
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        let target = &mut connection.target;
        match flag.as_str() {
            "--key" => connection.key = Some(value.into()),
            "--user" => target.user = value,
            "--host" => target.host = value,
            "--port" => target.port = value.parse().map_err(|_| "port invalide")?,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(Some(connection))
}

fn main() -> iced::Result {
    let test_target = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let boot = move || App::new(test_target.clone());
    fonts::ALL
        .into_iter()
        .fold(
            iced::application(boot, App::update, App::view),
            |app, font| app.font(font),
        )
        .default_font(fonts::UI)
        .subscription(App::subscription)
        .title(App::title)
        .theme(App::iced_theme)
        .window_size(WINDOW)
        .run()
}
