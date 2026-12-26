**English** · [Français](CHANGELOG.fr.md)

# Changelog

Format based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), versions follow [SemVer](https://semver.org/).

## [Unreleased]

### Added

- **Docker plugin: new container list** (plugin 0.3.0): containers grouped by compose project, search, filters with counts (All, Running, Stopped, Problems), health, CPU curve and memory bar live, Shell / Log / Restart / Stop / Start / Delete on each row, and the same actions on several ticked containers after a confirmation.
- **Plugin API 0.5** (0.1 to 0.4 still accepted): tables with rich cells and tick boxes, tabs, search field, icon buttons, status pills, meters, curves, notices, 28 icons drawn by SSHRUST, and a timer that only runs while the plugin is shown.
- **Compose files for plugins** (API 0.5): a `docker.files` permission to read and change only the compose files and `.env` of the stacks Docker lists; SSHRUST does it, never overwrites a file changed on the server, finds the real file of a stack made by a tool in a container (Dockhand, Portainer…), and uses Docker's sudo when needed. A text editor element (line numbers, YAML and `.env` colours, undo), side-by-side layout, compose check of an unsaved text, deployment options and live output.
- **Followed POST for plugins** (API 0.5): `docker_stream` can also send a POST, so that an image of any size is downloaded with its progress, and can be cancelled.

### Changed

- The Docker plugin now lives only in [its own repository](https://github.com/hermash-git/sshrust-docker); the copy in `plugins/docker` is gone.

## [0.4.2] — 2026-12-26

### Security

- A new host could take the identifier of a deleted one, and with it its Docker access in a plugin or its saved password. Identifiers are now random and never reused, and deleting a host removes its Docker access and its secrets (at the next unlock if the keychain is locked). Check once the hosts ticked in the Docker plugin.

## [0.4.1] — 2026-12-25

### Added

- **Official plugins in one click**: the Plugins page lists the official plugins (Docker, Tailscale…) with their name and description, even when none is installed; "Install" opens the usual confirmation. Names and descriptions come from `catalog.toml`, signed by the "plugins" key in the same release as the official list.

### Changed

- A field unknown at the top of the official list is now ignored, so the list can grow without breaking this version.

### Fixed

- When GitHub refuses a request because its limit is reached (60 requests per hour from one address without an account), plugins and updates say so and in how many minutes to try again, instead of "the server answered 403".

## [0.4.0] — 2026-12-24

### Added

- **Plugins** (API 0.1 to 0.4, unstable): WebAssembly plugins copied into the plugin folder add up to two sections under "PLUGINS" in the sidebar. Sandbox without any import (no files, network or secrets), 64 MiB of memory, about one second of computing per event, its own thread; runs only once allowed in Settings › Plugins, with one switch per permission (`hosts.read` without any secret, `storage`), and again after any change to its file. Each plugin page has a SSHRUST header it cannot hide; SSHRUST page names are reserved. Guide in `docs/plugins.md`, example plugin in `examples/plugin-hello`, Rust library `crates/plugin-sdk`.
- **Plugins from GitHub**: install with `owner/repository` from the plugin’s latest release; every file signed with minisign (the signature names the file), downloaded in memory, nothing written before the confirmation card; the author key is kept at the first installation and another key is refused; update check at startup (at most once a day) and on demand, "Update" asks again for new permissions, "Go back to version …", "Uninstall".
- **Official plugins**: signed list from `hermash-git/sshrust-plugins` (serial never going back, withdrawn versions) and a "plugins" key distinct from the app key; green "Official plugin" pill, official ids reserved.
- **Plugins page** always in the sidebar (number of plugins or available updates), also in the command palette; a plugin section opens as a page or as a window over the current page (`display` in the manifest, the user’s choice wins).
- **Plugin template** `templates/plugin`: minimal plugin and a GitHub workflow that tests, builds, names, signs and publishes it.
- **Docker for plugins** (API 0.2; 0.1 still accepted): a `docker` permission given host by host in the plugin card (“Docker access = root access”). SSHRUST opens its own SSH connection per host (host key, secret and jump hosts as for a tab, only while the plugin is shown) and reaches the Docker socket through `direct-streamlocal`; the plugin only sends checked API requests (bounded replies, grouped and capped log streams, cancel). Nothing to install on the server.
- **Docker plugin** (official, `plugins/docker`): containers (running or all, start, stop, restart, statistics, delete in two clicks, live log), images, volumes and networks (delete in two clicks), host chosen among the ticked ones and remembered. Nothing to install on the server.
- **Docker without the socket**: when the server refuses the forwarded socket, the same API goes through `docker system dial-stdio` over SSH; when the daemon refuses the user, `sudo -n`, then a SSHRUST window "Use sudo for Docker?" (password given to sudo, never to the plugin, kept for the connection only; a saved password of the host in one click).
- **Docker compose and shell in a container** (API 0.3; 0.1 and 0.2 still accepted): `docker_compose` with a closed list of actions (`ls`, `up -d`, `down`, `restart`, `pull`; project and files checked, every argument quoted by SSHRUST, sudo when the host needs it) and `docker_shell`: after a SSHRUST confirmation, a normal terminal tab runs `docker exec -it` (bash, else sh) in the container; the plugin does not see it. The Docker plugin gets a Compose tab and a "Shell" button.
- **Tailscale for plugins** (API 0.4; 0.1 to 0.3 still accepted): `tailscale.read` (SSHRUST runs `tailscale status --json` on this computer and gives filtered fields, never a key), `hosts.propose` (a SSHRUST window every time; hosts only added, in the plugin's folder, host key confirmed at the first connection) and a badge next to a plugin's sections in the sidebar.
- **Tailscale plugin** (official, `plugins/tailscale`, read only): the machines of your tailnet with status, OS, addresses and tags, filter, offline machines on demand, "Add to SSHRUST", "N online" badge.
- **Local terminal** (Ctrl+Shift+N, "+ Local terminal" in the tab bar, or the palette): a shell of this computer in a tab (pseudo-terminal: openpty, ConPTY on Windows), with search, links, selection, panes, shared typing, snippets and the log if every session is logged; no network, no secret. Shell in Settings › Terminal › "Local shell" (empty = `$SHELL` as a login shell, PowerShell on Windows); `exit` shows "Session ended" with "Restart"; closing the tab stops the shell.
- **Snippets window** (Ctrl+Shift+S): the command palette reduced to snippets, over the terminal; type to search, Enter sends the snippet to the displayed session only (with Enter at the end only if the snippet is set to run), Esc closes, "Manage snippets" opens the Snippets page.

### Changed

- The **button bar** never cuts a button any more: in a narrow pane it shows the buttons that fit whole, then "⋯", which opens the snippets window on the bar's buttons (in their order, sent to that pane's session).
- During a large output flood, what has already arrived is handed to the interface in one go (up to 64 KiB) instead of packet by packet: far fewer messages for the interface, the same bytes in the same order, no added delay.
- A large paste is sent in 64 KiB pieces: the session keeps reading the output and applies a resize or a close between two pieces; keys typed meanwhile go after the paste, never in the middle.
- The **Hosts page** fits narrow windows: the buttons move under the title, the number of card columns follows the width, a long address wraps inside its card and the status bar keeps its right part on one line.

## [0.3.0] — 2026-12-18

### Added

- **Post-quantum key exchange**: hybrid exchanges are now offered first, `mlkem768x25519-sha256` (ML-KEM, the OpenSSH 10 default) then `sntrup761x25519-sha512` (OpenSSH 8.5 and later), so that traffic recorded today cannot be decrypted later by a quantum computer. The status bar shows the negotiated exchange with a "Post-quantum" or "Not post-quantum" badge. Older servers still connect with a classical exchange. Details in `docs/security.md`.

- **Keyword highlighting** (Settings › Highlighting, and a Highlighting section in the host form): network presets, off by default (warnings, negative and positive states, IPv4 / IPv6 and MAC addresses, Cisco, Junos and Linux interface names) and personal rules (word or regular expression, theme colour) for all sessions or for one host. Host rules come first, then personal rules, then presets. Only the display changes, never the bytes received from the server.

- **Button bar**: a row of buttons below the terminal, one per snippet chosen for the host (Buttons section of the host form, at most 20). One click sends the command to the displayed session only. Each host has its own bar; deleting a snippet removes it from the bars. Hidden with Ctrl+Shift+B, the command palette or Settings › Terminal.

- **Session logs** (Settings › Session logs, and a Session log section in the host form), off by default: the output of terminal sessions is written as plain text (no ANSI sequences; corrections such as backspace or progress bars leave only the final line; full-screen applications replaced by one line), for every session or for chosen hosts. Folder, file name template (`{host}`, `{user}`, `{date}`, `{time}`), optional timestamps and size-based rotation (`name.2.log`…, nothing deleted). Files `0600`, written by a dedicated thread that never slows the session (bytes the disk could not keep up with are counted and reported in the log). A "Log" badge in the session header shows the file.

- **Split panes**: the Terminal page splits into 2 to 4 panes (Ctrl+Shift+D right, Ctrl+Shift+E down, Ctrl+Shift+X closes the pane, also from the tab bar and the command palette). Each session gets the size of its pane and follows the separators; a click on a tab shows it in the active pane, a tab dragged onto a pane lands there. Closing a pane never closes its session. **Shared typing** (Ctrl+Shift+I or the tab bar): every key and paste typed in the active pane is also sent to the connected sessions of the other panes, each encoded for its own terminal; a red banner and red pane frames stay visible while it is on, and it is always off at start and stops by itself below two panes.

- **Nested folders and inherited settings**: the host "Group" becomes a **Folder** that can be nested (`Customer/Site/Room`, shown as an indented tree on the Hosts page). A folder's settings (link "Folder settings" on the folder) give default values to its hosts and sub-folders: user, authentication method, jump host, colour, buttons, highlighting rules and session log. An empty field inherits from the parent folder, a value set on the host wins; highlighting rules add up (host, then folders from the nearest, then global rules), and logging is on if the host or any of its folders asks for it. A **colour** per host or folder marks the host card and its tab (for example production in red). A folder jump that would make a loop is refused. Old `hosts.toml` files open without loss; the old import group `~/.ssh/config` is renamed `SSH config`.

- **Logon actions** (Actions section of the host form and of folder settings): once a session is open, each action waits for a text shown by the server (word or regular expression, 1 to 120 s), then sends a command or a secret, in order (for example `terminal length 0`, then `enable` and its password). Secrets are never written to `hosts.toml`: they are taken from the keychain, or asked for in a masked prompt (and can be saved there). The text is searched only in what the server shows after the last send, so the echo of a command never triggers the next action. A text not seen in time stops the chain with a message in the terminal; "Actions 1/2" and a "Stop" link show in the session header while it runs. Actions also run after a reconnection; a host without actions uses its folder's.

- **Telnet** (Protocol choice in the host form) for devices that do not speak SSH. Telnet is **not encrypted**: a red "Telnet · unencrypted" pill that cannot be hidden shows in the session header, the status bar and on the host card, and the form warns in red. Minimal negotiation (window size, terminal type `xterm-256color`, every other option refused). No host key, SSH authentication, SFTP, tunnels, jump host or automatic reconnection; logon action secrets are asked every time and never remembered or saved. Details in `docs/security.md`.

- **Serial port** (Protocol "Serial" in the host form): the port name replaces the address (picked from the ports detected on the computer, or typed: `/dev/ttyUSB0`, `COM3`), with speed, data bits, parity, stop bits and flow control (none, XON/XOFF, RTS/CTS). A neutral "Serial · 9600 8N1" pill shows the line settings in the session header, the status bar and on the host card. The port is opened in exclusive mode and released when the tab closes; clear errors for a missing, busy or refused port (Linux: `dialout` group). No SFTP, tunnels, jump host or automatic reconnection; logon action secrets can come from the keychain. New dependency: `serialport` 4.10 (MPL-2.0), built without libudev.

- **Server passwords on demand** (Passwords section of the host form and of folder settings): passwords used inside a session (`sudo`, `su`, `enable`…) are kept in the keychain and typed when needed, never without an action from you: Ctrl+Shift+P, the "Password" button of the session header, the command palette, or a click on the bar that offers the host's password when a prompt shows up (`[sudo] password for…`, `Password:`, or the entry's own prompt text; the bar can be turned off in Settings › Terminal). A password goes only to the session it was asked in, never to other panes, without control characters; with the keychain locked it is asked at first use. Telnet: asked every time, never kept. A host without passwords takes its folder's.

### Changed

- The group given to hosts imported from `~/.ssh/config` is now named `SSH config` (its old name contained a `/`, which now creates a sub-folder).

## [0.2.1] — 2026-12-14

### Added

- **Languages**: the interface is available in English and French, chosen in Settings › Appearance › Language (System / Français / English) and applied without a restart. "System" follows the computer's language (English unless it is French). Every screen, error message, unit (MB / Mo) and number (8.4 / 8,4) follows the language. Texts live in `crates/app/locales/*.ftl` (Fluent format): a new language can be added without touching the code.
- **English documentation**: the README, the security document, the screen specification and this changelog exist in English (the reference) and French; screenshots in both languages.

### Changed

- Errors from the SSH core and the keychain are precise types translated by the application (instead of French sentences); technical details coming from the system or the server are shown as they are.

## [0.2.0] — 2026-12-13

### Added

- **Terminal**: mouse in vim, tmux and htop (click, wheel, drag; Shift+click keeps the local selection), scrollback search (Ctrl+Shift+F, highlighting, counter), clickable links (Ctrl+click, only `http(s)://` and `mailto:`).
- **Tunnels**: local (-L) and remote (-R) port forwarding saved per host, on/off switch, live status and throughput; listens on 127.0.0.1 by default, 0.0.0.0 only by an explicit and flagged choice.
- **Jump hosts (ProxyJump)**: one or more jump hosts per host ("Jump host" field, `ProxyJump` imported from `~/.ssh/config`); key checked and secret requested at every hop; terminal, SFTP and tunnels go through the jump hosts.
- **Snippets and command palette**: saved commands sent to one or several sessions (confirmation before sending to several); palette (Ctrl+Shift+K everywhere, Ctrl+K outside the terminal) with fuzzy search.
- **SFTP**: multiple selection (Ctrl+click, Shift+click), upload and download of whole folders, a single confirmation for all replacements.
- **Updates**: check at startup (at most once a day, can be turned off) and in Settings › Updates; each package is verified by its minisign signature before installation. Published packages come with a `.minisig` file.

### Changed

- Terminal selection stops at the end of each line's text, and trailing spaces are no longer copied.

### Known limitations

- From v0.1.0, updating to v0.2.0 has to be done by hand once (v0.1.0 cannot check for updates); later versions are offered in the application.
- `.deb` package: the application downloads and verifies it, then installation runs with the command shown (administrator rights).
- End-to-end tests run against OpenSSH 9.2; jump hosts tested with a single server reaching itself.
- The macOS DMG is still unsigned (right-click › Open on first launch).

## [0.1.0] — 2026-12-08

First public release: a 100% Rust desktop SSH client (iced, alacritty_terminal, russh), for Linux, Windows and macOS.

### Added

- **Hosts**: grouped cards with coloured tags, search, "Online" filter, form in a modal (general, authentication, server key), context menu (connect, SFTP, edit, duplicate, delete), import from `~/.ssh/config`.
- **Authentication**: password, private key with passphrase, SSH agent (`SSH_AUTH_SOCK`; on Windows also the "OpenSSH Authentication Agent" service and Pageant).
- **Terminal**: multiple tabs, vim / htop / tmux, 256 colours and true colour, scrollback, mouse selection, safe copy and paste (sanitised *bracketed paste*), adjustable cursor shape, status bar (negotiated algorithms, size).
- **Security**: server key checked at every connection (confirmation the first time, connection **blocked** if it changes, recorded and received fingerprints shown, replacement only by retyping the host name); `~/.ssh/known_hosts` read but never modified; optional encrypted keychain (age + scrypt) behind a master password, automatic locking and Ctrl+Shift+L. Details: [docs/security.md](docs/security.md).
- **Reliability**: connection loss detected in ~45 s (keepalive), "Reconnect" banner, automatic reconnection (3 attempts) when no secret has to be asked again.
- **SFTP**: two panes (size, date, permissions), upload and download with progress, throughput, time left, cancellation and transfer history.
- **Settings**: dark / light theme, terminal font (bundled or installed), size, cursor, live preview, lock delay, master password change.
- **Packages**: AppImage, `.deb` and PKGBUILD (Linux), NSIS installer (Windows), DMG (macOS Apple Silicon), built by GitHub Actions.

### Known limitations

- The macOS DMG is not signed: right-click › Open on first launch. No package for Intel Macs.
- The macOS installer and the SSH agent on Windows have not been tried on a real machine yet (the code is built and tested by CI on all three systems).
- Outside v1: tunnels, chained bastions, snippets, command palette, mouse in vim/tmux, terminal search.

[0.3.0]: https://github.com/hermash-git/SSHrust/releases/tag/v0.3.0
[0.2.1]: https://github.com/hermash-git/SSHrust/releases/tag/v0.2.1
[0.2.0]: https://github.com/hermash-git/SSHrust/releases/tag/v0.2.0
[0.1.0]: https://github.com/hermash-git/SSHrust/releases/tag/v0.1.0
