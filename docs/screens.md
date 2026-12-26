**English** · [Français](ecrans.md)

# SSHRUST: screen specification

Stack: Rust + iced, 100% Rust, no web and no Tauri.
Theme: dark by default, teal accent palette, status colours (green, orange, red) reserved for states.
Design inspiration: Termius (simple, modern, clean).
Scope: everything marked **[v1]** comes first. The rest is **[final]**.

> This is the original specification, written before development. The application now goes further: see the [README](../README.md).

---

## 1. Home: host list [v1]

Goal: see and start your connections.

- Left sidebar: collapsible host groups (nested folders since v0.3: `Customer/Site`, a "Folder settings" link on each folder, colour dot), search field at the top, "+ New host" button at the bottom.
- Main area: host list with name, `user@address:port`, status dot (green / grey) and last connection.
- Single click: selects the host.
- Double-click or Enter: opens a session.
- Right-click: context menu (Edit, Duplicate, Delete).
- Empty state: short message and an "Add your first host" button.
- Search filters by name and address as you type.

## 2. Host form (add / edit) [v1]

- Fields: name, address, port (default 22), user.
- Authentication: password, private key (file picker) or SSH agent.
- Folder and tags: plain fields; the folder is a path (`Customer/Site`).
- Folder settings [v0.3]: the same form opened from a folder (no name, address or port) sets default values for its hosts and sub-folders: user, authentication method, jump host, colour, buttons, highlighting, session log. An empty field inherits from the parent folder; a value set on the host wins. Inherited values are shown under each field.
- Colour [v0.3]: a theme colour for the host card and its tab (for example production in red), own or inherited.
- Actions [v0.3]: logon actions, in order: wait for a text (word or regex, delay 1 to 120 s), then send a command or a keychain secret (at most 16). A host without actions uses its folder's. The session header shows "Actions 1/2" with a "Stop" link while they run; a text not seen in time stops them with a message in the terminal.
- Protocol [v0.3]: SSH, Telnet or Serial. Serial replaces address and port with "Serial port" (typed, or picked from "Detected ports" with "Refresh"), adds speed (pick list), data bits 5–8, stop bits 1–2, parity (none, odd, even) and flow control (none, XON/XOFF, RTS/CTS), and hides the same sections as Telnet, without the red box. Telnet sets port 23, hides Authentication, Server key, the user and the jump host, removes "Test connection", and shows a red box: not encrypted, everything (passwords included) crosses the network in clear text.
- Highlighting [v0.3]: keyword highlighting rules for this host only (word or regex, theme colour), before the personal rules and presets.
- Buttons [v0.3]: snippets shown as buttons below this host's terminal (order, removal, at most 20), saved with the host.
- Session log [v0.3]: switch to log this host's terminal sessions, with the warning about secrets shown in clear text.
- Passwords [v0.3]: passwords typed inside the session (sudo, su, enable…): name, optional prompt text (empty = usual prompts), "Press Enter after", masked password field (saved to the keychain; empty = asked at first use), order and removal, at most 8. A host without passwords takes its folder's. Telnet: red box, asked every time.
- Buttons: "Test connection", "Save", "Cancel".
- Validation: errors shown under the field concerned; "Save" is disabled while the form is invalid.
- The connection test shows an in-progress state, then a readable success or failure.

## 3. Terminal session [v1]

Goal: the main screen, the one used most.

- Tab bar at the top: one tab per session, with a status dot and a close button.
- Terminal area: dark background, monospace font, visible cursor, smooth scrolling.
- Status bar at the bottom: connected host, session duration, useful shortcuts.
- Shortcuts: new tab, close tab, switch between tabs.
- If the connection is lost: banner at the top of the area with "Reconnect" and "Close".
- Button bar [v0.3]: below the terminal, only for hosts that have buttons; one click sends the snippet to the displayed session (no confirmation), buttons greyed out while disconnected, command shown on hover, "Edit" opens the host's Buttons section. A button is never cut [v0.4]: in a narrow pane, the buttons that fit whole, then "⋯" (snippets window on the bar's buttons). Hidden everywhere with Ctrl+Shift+B, the palette or Settings › Terminal; the terminal takes the room back.
- Session log [v0.3]: a "Log" badge in the session header when the session is logged (file path on hover); if the file cannot be written, a line in the terminal says so and the session goes on without a log.
- Telnet [v0.3]: a red "Telnet · unencrypted" pill in the session header and in the status bar (also on the host card), which cannot be hidden; no SFTP link, no automatic reconnection. A logon action secret is asked every time, with a red warning and no "Remember" or keychain option.
- Serial [v0.3]: a neutral "Serial · 9600 8N1" pill (line settings) in the session header, the status bar and on the host card; no SFTP link, no automatic reconnection (unplugged cable: plug it back, then "Reconnect").
- Local terminal [v0.4]: "+ Local terminal" in the tab bar (also on the empty Terminal page), Ctrl+Shift+N or the palette; tab titled with the shell's name, violet "Local · this machine" pill in the session header and the status bar instead of host and algorithms; no SFTP link, no button bar, no password button. After `exit`: neutral banner "Session ended · The local shell stopped (code N)" with "Restart" / "Close". Shell chosen in Settings › Terminal › "Local shell" (empty = system shell).
- Snippets window [v0.4]: Ctrl+Shift+S, the command palette reduced to snippets (no filters): title "Snippets · to <session>", search, ↑↓, Enter sends to the displayed session only, Esc closes, "Manage snippets" link to the Snippets page.
- Server passwords [v0.3]: a "Password" link in the session header when the host has passwords; when a password prompt is on the cursor line, a bar at the top right of the terminal offers "Type “sudo” (Ctrl+Shift+P)", "Other…" (several passwords: palette) and "Ignore"; the grid does not change size and nothing is sent without a click.
- Split panes [v0.3]: 2 to 4 panes (Ctrl+Shift+D, Ctrl+Shift+E; "Split" and "Close pane" in the tab bar), each with its own session header, terminal and button bar; the active pane has a primary-colour frame, an empty pane says "Click a tab or drag it here". Dragging a tab highlights the pane under the pointer. Shared typing (Ctrl+Shift+I, "Shared typing" button): red banner on the right of the tab bar ("Typing goes to all N panes", "Stop") and red frames on every pane while it is on.

## 4. Modal prompts [v1]

- Password or passphrase: masked field, "Remember for this session" checkbox, OK / Cancel buttons.
- Unknown host fingerprint: shows the full fingerprint, offers "Accept and continue" or "Cancel".
- Changed fingerprint: explicit red warning, with no "Accept" button by default.

## 5. Settings

- [v1]: dark / light theme, terminal font and size.
- [v0.3] Highlighting: network presets (off by default, each with a sample in its colour) and personal rules for all sessions (word or regex, theme colour, order = priority).
- [v0.3] Terminal: show or hide the button bar.
- [v0.3] Session logs: warning, "Log every session" switch, folder (Choose…, Default), file name template with an example, timestamps, new file after 10 / 50 / 100 / 500 MB.
- [v0.4] Plugins: warning (a plugin is someone else’s program, isolated, sees no secret), plugin folder with "Refresh", one card per plugin (name, version, author, description, "Unofficial plugin" pill, status: to allow, changed, asks for new permissions, disabled, stopped, active), approval inline with a red "unofficial" box and one switch per permission, "Enabled" switch, per-permission revocation, "Remove approval"; refused folders listed with their reason.
- [final]: accent colour, custom shortcuts, behaviour on close, backup and restore.
- Layout: page with sections on the left.

## 6. SSH key manager [final]

- List: name, type (Ed25519, RSA), fingerprint, date.
- Actions: generate, import, delete, copy the public key.

## 7. SFTP browser [final]

- Two panes: local on the left, remote on the right, each with a path bar.
- Drag and drop to transfer.
- Progress bar at the bottom, cancellable.

## 8. Tunnels and port forwarding [final]

- List of tunnels (local, remote, dynamic), on/off switch per tunnel.
- Creation: source port, target host, target port.

## 9. Command snippets [final]

- List: name, command, "Run in the active session" button.

## 10. Plugin page [v0.4]

- Sidebar: a "PLUGINS" group under "SECURITY", always headed by a "Plugins" entry (number of plugins, or "N ↑" when updates are available), then up to two sections per plugin (title from its manifest, in the interface language); also in the command palette.
- A section opens as a page (whole screen) or as a window over the current page (at most 760 × 600, Escape or "Close"); the plugin chooses the default, the user chooses per section on the Plugins page.
- Header drawn by SSHRUST that the plugin cannot hide: name · version · green "Official plugin" or orange "Unofficial plugin" pill · section · author · "SSHRUST is not responsible for it" · link to its settings.
- Below: the page described by the plugin (columns, rows, cards, texts, buttons, fields, switches, lists, tables, log, badges), drawn with the SSHRUST theme. No password field.
- Stopped plugin: the reason (too long, too much memory, crash, invalid answer) and "Restart". Refused request: message on the page.
- Status bar: "Plugin … · official" or "· unofficial", "· sees no secret".

## 11. Plugins page [v0.4]

- Warning (a plugin is someone else’s program, isolated), plugin folder and "Refresh".
- "Official plugins" [0.4.1]: one card per plugin of the signed official list, even with nothing installed: name and description (signed catalog, in the app's language), green pill, repository, then "Install" (opens the confirmation card below), "Installed" or "Update". Without a verified list: "click Check now".
- "Install from GitHub": `owner/repository` field → confirmation card **before anything is written**: name, version, origin, signing key, permissions with one switch each, green "official" box or red "unofficial, SSHRUST is not responsible" box.
- State of the last check ("Official list #N verified", error) and "Check now".
- One card per plugin: status, pill, origin and key, "Enabled", one switch per permission, Page / Window per section, "Remove the approval", "Update available: X" + "Update", "Check for an update", "Go back to version …", "Uninstall" (confirmed). A withdrawn version shows a red box and does not run.

## 12. Docker plugin [v0.4]

- Official plugin developed in its own repository, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker). One section "Docker"; it asks for `docker`, `docker.files`, `hosts.read` and `storage`.
- Top: host choice (hosts where you ticked Docker; the last one is remembered), engine badge "Docker 27.3.1 · API 1.47", a refresh button. Tabs Containers / Images / Volumes / Networks / Stacks. Nothing is asked to Docker before the page is shown.
- Containers (v0.5): grouped by compose project (then "No project"), each group can be collapsed and says how many run and how many have a problem. Search (name, image, port, project) and filters All / Running / Stopped / Problems (unhealthy, restarting, dead, ended with an error) with their counts. Columns: name and image, state with health and duration, CPU curve and value, memory bar, ports, buttons (Shell, Log, Restart, Stop; or Start, Log, Delete). "Live" reads the list and the usage again about every 5 seconds, only while the page is shown. Tick boxes: a bar gives Start, Restart, Stop, Delete, each with the number of containers it applies to; everything but Start asks for a confirmation. 150 containers drawn at most.
- A row opens a card in place of the list ("Back to the list"): name, state pill, short id, "Start" or "Stop", "Restart", "Statistics" (one line like `docker stats`), "Delete" in two clicks (red box). Live log below (last 200 lines, then followed; 500 lines kept), "Stop following".
- Running container card: "Shell" first. SSHRUST asks "Open a shell in “web” on docker?" (plugin name; with sudo, a box says sudo will ask its password in the terminal), then opens a terminal tab "docker · web".
- Stacks tab (v0.5): table stack · status · files, with Start or Restart on each row. A row opens the stack: status, "Check", "Save", "Save and deploy", then "Restart", "Pull images", "Stop and remove…" (confirmed; volumes and files are kept). One tab per compose file and one for the `.env` (values hidden until "Show and edit"; "Create" if there is none), each with an editor and, beside it, the problems found (line, "Go to line", correction when it is safe), the variables of the file and the deployment options. "Services" lists the containers of the stack; "Deployment" shows the command and its live output, the commands run from SSHRUST on this stack, and when each container was created (Docker keeps no other history). A stack made by a tool in a container shows where its file really is. A file changed on the server since it was opened is never overwritten: the differences are shown and you choose. Leaving or changing host with unsaved changes asks first.
- Images tab (v0.5): search, filters All / Unused / Updates with counts, one row per image (tags, update state, containers using it, size, date). "Check for updates" compares each tag with its registry, only when you ask (60 tags at most). "Pull…" downloads with a progress bar per layer and a Cancel button, one image at a time; afterwards the page names the containers still on the old image. A row opens the card: digest, platform, command, names of the variables (never their values), history of the layers, tags to add or remove. Deleting is off, with the reason, while a container uses the image.
- Volumes tab (v0.5): size (computed by Docker, may take a while), stack, containers using it, "Create…". "Browse" reads a volume through a temporary container (see `security.md`): folders, sizes, dates, start of a text file.
- Networks tab (v0.5): driver, subnet, containers with their address, "Create…" (bridge, macvlan, ipvlan, subnet, gateway, internal). The networks Docker provides cannot be deleted.
- "Clean up…" on these three tabs: each line gives the number and the estimated size BEFORE, the confirmation lists the exact names, and the page then says how much space was freed. Volumes are shown in red: their data is lost.
- No host ticked: the page says where to tick one (the plugin card on the Plugins page).

## 13. Tailscale plugin [v0.4]

- Official plugin developed in `plugins/tailscale/` (its own repository at v0.4.0), read only. One section "Tailscale"; it asks for `tailscale.read`, `hosts.propose` and `hosts.read`. Its sidebar badge says "3 online" (green), "stopped" (orange), "error" or "missing" (red).
- Top: "Tailscale", badge "N online" or the state, MagicDNS suffix, "Refresh".
- Filter field (name, address, OS, tag), switch "Offline too" (offline machines hidden by default), "Add to SSHRUST (N)" (machines shown, not this computer, not already in SSHRUST).
- Table name · status · OS · address (MagicDNS) · IP · tags · last seen · SSHRUST ("yes" when the address is already a host). A row proposes that machine alone.
- SSHRUST window "Tailscale proposes N hosts": folder, list with names, addresses and tags, "N machines are already in your hosts", Cancel / "Add N hosts". Then a line "N added, M already there."
- Tailscale missing, daemon not answering or stopped: a box says what to do ("install it", "is the service running?", "tailscale up"), and "Refresh".

## Cross-cutting

- Notifications: messages at the bottom right that disappear on their own; connection errors stay until closed.
- Keyboard accessibility: every screen can be used without a mouse.
- States to plan for every screen: empty, loading, error, normal.
