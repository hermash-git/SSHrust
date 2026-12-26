# SSHRUST

**English** · [Français](README.fr.md)

A **100% Rust** desktop SSH client inspired by Termius: simple, modern, dark or light theme.
UI built with [iced](https://iced.rs), terminal based on `alacritty_terminal`, SSH via `russh`, SFTP via `russh-sftp`. No webview, no JavaScript, no libssh2.

> Status: **v0.4.2** released (https://github.com/hermash-git/SSHrust/releases). v1 (steps 0 to 9), v0.2 (steps 10 to 16: advanced terminal, tunnels, jump hosts / ProxyJump, snippets and command palette, text-only selection, multi-file SFTP with folders, signed updates) and v0.3 (steps 17 to 25: English and French interface, keyword highlighting, button bar, session logs, split panes, nested folders with inherited settings, logon actions, Telnet and serial port, server passwords on demand, post-quantum key exchange) and v0.4 (steps 26 to 30: plugins in WebAssembly installed from GitHub and signed, official Docker and Tailscale plugins, local terminal; 0.4.1: official plugins listed and installed in one click) are done.
>
> Security design: [docs/security.md](docs/security.md). Original screen specification: [docs/screens.md](docs/screens.md).

![Home](docs/captures/en/01-accueil.png)

| Terminal | SFTP |
|---|---|
| ![Terminal](docs/captures/en/03-terminal.png) | ![SFTP](docs/captures/en/04-sftp.png) |
| **Host form** | **Settings** |
| ![Host form](docs/captures/en/02-formulaire.png) | ![Settings](docs/captures/en/06-reglages.png) |
| **Unknown host key** | **Changed host key (blocking)** |
| ![Unknown key](docs/captures/en/05-cle-inconnue.png) | ![Changed key](docs/captures/en/08-cle-modifiee.png) |
| **Locked keychain** | **Keychain** |
| ![Lock screen](docs/captures/en/07-verrouillage.png) | ![Keychain](docs/captures/en/11-trousseau.png) |
| **Light theme** | |
| ![Home, light](docs/captures/en/09-accueil-clair.png) | |
| **Tunnels** | **Keyword highlighting** |
| ![Tunnels](docs/captures/en/12-tunnels.png) | ![Keyword highlighting](docs/captures/en/16-surlignage.png) |
| **Highlighting settings** | **Button bar** |
| ![Highlighting settings](docs/captures/en/17-reglages-surlignage.png) | ![Button bar](docs/captures/en/18-barre-boutons.png) |
| **Session logs** | **Split panes** |
| ![Session logs](docs/captures/en/19-reglages-journaux.png) | ![Split panes](docs/captures/en/20-volets.png) |
| **Nested folders** | **Folder settings** |
| ![Nested folders](docs/captures/en/21-dossiers.png) | ![Folder settings](docs/captures/en/22-reglages-dossier.png) |
| **Logon actions** | **Telnet (unencrypted)** |
| ![Logon actions](docs/captures/en/23-actions.png) | ![Telnet session](docs/captures/en/24-telnet.png) |
| **Telnet host form** | **Serial console** |
| ![Telnet host form](docs/captures/en/25-formulaire-telnet.png) | ![Serial session](docs/captures/en/26-serie.png) |
| **Serial host form** | **Server passwords (host form)** |
| ![Serial host form](docs/captures/en/27-formulaire-serie.png) | ![Passwords section of the host form](docs/captures/en/28-mots-de-passe.png) |
| **Password proposal on a sudo prompt** | **Snippets window (Ctrl+Shift+S)** |
| ![Password proposal bar](docs/captures/en/29-proposition-mot-de-passe.png) | ![Snippets window](docs/captures/en/30-fenetre-snippets.png) |
| **Plugin page (example plugin)** | **Allowing a plugin (Settings › Plugins)** |
| ![Plugin page with the SSHRUST header](docs/captures/en/31-plugin.png) | ![Plugin approval with one switch per permission](docs/captures/en/32-reglages-plugins.png) |

## Features

- **Hosts**: cards in nested folders (`Customer/Site`) with coloured tags (prod, dev…), instant search, "online" filter, context menu (connect, SFTP, edit, duplicate, delete), import from `~/.ssh/config` (a banner appears when new hosts are found there).
- **Folders and inherited settings**: a folder gives its hosts and sub-folders a default user, authentication method, jump host, colour, buttons, highlighting and session log; a value set on the host wins. A colour per host or folder marks its card and tab (production in red, for example).
- **Terminal**: multiple tabs, status bar (negotiated algorithms, size), vim / htop / tmux with mouse support (Shift+click for local selection), 256 colours and true colour, scrollback with the mouse wheel, scrollback search (Ctrl+Shift+F, highlighting, match counter), clickable links (Ctrl+click, `http(s)://` and `mailto:` only), mouse selection (double click: word, triple click: line), safe copy and paste (sanitised *bracketed paste*).
- **Keyword highlighting**: network presets, off by default (up / down states, errors, warnings, IPv4 / IPv6 and MAC addresses, Cisco, Junos and Linux interface names) and personal rules (word or regex, theme colour), for all sessions or for one host. Only the display changes, never the bytes received.
- **Authentication**: password, private key (with passphrase), SSH agent (`SSH_AUTH_SOCK`; on Windows also the "OpenSSH Authentication Agent" service and Pageant).
- **Security**: the server key is checked on every connection (confirmation the first time, **blocked** if it changes, with the recorded and received fingerprints side by side; `~/.ssh/known_hosts` is read but never modified); optional encrypted keychain (age) behind a master password; automatic locking. Post-quantum key exchange first (hybrid ML-KEM `mlkem768x25519-sha256`, then `sntrup761x25519-sha512`) against "store now, decrypt later", shown in the status bar with a "Post-quantum" badge.
- **Reliability**: dropped connections detected in ~45 s (keepalive), "Reconnect" banner, automatic reconnection (3 attempts) when no password has to be asked again.
- **Tunnels**: local (-L) and remote (-R) forwards saved per host, on/off switch, live status, throughput and connections, route preview; listens on 127.0.0.1 by default (0.0.0.0 only by explicit choice, flagged in red); one dedicated SSH connection per host, opened with the same checks (host key, keychain).
- **Jump hosts (ProxyJump)**: a host can go through one or more jump hosts ("Rebond (ProxyJump)" field in the host form, `ProxyJump` imported from `~/.ssh/config`); the key of each hop is checked as for a direct connection (confirmation, blocked if it changes), each hop has its own secret; terminal, SFTP and tunnels all go through the jumps.
- **Snippets and palette**: saved commands sent to one or several sessions (confirmation before sending to several); command palette (Ctrl+Shift+K everywhere, Ctrl+K outside the terminal) to open hosts, tabs, pages, snippets and actions from the keyboard, with fuzzy search; a snippets window (Ctrl+Shift+S) sends a snippet to the displayed session.
- **Logon actions**: per host or folder, wait for a text shown by the server (word or regex) then send a command or a keychain secret, in order (`terminal length 0`, `enable`…); secrets never in `hosts.toml`; a text not seen in time stops the chain with a clear message.
- **Telnet** for devices without SSH: red "Telnet · unencrypted" pill that cannot be hidden, minimal negotiation (window size, terminal type), no stored secret, no SFTP, tunnels, jump host or automatic reconnection.
- **Serial port** (USB adapters, `COM`, console cables): port picked from the detected ones or typed, speed, data bits, parity, stop bits and flow control; neutral "Serial · 9600 8N1" pill, exclusive access to the port, no SFTP, tunnels or automatic reconnection.
- **Server passwords on demand**: `sudo`, `su`, `enable`… passwords kept in the keychain per host or folder and typed in the session with Ctrl+Shift+P, the header button, the palette, or a click when a password prompt shows up; never sent without a gesture nor to another session.
- **Button bar**: snippets as buttons below the terminal, a different bar per host; one click sends the command to the displayed session (Ctrl+Shift+B hides the bar); buttons that do not fit go behind "⋯".
- **Session logs** (off by default): terminal output saved as plain text, without ANSI sequences, for every session or for chosen hosts; optional timestamps, file name template, size-based rotation (nothing is ever deleted), files readable by you only (`0600`). Full-screen applications (vim, htop) are not logged.
- **Local terminal**: a shell of this computer in a tab (Ctrl+Shift+N or "+ Local terminal"), with the same terminal as SSH sessions (search, links, panes, snippets); shell chosen in Settings › Terminal.
- **Split panes**: the Terminal page splits into 2 to 4 panes (Ctrl+Shift+D right, Ctrl+Shift+E down, Ctrl+Shift+X to close a pane; the session stays open in its tab). Each session gets the size of its pane; drag the separators, click a tab or drag it onto a pane. **Shared typing** (Ctrl+Shift+I) sends what you type to every pane, with a red banner and red frames that cannot be hidden while it is on; it is always off at start.
- **SFTP**: two panes, local and remote (size, date, permissions), multiple selection (Ctrl+click, Shift+click), upload and download of files and whole folders with progress, speed, time left, cancel and transfer history (≈ 250 MB/s locally).
- **Updates**: check at startup (at most once a day, can be turned off) against GitHub releases, notice in the sidebar, download then minisign signature check before any install (AppImage replaced, Windows installer launched, DMG opened, `.deb` saved with the command to run).
- **Plugins** (API 0.4, unstable): WebAssembly plugins add up to two sections under "PLUGINS" in the sidebar. Each runs in a sandbox without any access of its own (no files, no network, never a secret), with memory and computing limits; it only runs once you allow it, with the permissions you choose, and again after any change to its file. Every page shows a header from SSHRUST that the plugin cannot hide. Plugins are installed from their own GitHub repository (`owner/repository` on the Plugins page, always visible in the sidebar): every file signed, nothing written before you allow it, the author key kept at the first installation, updates announced at startup, previous version kept. Official plugins carry a green pill (signed list and "plugins" key); every other plugin is marked unofficial. A section opens as a page or as a window over the current page. See [docs/plugins.md](docs/plugins.md), the example in `examples/plugin-hello` and the template in `templates/plugin`. First official plugin: **Docker** (`plugins/docker`): containers, live logs, statistics, images, volumes, networks and compose projects of a server, and a shell in a container (after a SSHRUST confirmation), through its SSH connection, nothing installed on the server. Second: **Tailscale** (`plugins/tailscale`, read only): the machines of your tailnet with their status and tags, added as hosts after a SSHRUST confirmation.
- **Settings**: interface language (English, French, or the system language), dark / light theme, terminal font (bundled or installed), size, cursor shape, live preview, lock delay, master password.

## Installation

Ready-made packages are on the [releases page](https://github.com/hermash-git/SSHrust/releases): Windows installer (NSIS `.exe`), macOS (`.dmg`, Apple Silicon, unsigned: right click › Open on first launch), Linux AppImage and `.deb`. Each package comes with a `.minisig` signature. They are built by GitHub Actions ("Paquets" workflow, run manually or on a `v*` tag).

### Building Linux packages yourself

Packages are built with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager):

```bash
cargo install cargo-packager --locked
```

```bash
cargo packager --release -p sshrust-app
```

Output in `dist/`:

- `sshrust_0.2.0_x86_64.AppImage`: portable executable (`chmod +x`, then run it);
- `PKGBUILD` + `sshrust_0.2.0_x86_64.tar.gz`: package for Arch / CachyOS (`cd dist && makepkg -si`).

Building the AppImage downloads linuxdeploy and appimagetool into `~/.cache/.cargo-packager/`.

Or run it straight from source:

```bash
cargo run --release -p sshrust-app
```

## Getting started

1. **Hôtes** (Hosts) page: "+ Nouvel hôte" (New host), or "Importer ~/.ssh/config" (Import), then "Tester la connexion" (Test connection) and "Faire confiance à cette clé" (Trust this key) to approve the server key.
2. "Terminal" on the card (or double click, or Enter) opens a session; the password is asked when connecting, or taken from the keychain. "SFTP" opens the file browser.
3. Optional: **Trousseau** (Keychain) page in the sidebar to create, unlock or lock the encrypted keychain, see which hosts have a saved secret and forget them.

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| New tab (Hosts page) / close tab | Ctrl+Shift+T / Ctrl+Shift+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Command palette | Ctrl+Shift+K (Ctrl+K outside the terminal) |
| Snippets window (sends to the displayed session) | Ctrl+Shift+S |
| Local terminal | Ctrl+Shift+N |
| Lock the keychain | Ctrl+Shift+L |
| Copy / paste | Ctrl+Shift+C / Ctrl+Shift+V (or Shift+Insert) |
| Select text while the app captures the mouse (vim, tmux, htop) | Shift + drag |
| Search the scrollback (Enter: older, Shift+Enter: newer, Esc: close) | Ctrl+Shift+F |
| Open a link in the browser (underlined while Ctrl is held; Cmd on macOS) | Ctrl + click |
| Terminal scrollback | mouse wheel, Shift+PageUp / Shift+PageDown |
| Hosts: select, connect, delete | ↑↓, Enter, Delete; right click for the menu |

## Files

On Linux in `~/.config/sshrust/`, on Windows in `%APPDATA%\sshrust\config\`, on macOS in `~/Library/Application Support/` (sshrust folder):

| File | Contents |
|---|---|
| `hosts.toml` | Hosts, snippets and tunnels (no secrets) |
| `known_hosts` | Host keys approved in SSHRUST (OpenSSH format) |
| `vault.age` | Encrypted keychain (passwords, passphrases), if created |
| `settings.toml` | Settings |
| `plugins.toml` | Plugins you allowed: file hash, permissions, on/off; repository and author key of plugins installed from GitHub |

Plugins live in the data folder: `~/.local/share/sshrust/plugins/` on Linux, `%APPDATA%\sshrust\data\plugins\` on Windows, `~/Library/Application Support/sshrust/plugins/` on macOS (their storage in `plugin-data/` next to it).

Test variables (to leave your real configuration untouched): `SSHRUST_HOSTS_FILE`, `SSHRUST_SETTINGS_FILE`, `SSHRUST_SSH_CONFIG`, `SSHRUST_KNOWN_HOSTS`, `SSHRUST_SSH_KNOWN_HOSTS`, `SSHRUST_VAULT_FILE`, `SSHRUST_AUTO_LOCK_SECS`, `SSHRUST_KEEPALIVE_SECS`, `SSHRUST_PLUGINS_DIR`, `SSHRUST_PLUGIN_DATA_DIR`, `SSHRUST_GITHUB_API` (plugins from a local test server; `SSHRUST_PLUGINS_KEY` only with it).

## Development

Requirements: Rust ≥ 1.92 (edition 2024), Docker + Docker Compose for the test server.

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo test --workspace
```

End-to-end tests against the local Docker server (see [docker/README.md](docker/README.md)):

```bash
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```

Other tools:

- minimal SSH CLI: `cargo run -p sshrust-core --example shell -- <SHA256:…> [--key docker/test_key]`;
- terminal rendering speed: `cargo run --release -p sshrust-app --example flood`;
- keychain key-derivation cost: `cargo run --release -p sshrust-vault --example kdf_timing`;
- icon: `cargo run -p sshrust-app --example icon`;
- example plugin and plugin template (need `rustup target add wasm32-unknown-unknown`): `cargo test -p sshrust-plugin --test example -- --ignored` (also builds and loads the Docker and Tailscale plugins);
- README screenshots (fake data, no connection): `SSHRUST_SCREENSHOT=docs/captures/en SSHRUST_SCREENSHOT_LANG=en cargo run --release -p sshrust-app` (French: `SSHRUST_SCREENSHOT=docs/captures`).

| Folder | Role |
|---|---|
| `crates/core` | SSH, sessions, known_hosts, SFTP, tunnels (no iced dependency) |
| `crates/vault` | Encrypted keychain (age) |
| `crates/terminal` | Terminal engine, keyboard input, iced widget |
| `crates/app` | iced application (screens, theme, fonts, settings) |
| `crates/plugin-api`, `crates/plugin` | Plugin protocol, then sandbox, manifest, approvals and storage (no iced dependency) |
| `crates/plugin-sdk`, `examples/plugin-hello`, `templates/plugin` | Library to write a plugin in Rust (git dependency with the SSHRUST tag), the example plugin, the template of a plugin repository |
| `plugins/docker` | Official Docker plugin (published in its own repository) |
| `plugins/tailscale` | Official Tailscale plugin, read only (published in its own repository) |
| `docs/` | Screen specification, security document, screenshots (English in `docs/captures/en`, French in `docs/captures`) |
| `docker/` | Local SSH test server (throwaway credentials) |

## License

Your choice of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) (`MIT OR Apache-2.0`), like most of the Rust ecosystem. Bundled fonts: JetBrains Mono and Inter, under the SIL OFL 1.1 (see `crates/app/assets/fonts/`).
