//! Mode capture : `SSHRUST_SCREENSHOT=<dossier>` lance l'application sur des données de
//! DÉMONSTRATION (hôtes fictifs aux adresses réservées à la documentation, terminal et SFTP
//! sans réseau), capture sa propre fenêtre en PNG pour chaque scène, puis quitte.
//!
//! Aucun fichier réel n'est lu ni écrit : tout passe par un dossier temporaire vide.
//!
//! Langue : `SSHRUST_SCREENSHOT_LANG=en` (ou `fr`, par défaut) ; les données de démonstration
//! suivent la langue.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::{Task, window};
use sshrust_core::{
    Entry, EntryKind, Folder, HighlightColor, Host, HostAuth, HostKeyPolicy, HostStore, Target,
};

use crate::app::{App, Message, Modal};
use crate::form::{HostForm, Probe};
use crate::i18n::{self, Lang};
use crate::session::{Connection, SecretSlot};
use crate::settings::{Settings, ThemeChoice};
use crate::settings_view::{Section, SettingsPage};
use crate::sftp_tab::{SftpState, SftpTab};
use crate::storage::{Paths, now_secs};
use crate::tab::{Tab, TabState};

/// Scènes capturées, dans l'ordre (nom du fichier PNG).
pub const SCENES: [&str; 29] = [
    "01-accueil",
    "02-formulaire",
    "03-terminal",
    "04-sftp",
    "05-cle-inconnue",
    "06-reglages",
    "07-verrouillage",
    "08-cle-modifiee",
    "09-accueil-clair",
    "10-terminal-clair",
    "11-trousseau",
    "12-tunnels",
    "13-snippets",
    "14-palette",
    "15-mises-a-jour",
    "16-surlignage",
    "17-reglages-surlignage",
    "18-barre-boutons",
    "19-reglages-journaux",
    "20-volets",
    "21-dossiers",
    "22-reglages-dossier",
    "23-actions",
    "24-telnet",
    "25-formulaire-telnet",
    "26-serie",
    "27-formulaire-serie",
    "28-mots-de-passe",
    "30-fenetre-snippets",
];

/// Dossier de sortie demandé, s'il y en a un.
pub fn requested_dir() -> Option<PathBuf> {
    std::env::var_os("SSHRUST_SCREENSHOT").map(PathBuf::from)
}

/// Langue des captures (français par défaut).
fn requested_lang() -> Lang {
    std::env::var("SSHRUST_SCREENSHOT_LANG").map_or(Lang::Fr, |tag| Lang::from_locale(&tag))
}

/// Donnée de démonstration dans la langue des captures (noms d'hôtes, snippets…).
fn tr(fr: &'static str, en: &'static str) -> &'static str {
    match i18n::current() {
        Lang::Fr => fr,
        Lang::En => en,
    }
}

/// Clé publique fictive (Ed25519) pour la modale « clé inconnue ».
const DEMO_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPkAnffpA+KhYd6Qd0ONW1c6iXpSnnjRK+KzSXf6szJW";

fn demo_host(
    id: u64,
    name: &str,
    user: &str,
    address: &str,
    group: &str,
    tags: &[&str],
    ago: u64,
) -> Host {
    Host {
        passwords: Vec::new(),
        id,
        name: name.into(),
        address: address.into(),
        port: 22,
        user: user.into(),
        auth: HostAuth::Agent,
        group: Some(group.into()),
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        fingerprint: None,
        last_connected: (ago > 0).then(|| now_secs().saturating_sub(ago)),
        tunnels: Vec::new(),
        jump: None,
        import_jump: None,
        highlights: Vec::new(),
        buttons: Vec::new(),
        log: false,
        color: None,
        actions: Vec::new(),
        protocol: Default::default(),
        serial: None,
    }
}

/// Contenu du terminal de démonstration (séquences ANSI, comme un vrai shell).
const TERMINAL_DEMO_EN: &str = "\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ ls -la --color\r\n\
total 48\r\n\
drwxr-xr-x  6 deploy deploy 4096 Dec  8 09:12 \x1b[1;34m.\x1b[0m\r\n\
drwxr-xr-x 12 deploy deploy 4096 Dec  2 17:40 \x1b[1;34m..\x1b[0m\r\n\
-rw-r--r--  1 deploy deploy  812 Dec  8 09:10 Cargo.toml\r\n\
drwxr-xr-x  3 deploy deploy 4096 Dec  8 09:12 \x1b[1;34mconfig\x1b[0m\r\n\
-rwxr-xr-x  1 deploy deploy 2316 Dec  6 11:05 \x1b[1;32mdeploy.sh\x1b[0m\r\n\
drwxr-xr-x  2 deploy deploy 4096 Dec  8 08:59 \x1b[1;34mlogs\x1b[0m\r\n\
-rw-r--r--  1 deploy deploy 1043 Dec  1 14:22 README.md\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ git log --oneline -4\r\n\
\x1b[33m4f2a9c1\x1b[0m (\x1b[1;36mHEAD -> main\x1b[0m) feat: response cache\r\n\
\x1b[33m9b07e3d\x1b[0m fix: database connection timeout\r\n\
\x1b[33m1c88d20\x1b[0m docs: deployment guide\r\n\
\x1b[33m7e51b6a\x1b[0m chore: update dependencies\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ systemctl status app --no-pager | head -3\r\n\
\x1b[1;32m●\x1b[0m app.service - Web application\r\n\
\x20    Loaded: loaded (/etc/systemd/system/app.service; enabled)\r\n\
\x20    Active: \x1b[1;32mactive (running)\x1b[0m since Mon 2026-12-07 18:02:11 CET\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ ";

const TERMINAL_DEMO: &str = "\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ ls -la --color\r\n\
total 48\r\n\
drwxr-xr-x  6 deploy deploy 4096 déc.  8 09:12 \x1b[1;34m.\x1b[0m\r\n\
drwxr-xr-x 12 deploy deploy 4096 déc.  2 17:40 \x1b[1;34m..\x1b[0m\r\n\
-rw-r--r--  1 deploy deploy  812 déc.  8 09:10 Cargo.toml\r\n\
drwxr-xr-x  3 deploy deploy 4096 déc.  8 09:12 \x1b[1;34mconfig\x1b[0m\r\n\
-rwxr-xr-x  1 deploy deploy 2316 déc.  6 11:05 \x1b[1;32mdeploy.sh\x1b[0m\r\n\
drwxr-xr-x  2 deploy deploy 4096 déc.  8 08:59 \x1b[1;34mlogs\x1b[0m\r\n\
-rw-r--r--  1 deploy deploy 1043 déc.  1 14:22 README.md\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ git log --oneline -4\r\n\
\x1b[33m4f2a9c1\x1b[0m (\x1b[1;36mHEAD -> main\x1b[0m) feat: cache des réponses\r\n\
\x1b[33m9b07e3d\x1b[0m fix: délai de connexion à la base\r\n\
\x1b[33m1c88d20\x1b[0m docs: guide de déploiement\r\n\
\x1b[33m7e51b6a\x1b[0m chore: mise à jour des dépendances\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ systemctl status app --no-pager | head -3\r\n\
\x1b[1;32m●\x1b[0m app.service - Application web\r\n\
\x20    Loaded: loaded (/etc/systemd/system/app.service; enabled)\r\n\
\x20    Active: \x1b[1;32mactive (running)\x1b[0m since lun. 2026-12-07 18:02:11 CET\r\n\
\r\n\
\x1b[1;32mdeploy@web-01\x1b[0m:\x1b[1;34m~/app\x1b[0m$ ";

fn entry(name: &str, kind: EntryKind, size: u64, ago: u64) -> Entry {
    Entry {
        name: name.into(),
        kind,
        size,
        modified: Some(now_secs().saturating_sub(ago)),
        permissions: Some(if kind == EntryKind::Dir { 0o755 } else { 0o644 }),
    }
}

impl App {
    /// Application de démonstration : dossier temporaire vide, hôtes fictifs, onglets sans
    /// connexion. `None` si le dossier temporaire ne peut pas être créé.
    pub fn demo() -> Option<Self> {
        i18n::set(requested_lang());
        let root = std::env::temp_dir().join(format!("sshrust-demo-{}", std::process::id()));
        std::fs::create_dir_all(&root).ok()?;
        let paths = Paths {
            hosts_file: root.join("hosts.toml"),
            home: root.join("home"),
            ssh_config: root.join("ssh_config"),
            known_hosts: root.join("known_hosts"),
            ssh_known_hosts: root.join("openssh_known_hosts"),
            vault_file: root.join("vault.age"),
        };
        let mut app = Self::with(Some(paths.clone()), Settings::default(), None);
        let mut store = HostStore::load(&paths.hosts_file).ok()?;
        for host in [
            demo_host(
                1,
                "web-01",
                "deploy",
                "203.0.113.10",
                "Production",
                &["prod"],
                420,
            ),
            demo_host(
                2,
                "web-02",
                "deploy",
                "203.0.113.11",
                "Production",
                &["prod"],
                86_400,
            ),
            demo_host(
                3,
                tr("base-de-données", "database"),
                "postgres",
                "198.51.100.20",
                "Production",
                &["prod", tr("bdd", "db")],
                3 * 86_400,
            ),
            demo_host(
                4,
                tr("sauvegarde", "backup"),
                "backup",
                "198.51.100.40",
                tr("Interne", "Internal"),
                &[tr("maison", "home")],
                0,
            ),
            demo_host(
                5,
                tr("intégration", "ci-runner"),
                "ci",
                "192.0.2.15",
                tr("Interne", "Internal"),
                &["dev"],
                7_200,
            ),
        ] {
            store.upsert(host);
        }
        app.store = Ok(store);
        app.selected = Some(1);
        app.ssh_config_new = 4;

        let connection = Connection {
            host_id: 1,
            target: Target {
                host: "203.0.113.10".into(),
                port: 22,
                user: "deploy".into(),
                host_key: HostKeyPolicy::Fingerprint("SHA256:démonstration".into()),
            },
            auth: HostAuth::Agent,
            jumps: Vec::new(),
            log: None,
            protocol: sshrust_core::Protocol::Ssh,
            serial: None,
            exec: None,
            local: None,
        };
        let grid = app.demo_grid();
        let mut terminal = Tab::new(
            100,
            "web-01".into(),
            connection.clone(),
            SecretSlot::default(),
            grid,
            app.theme.terminal_palette(),
        );
        terminal.demo = true;
        terminal.algorithms = Some(sshrust_core::Algorithms {
            kex: "mlkem768x25519-sha256".into(),
            host_key: "ssh-ed25519".into(),
            cipher: "chacha20-poly1305@openssh.com".into(),
        });
        terminal.state = TabState::Connected {
            since: Instant::now() - Duration::from_secs(754),
        };
        terminal.show(tr(TERMINAL_DEMO, TERMINAL_DEMO_EN).as_bytes());
        app.tabs.push(terminal);

        let mut sftp = SftpTab::new(
            101,
            "SFTP · web-01".into(),
            connection,
            SecretSlot::default(),
            Path::new("/home/demo"),
        );
        sftp.demo = true;
        sftp.state = SftpState::Ready;
        sftp.local.error = None;
        sftp.local.path = tr("/home/demo/Projets/app", "/home/demo/Projects/app").into();
        sftp.local.path_input = sftp.local.path.clone();
        sftp.local.entries = vec![
            entry("assets", EntryKind::Dir, 0, 3_600),
            entry("config", EntryKind::Dir, 0, 86_400),
            entry("app-1.4.2.tar.gz", EntryKind::File, 48_234_000, 600),
            entry("deploy.sh", EntryKind::File, 2_316, 2 * 86_400),
            entry("notes.md", EntryKind::File, 4_120, 5 * 86_400),
        ];
        // Sélection multiple : une archive et un dossier entier.
        sftp.local.selected = ["app-1.4.2.tar.gz".to_owned(), "assets".to_owned()].into();
        sftp.remote.path = "/home/deploy/releases".into();
        sftp.remote.path_input = sftp.remote.path.clone();
        sftp.remote.entries = vec![
            entry("1.4.0", EntryKind::Dir, 0, 20 * 86_400),
            entry("1.4.1", EntryKind::Dir, 0, 6 * 86_400),
            entry("app-1.4.1.tar.gz", EntryKind::File, 47_901_000, 6 * 86_400),
            entry("CHANGELOG.md", EntryKind::File, 9_870, 6 * 86_400),
        ];
        sftp.start_transfer(
            crate::sftp_session::Direction::Upload,
            sftp.local.path.clone().into(),
            "/home/deploy/releases".into(),
            vec!["app-1.4.2.tar.gz".into(), "assets".into()],
            false,
        );
        if let Some(transfer) = &mut sftp.transfer {
            transfer.progress = sshrust_core::BatchProgress {
                done: 31_000_000,
                total: 52_400_000,
                index: 1,
                count: 14,
                current: "app-1.4.2.tar.gz".into(),
            };
            transfer.started = Instant::now() - Duration::from_millis(1_400);
        }
        use crate::sftp_session::Direction;
        use crate::sftp_tab::Finished;
        sftp.history = vec![
            Finished {
                direction: Direction::Upload,
                name: "deploy.sh".into(),
                destination: "/home/deploy/releases".into(),
                result: Ok(sshrust_core::BatchSummary {
                    files: 1,
                    bytes: 2_316,
                    ..Default::default()
                }),
            },
            Finished {
                direction: Direction::Download,
                name: "CHANGELOG.md".into(),
                destination: tr("/home/demo/Projets/app", "/home/demo/Projects/app").into(),
                result: Ok(sshrust_core::BatchSummary {
                    files: 1,
                    bytes: 9_870,
                    ..Default::default()
                }),
            },
        ];
        app.sftp_tabs.push(sftp);
        app.next_id = 200;
        Some(app)
    }

    fn demo_grid(&self) -> (usize, usize) {
        crate::app::terminal_grid(crate::app::WINDOW, &self.theme, &self.metrics, false)
    }

    /// Met l'interface dans l'état de la scène `index`.
    fn stage(&mut self, index: usize) {
        self.modal = None;
        self.form = None;
        self.lock_screen = None;
        self.set_active(None);
        match SCENES[index] {
            "01-accueil" => {}
            "02-formulaire" => {
                if let (Some(host), Some(paths)) = (self.host(1).cloned(), self.paths.clone()) {
                    let mut form = HostForm::edit(&host, paths.home.clone(), paths.known_hosts());
                    form.probe = Probe::Verified;
                    self.form = Some(form);
                }
            }
            "03-terminal" | "10-terminal-clair" => self.set_active(Some(100)),
            "04-sftp" => self.set_active(Some(101)),
            "05-cle-inconnue" => {
                if let Ok(key) = sshrust_core::PublicKey::from_openssh(DEMO_KEY) {
                    self.modal = Some(Modal::HostKeyUnknown {
                        host_id: 4,
                        fingerprint: sshrust_core::known_hosts::fingerprint(&key),
                        key_type: "ssh-ed25519".into(),
                        other_types: false,
                        key,
                    });
                }
            }
            "07-verrouillage" => {
                let mut screen = crate::locking::LockScreen::new(false);
                screen.value =
                    sshrust_core::Zeroizing::new(tr("exemple-fictif", "fake-example").into());
                self.lock_screen = Some(screen);
            }
            "08-cle-modifiee" => {
                if let Ok(key) = sshrust_core::PublicKey::from_openssh(DEMO_KEY) {
                    self.set_active(Some(100));
                    self.modal = Some(Modal::HostKeyChanged {
                        host_id: 1,
                        fingerprint: sshrust_core::known_hosts::fingerprint(&key),
                        key_type: "ssh-ed25519".into(),
                        recorded: (
                            "SHA256:Gh5f8Kq2nVb0yXr3LmT7wQe9ZpA1sD4uJcK6oIhFKd1".into(),
                            "ssh-ed25519".into(),
                        ),
                        removal: String::new(),
                        replacement: key,
                        confirm: "web-0".into(),
                    });
                }
            }
            "11-trousseau" => {
                // Trousseau FICTIF dans le dossier temporaire de démonstration (~1 s de scrypt).
                if let Some(paths) = &self.paths
                    && let Ok(mut vault) = sshrust_vault::Vault::create(
                        paths.vault_file.clone(),
                        sshrust_vault::secrecy::SecretString::from("demo-fictif".to_owned()),
                    )
                {
                    for id in [1, 3] {
                        let _ = vault.set(id, sshrust_core::Zeroizing::new("fictif".into()));
                    }
                    self.vault = crate::locking::VaultState::Unlocked(vault);
                }
                self.set_theme(ThemeChoice::Dark);
                let _ = self.show_page(crate::app::Page::Keychain);
            }
            "06-reglages" => {
                self.page = crate::app::Page::Settings;
                let page = self.settings_page.get_or_insert_with(SettingsPage::default);
                page.section = Section::Terminal;
                page.system_fonts = Some(vec!["DejaVu Sans Mono".into(), "Fira Code".into()]);
            }
            "12-tunnels" => {
                use crate::tunnels::{Run, RunState};
                use sshrust_core::{TunnelKind, TunnelSpec};
                let named = |name: &str, spec: TunnelSpec| TunnelSpec {
                    name: name.into(),
                    ..spec
                };
                let demo = [
                    (
                        3,
                        named(
                            tr("Base de données", "Database"),
                            TunnelSpec::new(TunnelKind::Local, 5432, "localhost", 5432),
                        ),
                    ),
                    (
                        1,
                        named(
                            tr("Webhook de test", "Test webhook"),
                            TunnelSpec::new(TunnelKind::Remote, 9000, "localhost", 3000),
                        ),
                    ),
                    (
                        5,
                        named(
                            "Grafana",
                            TunnelSpec::new(TunnelKind::Local, 3000, "monitoring", 3000),
                        ),
                    ),
                ];
                if let Ok(store) = &mut self.store {
                    for (host_id, spec) in demo {
                        if let Some(mut host) = store.get(host_id).cloned() {
                            host.tunnels.push(spec);
                            store.upsert(host);
                        }
                    }
                }
                let mut running = Run::new(RunState::Running {
                    since: std::time::Instant::now() - std::time::Duration::from_secs(7_300),
                    bound: "127.0.0.1:5432".parse().expect("adresse fixe"),
                });
                running.counters.active = 2;
                running.counters.total = 14;
                running.rate = (3 * 1024, 12 * 1024);
                self.tunnels.runs.insert((3, 0), running);
                self.tunnels.runs.insert(
                    (5, 0),
                    Run::new(RunState::Failed(
                        tr(
                            "écoute sur 127.0.0.1:3000 impossible : adresse déjà utilisée",
                            "cannot listen on 127.0.0.1:3000: address already in use",
                        )
                        .into(),
                    )),
                );
                self.tunnels.selected = Some((3, 0));
                self.set_theme(ThemeChoice::Dark);
                let _ = self.show_page(crate::app::Page::Tunnels);
            }
            "13-snippets" => {
                if let Ok(store) = &mut self.store {
                    for (id, (name, command)) in (1..).zip([
                        (
                            tr("Redémarrer l'API", "Restart the API"),
                            "sudo systemctl restart api\nsystemctl status api --no-pager",
                        ),
                        (
                            tr("Logs en direct", "Live logs"),
                            "tail -f /var/log/app.log",
                        ),
                        (
                            tr("Mise à jour système", "System update"),
                            "sudo apt update && sudo apt upgrade -y",
                        ),
                        (
                            tr("Démarrer la stack Docker", "Start the Docker stack"),
                            "cd /srv/app && docker compose up -d",
                        ),
                        (
                            tr("Espace disque", "Disk space"),
                            "df -h && du -sh /var/* | sort -h",
                        ),
                    ]) {
                        store.upsert_snippet(sshrust_core::Snippet {
                            id,
                            name: name.into(),
                            command: command.into(),
                            run: true,
                        });
                    }
                }
                // Deuxième session ouverte, pour montrer le choix des cibles.
                if let Some(first) = self.tabs.first() {
                    let mut second = Tab::new(
                        102,
                        "web-02".into(),
                        first.connection.clone(),
                        SecretSlot::default(),
                        self.demo_grid(),
                        self.theme.terminal_palette(),
                    );
                    second.state = TabState::Connected {
                        since: Instant::now(),
                    };
                    second.demo = true;
                    self.tabs.push(second);
                }
                self.set_theme(ThemeChoice::Dark);
                let _ = self.show_page(crate::app::Page::Snippets);
                self.snippets.targets.insert(102);
            }
            "14-palette" => {
                // Après la scène 13 : snippets et deuxième session existent déjà.
                self.set_theme(ThemeChoice::Dark);
                let _ = self.show_page(crate::app::Page::Terminal);
                let _ = self.open_palette();
                if let Some(palette) = &mut self.palette {
                    palette.query = "web".into();
                }
            }
            "15-mises-a-jour" => {
                self.palette = None;
                self.update = crate::update_view::UpdateState::Available(crate::update::Release {
                    version: crate::update::Version(0, 2, 1),
                    page: "https://github.com/hermash-git/SSHrust/releases/tag/v0.2.1".into(),
                    package: Some(crate::update::Package {
                        kind: crate::update::Kind::AppImage,
                        name: "sshrust_0.2.1_x86_64.AppImage".into(),
                        url: String::new(),
                        signature_url: String::new(),
                        size: 12_400_000,
                    }),
                });
                self.settings.check_updates = true;
                let _ = self.open_settings();
                if let Some(page) = &mut self.settings_page {
                    page.section = crate::settings_view::Section::Updates;
                }
            }
            "16-surlignage" => {
                // Préréglages réseau sur une session vers un commutateur (sortie d'exemple).
                self.settings.highlight_presets = crate::highlights::Preset::ALL.to_vec();
                if let Some(connection) = self.tabs.first().map(|t| t.connection.clone()) {
                    let mut tab = Tab::new(
                        300,
                        "core-sw-01".into(),
                        connection,
                        SecretSlot::default(),
                        self.demo_grid(),
                        self.theme.terminal_palette(),
                    );
                    tab.demo = true;
                    tab.state = TabState::Connected {
                        since: Instant::now() - Duration::from_secs(95),
                    };
                    let text = format!(
                        "demo@bastion:~$ ip a\n{}demo@bastion:~$ ssh core-sw-01\n\
                         core-sw-01#show interfaces\n{}core-sw-01#",
                        include_str!("../../../docker/samples/ip-a.txt"),
                        include_str!("../../../docker/samples/show-interfaces.txt"),
                    );
                    tab.show(text.replace('\n', "\r\n").as_bytes());
                    self.tabs.push(tab);
                }
                self.refresh_highlights();
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(300));
            }
            "18-barre-boutons" => {
                // Barre de web-01 : snippets de la scène 13 (Logs, Disque, API, Docker).
                if let Ok(store) = &mut self.store
                    && let Some(mut host) = store.get(1).cloned()
                {
                    host.buttons = vec![2, 5, 1, 4];
                    store.upsert(host);
                }
                // Sans le surlignage des scènes 16 et 17.
                self.settings.highlight_presets.clear();
                self.settings.highlights.clear();
                self.refresh_highlights();
                self.settings.show_button_bar = true;
                self.resize_tabs();
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(100));
            }
            "17-reglages-surlignage" => {
                self.settings.highlights = vec![
                    sshrust_core::HighlightRule {
                        pattern: "%LINEPROTO-5-UPDOWN".into(),
                        regex: false,
                        color: sshrust_core::HighlightColor::Magenta,
                    },
                    sshrust_core::HighlightRule {
                        pattern: r"\bBGP\b.*Idle".into(),
                        regex: true,
                        color: sshrust_core::HighlightColor::Red,
                    },
                ];
                let _ = self.open_settings();
                if let Some(page) = &mut self.settings_page {
                    page.section = Section::Highlighting;
                    page.rule_draft.pattern = "Vlan".into();
                    page.rule_draft.color = sshrust_core::HighlightColor::Blue;
                }
            }
            "19-reglages-journaux" => {
                // Chemin fictif : jamais celui de la machine qui fait les captures.
                self.settings.log_all = true;
                self.settings.log_timestamps = true;
                self.settings.log_dir = Some(std::path::PathBuf::from(tr(
                    "/home/demo/Documents/SSHRUST/journaux",
                    "/home/demo/Documents/SSHRUST/logs",
                )));
                let _ = self.open_settings();
                if let Some(page) = &mut self.settings_page {
                    page.section = Section::Logging;
                }
            }
            "20-volets" => {
                // 2×2 : web-01 (avec sa barre), le commutateur de la scène 16 et deux sessions
                // de plus ; saisie partagée active (bandeau rouge).
                if let Some(connection) = self.tabs.first().map(|t| t.connection.clone()) {
                    let demo = [
                        (
                            400,
                            "db-01",
                            "demo@db-01:~$ uptime\n 14:03:22 up 41 days,  3:12,  1 user,  \
                             load average: 0.08, 0.11, 0.09\ndemo@db-01:~$ ",
                        ),
                        (
                            401,
                            "logs-01",
                            "demo@logs-01:~$ df -h /var/log\nFilesystem      Size  Used Avail \
                             Use% Mounted on\n/dev/sdb1        98G   61G   33G  65% /var/log\n\
                             demo@logs-01:~$ ",
                        ),
                    ];
                    for (id, name, text) in demo {
                        let mut tab = Tab::new(
                            id,
                            name.into(),
                            connection.clone(),
                            SecretSlot::default(),
                            self.demo_grid(),
                            self.theme.terminal_palette(),
                        );
                        tab.demo = true;
                        tab.state = TabState::Connected {
                            since: Instant::now() - Duration::from_secs(240),
                        };
                        tab.show(text.replace('\n', "\r\n").as_bytes());
                        self.tabs.push(tab);
                    }
                }
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(100));
                self.split_pane(iced::widget::pane_grid::Axis::Vertical);
                self.set_active(Some(300));
                self.split_pane(iced::widget::pane_grid::Axis::Horizontal);
                self.set_active(Some(401));
                if let Some(panes) = self.panes.as_mut() {
                    panes.focus = panes.pane_of(100).unwrap_or(panes.focus);
                }
                self.split_pane(iced::widget::pane_grid::Axis::Horizontal);
                self.set_active(Some(400));
                if let Some(panes) = self.panes.as_mut() {
                    panes.focus = panes.pane_of(100).unwrap_or(panes.focus);
                    panes.broadcast = true;
                }
                self.active = Some(100);
            }
            "21-dossiers" => self.stage_folders(),
            "23-actions" => {
                if let (Some(host), Some(paths)) = (self.host(1).cloned(), self.paths.clone()) {
                    let mut form = HostForm::edit(&host, paths.home.clone(), paths.known_hosts());
                    let action =
                        |expect: &str, regex: bool, send: &str| sshrust_core::LogonAction {
                            id: 0,
                            expect: expect.into(),
                            regex,
                            send: send.into(),
                            secret: send.is_empty(),
                            timeout_secs: 10,
                        };
                    form.actions = vec![
                        action(r"[$#] $", true, "sudo -i"),
                        action("password for", false, ""),
                        action("# ", false, "cd /var/www && git status"),
                    ];
                    form.action_draft.expect = "# ".into();
                    form.action_draft.send = "systemctl status nginx".into();
                    form.section = crate::form::FormSection::Actions;
                    self.form = Some(form);
                }
            }
            "24-telnet" => {
                // Console d'un commutateur en Telnet : pastilles rouges « non chiffré ». PIÈGE :
                // `window::screenshot` perd les textes de l'en-tête de session sur ce Xvfb (la
                // vraie fenêtre est correcte) ; l'image publiée vient de la vraie fenêtre (xwd).
                self.form = None;
                let connection = Connection {
                    host_id: 90,
                    target: Target {
                        host: "192.0.2.20".into(),
                        port: 23,
                        user: String::new(),
                        host_key: HostKeyPolicy::Fingerprint(String::new()),
                    },
                    auth: HostAuth::Password,
                    jumps: Vec::new(),
                    log: None,
                    protocol: sshrust_core::Protocol::Telnet,
                    serial: None,
                    exec: None,
                    local: None,
                };
                let mut tab = Tab::new(
                    500,
                    "sw-acces-02".into(),
                    connection,
                    SecretSlot::default(),
                    self.demo_grid(),
                    self.theme.terminal_palette(),
                );
                tab.demo = true;
                tab.state = TabState::Connected {
                    since: Instant::now() - Duration::from_secs(40),
                };
                let text = "\nUser Access Verification\n\nUsername: admin\nPassword:\n\n\
                            sw-acces-02>enable\nPassword:\n\
                            sw-acces-02#show version | include uptime\n\
                            sw-acces-02 uptime is 41 weeks, 2 days, 3 hours\n\
                            sw-acces-02#";
                tab.show(text.replace('\n', "\r\n").as_bytes());
                self.tabs.push(tab);
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(500));
            }
            "25-formulaire-telnet" => {
                if let Some(paths) = self.paths.clone() {
                    let mut form = HostForm::new(paths.home.clone(), "", paths.known_hosts());
                    form.name = "sw-acces-02".into();
                    form.address = "192.0.2.20".into();
                    form.group = tr("Réseau/Accès", "Network/Access").into();
                    let _ = form.update(crate::form::FormMessage::Protocol(
                        sshrust_core::Protocol::Telnet,
                    ));
                    self.form = Some(form);
                }
            }
            "26-serie" => {
                // Console série (étape 24b) ; comme pour Telnet, l'image publiée vient de la
                // vraie fenêtre (xwd), `window::screenshot` perdant les textes de l'en-tête.
                self.form = None;
                let connection = Connection {
                    host_id: 91,
                    target: Target {
                        host: "/dev/ttyUSB0".into(),
                        port: 0,
                        user: String::new(),
                        host_key: HostKeyPolicy::Fingerprint(String::new()),
                    },
                    auth: HostAuth::Password,
                    jumps: Vec::new(),
                    log: None,
                    protocol: sshrust_core::Protocol::Serial,
                    serial: Some(sshrust_core::serial::SerialSettings::default()),
                    exec: None,
                    local: None,
                };
                let mut tab = Tab::new(
                    510,
                    "console-rtr-01".into(),
                    connection,
                    SecretSlot::default(),
                    self.demo_grid(),
                    self.theme.terminal_palette(),
                );
                tab.demo = true;
                tab.state = TabState::Connected {
                    since: Instant::now() - Duration::from_secs(25),
                };
                let text = "\nrtr-01 con0 is now available\n\nPress RETURN to get started.\n\n\
                            rtr-01>show clock\n*10:42:07.315 UTC Wed Dec 16 2026\nrtr-01>";
                tab.show(text.replace('\n', "\r\n").as_bytes());
                self.tabs.push(tab);
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(510));
            }
            "27-formulaire-serie" => {
                if let Some(paths) = self.paths.clone() {
                    let mut form = HostForm::new(paths.home.clone(), "", paths.known_hosts());
                    form.name = "console-rtr-01".into();
                    form.group = tr("Réseau/Consoles", "Network/Consoles").into();
                    let _ = form.update(crate::form::FormMessage::Protocol(
                        sshrust_core::Protocol::Serial,
                    ));
                    // Ports de démonstration (la machine de capture n'en a pas).
                    form.serial_ports = vec!["/dev/ttyUSB0".into(), "/dev/ttyUSB1".into()];
                    form.address = "/dev/ttyUSB0".into();
                    self.form = Some(form);
                }
            }
            "28-mots-de-passe" => {
                // Deux mots de passe à la demande sur web-01 : sudo (invites habituelles,
                // dans le trousseau) et enable (invite propre, demandé au premier envoi).
                if let Ok(store) = &mut self.store {
                    store.update(1, |h| {
                        h.passwords = vec![
                            sshrust_core::SessionPassword {
                                id: 9001,
                                name: "sudo".into(),
                                prompt: String::new(),
                                enter: true,
                            },
                            sshrust_core::SessionPassword {
                                id: 9002,
                                name: "enable".into(),
                                prompt: "Password:".into(),
                                enter: true,
                            },
                        ];
                    });
                }
                let _ = self.update(Message::EditHost(1));
                if let Some(form) = &mut self.form {
                    form.section = crate::form::FormSection::Passwords;
                    form.stored_secrets.insert(9001);
                }
            }
            "30-fenetre-snippets" => {
                // Ctrl+Maj+S dans web-01 (étape 26) : la palette réduite aux snippets.
                self.panes = None;
                let _ = self.show_page(crate::app::Page::Terminal);
                self.set_active(Some(100));
                let _ = self.open_snippets(Some(100), None);
            }
            "22-reglages-dossier" => {
                let path = format!("{}/Production", tr("Client A", "Customer A"));
                let _ = self.update(Message::EditFolder(path));
            }
            "09-accueil-clair" => self.set_theme(ThemeChoice::Light),
            _ => {}
        }
    }

    /// Dossiers imbriqués (étape 22) : hôtes rangés dans « Client A › Production » (rouge,
    /// utilisateur et rebond hérités) et « Client A › Production › Bases », réglages de dossier.
    fn stage_folders(&mut self) {
        let client = tr("Client A", "Customer A");
        let prod = format!("{client}/Production");
        let bases = format!("{prod}/{}", tr("Bases", "Databases"));
        if let Ok(store) = &mut self.store {
            for (id, folder) in [(1, &prod), (2, &prod), (3, &bases)] {
                store.update(id, |h| {
                    h.group = Some(folder.clone());
                    h.user = String::new();
                    h.auth = HostAuth::Inherit;
                });
            }
            store.update(2, |h| h.color = Some(HighlightColor::Yellow));
            store.set_folder(Folder {
                path: client.into(),
                auth: Some(HostAuth::Agent),
                ..Folder::default()
            });
            store.set_folder(Folder {
                path: prod.clone(),
                user: Some("deploy".into()),
                jump: Some(4),
                color: Some(HighlightColor::Red),
                log: true,
                ..Folder::default()
            });
            store.set_folder(Folder {
                path: bases,
                user: Some("postgres".into()),
                ..Folder::default()
            });
        }
        self.panes = None;
        let _ = self.show_page(crate::app::Page::Hosts);
    }

    /// Prépare la scène `index`, laisse l'interface se dessiner, puis capture la fenêtre.
    pub(crate) fn capture_step(&mut self, index: usize) -> Task<Message> {
        if index >= SCENES.len() {
            return iced::exit();
        }
        self.stage(index);
        Task::perform(tokio::time::sleep(Duration::from_millis(700)), |()| ())
            .then(|()| window::latest())
            .then(|id| match id {
                Some(id) => window::screenshot(id).map(Some),
                None => Task::done(None),
            })
            .map(move |shot| Message::Captured(index, shot))
    }

    /// Enregistre la capture de la scène `index` en PNG, puis passe à la suivante.
    pub(crate) fn captured(
        &mut self,
        index: usize,
        shot: Option<window::Screenshot>,
        dir: &Path,
    ) -> Task<Message> {
        match shot {
            Some(shot) => {
                let path = dir.join(format!("{}.png", SCENES[index]));
                match write_png(&path, &shot) {
                    Ok(()) => println!("capture : {}", path.display()),
                    Err(e) => eprintln!("capture {} impossible : {e}", path.display()),
                }
            }
            None => eprintln!("fenêtre introuvable pour la capture {}", SCENES[index]),
        }
        self.capture_step(index + 1)
    }
}

/// Écrit une capture RGBA en PNG.
fn write_png(path: &Path, shot: &window::Screenshot) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, shot.size.width, shot.size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer
        .write_image_data(&shot.rgba)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}
