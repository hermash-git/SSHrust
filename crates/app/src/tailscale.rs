//! État Tailscale de la machine LOCALE pour les plugins (`tailscale.read`, API 0.4).
//!
//! SSHRUST lance lui-même une commande FIXE, `tailscale status --json`, sans argument venu du
//! plugin, et ne lui donne que des champs filtrés : nom, MagicDNS, adresses, OS, en ligne,
//! tags, dernière connexion, état. Ni clé publique, ni adresse de connexion (`AuthURL`), ni
//! identifiant de compte. Fonctions bloquantes : à appeler dans `spawn_blocking`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use sshrust_plugin::api::{Machine, Tailnet};

/// Sortie lue au plus (un tailnet de quelques milliers de machines tient largement).
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
/// Délai maximal de la commande.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Machines données au plugin au plus.
pub const MAX_MACHINES: usize = 2000;
const MAX_FIELD: usize = 256;
const MAX_TAGS: usize = 32;
const MAX_IPS: usize = 8;

/// Échec, en anglais stable : c'est le texte reçu par le plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusError {
    NotInstalled,
    TimedOut,
    /// Tailscale a répondu par une erreur (démon arrêté…) : première ligne de sa sortie.
    Failed(String),
    Invalid,
}

impl std::fmt::Display for StatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str("not_installed"),
            Self::TimedOut => f.write_str("timeout"),
            Self::Failed(detail) => write!(f, "failed: {detail}"),
            Self::Invalid => f.write_str("invalid"),
        }
    }
}

/// Emplacements connus hors du `PATH` (applications Windows et macOS).
const KNOWN_PATHS: [&str; 2] = [
    r"C:\Program Files\Tailscale\tailscale.exe",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

/// Commande `tailscale` : `SSHRUST_TAILSCALE` (essais), puis le `PATH`, puis les
/// emplacements connus.
pub fn find() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SSHRUST_TAILSCALE") {
        return Some(PathBuf::from(path));
    }
    let name = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .chain(KNOWN_PATHS.iter().map(PathBuf::from))
        .find(|path| path.is_file())
}

/// Lance `tailscale status --json` et filtre la réponse.
pub fn status() -> Result<Tailnet, StatusError> {
    let program = find().ok_or(StatusError::NotInstalled)?;
    let (stdout, stderr, success) = run(&program)?;
    // Tailscale arrêté peut répondre en JSON avec un code d'échec : la réponse l'emporte.
    match parse_status(&stdout) {
        Ok(status) => Ok(status),
        Err(_) if !success => Err(StatusError::Failed(first_line(&stderr))),
        Err(e) => Err(e),
    }
}

fn run(program: &Path) -> Result<(Vec<u8>, Vec<u8>, bool), StatusError> {
    let mut command = Command::new(program);
    command
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW : pas de console qui s'ouvre une fraction de seconde.
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
            StatusError::NotInstalled
        }
        _ => StatusError::Failed(e.to_string()),
    })?;
    let read = |pipe: Option<Box<dyn Read + Send>>, max: u64| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(max).read_to_end(&mut out);
            }
            out
        })
    };
    let stdout = read(child.stdout.take().map(|p| Box::new(p) as _), MAX_OUTPUT);
    let stderr = read(child.stderr.take().map(|p| Box::new(p) as _), 4096);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StatusError::TimedOut);
            }
        }
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    Ok((stdout, stderr, status.success()))
}

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    clip(
        text.lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim(),
    )
}

/// Texte imprimable borné (aucun caractère de contrôle ne passe au plugin).
fn clip(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_FIELD)
        .collect()
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(clip)
        .unwrap_or_default()
}

fn texts(value: &Value, key: &str, max: usize) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .take(max)
                .map(clip)
                .collect()
        })
        .unwrap_or_default()
}

fn machine(node: &Value) -> Option<Machine> {
    let id = text(node, "ID");
    let name = text(node, "HostName");
    if id.is_empty() && name.is_empty() {
        return None;
    }
    let last_seen = text(node, "LastSeen");
    Some(Machine {
        id,
        name,
        dns_name: text(node, "DNSName").trim_end_matches('.').to_owned(),
        ips: texts(node, "TailscaleIPs", MAX_IPS),
        os: text(node, "OS"),
        online: node.get("Online").and_then(Value::as_bool).unwrap_or(false),
        tags: texts(node, "Tags", MAX_TAGS),
        // Tailscale écrit l'an 1 pour « jamais » (ou pour la machine locale).
        last_seen: if last_seen.starts_with("0001-") {
            String::new()
        } else {
            last_seen
        },
    })
}

/// Lit la sortie JSON de `tailscale status --json` (champs filtrés).
pub fn parse_status(json: &[u8]) -> Result<Tailnet, StatusError> {
    let root: Value = serde_json::from_slice(json).map_err(|_| StatusError::Invalid)?;
    let state = text(&root, "BackendState");
    if state.is_empty() {
        return Err(StatusError::Invalid);
    }
    let mut machines = Vec::new();
    let mut self_id = String::new();
    if let Some(me) = root.get("Self").and_then(machine) {
        self_id = me.id.clone();
        machines.push(me);
    }
    if let Some(peers) = root.get("Peer").and_then(Value::as_object) {
        let mut peers: Vec<Machine> = peers.values().filter_map(machine).collect();
        peers.sort_by_key(|m| m.name.to_lowercase());
        machines.extend(peers);
    }
    machines.truncate(MAX_MACHINES);
    Ok(Tailnet {
        state,
        magic_dns_suffix: text(&root, "MagicDNSSuffix"),
        self_id,
        machines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Forme de `tailscale status --json` (1.7x), valeurs inventées.
    pub(crate) const SAMPLE: &str = r#"{
      "Version": "1.76.1-t1234",
      "BackendState": "Running",
      "AuthURL": "https://login.tailscale.com/a/secret",
      "TailscaleIPs": ["100.64.0.1"],
      "Self": {
        "ID": "n1", "PublicKey": "nodekey:aaaa", "HostName": "pi",
        "DNSName": "pi.tail1234.ts.net.", "OS": "linux",
        "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"],
        "Online": true, "LastSeen": "0001-01-01T00:00:00Z"
      },
      "Peer": {
        "nodekey:bbbb": {
          "ID": "n3", "PublicKey": "nodekey:bbbb", "HostName": "web\u001b[31m",
          "DNSName": "web.tail1234.ts.net.", "OS": "linux",
          "TailscaleIPs": ["100.64.0.3"], "Online": false,
          "Tags": ["tag:prod", "tag:web"], "LastSeen": "2026-12-20T10:00:00Z"
        },
        "nodekey:cccc": {
          "ID": "n2", "PublicKey": "nodekey:cccc", "HostName": "Laptop",
          "DNSName": "laptop.tail1234.ts.net.", "OS": "windows",
          "TailscaleIPs": ["100.64.0.2"], "Online": true
        }
      },
      "MagicDNSSuffix": "tail1234.ts.net",
      "User": {"1": {"LoginName": "someone@example.com"}}
    }"#;

    #[test]
    fn the_status_is_filtered_and_sorted() {
        let net = parse_status(SAMPLE.as_bytes()).unwrap();
        assert_eq!(net.state, "Running");
        assert_eq!(net.magic_dns_suffix, "tail1234.ts.net");
        assert_eq!(net.self_id, "n1");
        let names: Vec<_> = net.machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            ["pi", "Laptop", "web[31m"],
            "soi d'abord, puis par nom"
        );
        let web = &net.machines[2];
        assert_eq!(web.dns_name, "web.tail1234.ts.net");
        assert_eq!(web.tags, ["tag:prod", "tag:web"]);
        assert!(!web.online);
        assert_eq!(web.last_seen, "2026-12-20T10:00:00Z");
        assert_eq!(net.machines[0].last_seen, "", "an 1 = inconnu");
        // Rien de ce qui n'est pas listé ne passe : clés, adresse de connexion, comptes.
        let json = serde_json::to_string(&net).unwrap();
        for hidden in ["nodekey", "login.tailscale", "example.com", "\u{1b}"] {
            assert!(!json.contains(hidden), "{hidden} ne doit pas passer");
        }
    }

    #[test]
    fn bad_answers_are_refused() {
        assert_eq!(parse_status(b"not json"), Err(StatusError::Invalid));
        assert_eq!(parse_status(b"{}"), Err(StatusError::Invalid));
        let stopped = parse_status(br#"{"BackendState":"Stopped"}"#).unwrap();
        assert_eq!(stopped.state, "Stopped");
        assert!(stopped.machines.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_command_is_run_with_fixed_arguments_and_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::plugins::tests::temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let echo = script(
            "ok",
            &format!("[ \"$*\" = 'status --json' ] || exit 9\ncat <<'EOF'\n{SAMPLE}\nEOF"),
        );
        let (out, _, ok) = run(&echo).unwrap();
        assert!(ok);
        assert_eq!(parse_status(&out).unwrap().machines.len(), 3);
        let down = script(
            "down",
            "echo 'failed to connect to local tailscaled; it doesn’t appear to be running' >&2\nexit 1",
        );
        let (out, err, ok) = run(&down).unwrap();
        assert!(!ok && out.is_empty());
        assert!(first_line(&err).starts_with("failed to connect"));
        assert_eq!(
            run(&dir.join("absent")).unwrap_err(),
            StatusError::NotInstalled
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
