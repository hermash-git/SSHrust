**English** · [Français](securite.md)

# SSHRUST: security (review document)

Status: step 5 is complete: **5a** (russh 0.66.1), **5b** (known_hosts), **5c** (keychain),
**5d** (locking), **5e** (SSH agent). Later steps that touch security have their own sections
below.

In the interface, the encrypted vault is called the **keychain**; in the code it is still the
`vault` (`crates/vault`, `vault.age`).

## Threats addressed

| Threat | Response |
|---|---|
| Intercepted connection (man in the middle) | Host key checked at every connection; changed key = connection blocked |
| Malicious server exploiting the client | russh upgraded to 0.66.1 (RUSTSEC-2026-0492, -0493, -0494 fixed) |
| Secrets readable on disk | Only in the encrypted keychain (age), on explicit request; nothing in plain text |
| Secrets in logs | No `println!`/`tracing` of a secret; masked `Debug` (`Auth`, `SecretSlot`) |
| Malicious paste into the terminal | `encode_paste` removes every control character (including `ESC [ 201 ~`) |
| Traffic recorded today, decrypted later by a quantum computer | Hybrid post-quantum key exchange first (ML-KEM, sntrup761), shown in the status bar |
| Session log read by someone else | Off by default, warning, files `0600` (Linux, macOS), escape sequences removed |
| Logon action secret sent to the wrong place | Only in the keychain, sent to its own session after the expected text, echo of the previous send ignored |
| Command typed once, run on every server by mistake (shared typing) | Off at start, only with 2 panes or more, red banner and frames that cannot be hidden, stops by itself below two panes |
| Telnet session read or changed on the network | Red "unencrypted" pill that cannot be hidden, no stored secret (action secrets asked every time), no SFTP, tunnels, jump host or automatic reconnection |
| Serial console used by another program at the same time | Port opened in exclusive mode, released only once both threads have stopped; no change to device rights |
| Session password (sudo, enable) sent without the user knowing or to another server | Only in the keychain, sent after a gesture only (shortcut, button, palette, click on the proposal), to the session it was made in, without control characters; Telnet asks every time |
| Plugin that reads secrets, freezes the app or imitates a SSHRUST page | WebAssembly without any import, limits on memory and computing, its own thread, permissions checked by SSHRUST (never a secret), approval tied to the file hash, reserved names and a header it cannot hide |

Currently out of scope: a compromised local machine (keylogger, reading the process
memory), host certificate authorities (`@cert-authority`), revocation (`@revoked`).

## Host key verification (5b)

Code: `crates/core/src/known_hosts.rs`, `crates/core/src/session.rs` (`Client::check_server_key`),
`crates/app/src/app.rs` (`connect`, `on_host_key`), `crates/app/src/form.rs` (`judge`).

### Files

- **`~/.config/sshrust/known_hosts`** (Linux; `SSHRUST_KNOWN_HOSTS` for another file):
  OpenSSH format, the only file SSHRUST writes.
- **`~/.ssh/known_hosts`** (`SSHRUST_SSH_KNOWN_HOSTS`): **read-only**, to recognise servers
  already approved with OpenSSH. Hashed names (`HashKnownHosts`) are recognised.

### Rules (`KnownHosts::check`)

1. A recorded key **of the same type but different**, in **any** file: `Changed` →
   connection **blocked**, even if another file knows the presented key (stricter than
   russh's lookup, which stops at the first match).
2. Identical key found and no difference elsewhere: `Known`.
3. Otherwise `Unknown`; `other_types = true` if the host is known with other key types
   (stronger warning, as in OpenSSH).
4. Unreadable entry for this host, or unreadable file: **error** (refusal, no guessing).
   Missing file: ignored.

The comparison is on the key data (`key_data`), not on the comment. A host certificate is
checked through its public key (no authority is handled).

### Connection flow (application)

1. `probe_host_key`: key exchange with a handler that **records and then refuses** the key.
   No authentication; no secret is requested or sent.
2. `known` → continue (secret if needed, then session).
   `unknown` → "First connection to this server" modal: key type, full SHA256 fingerprint,
   "Trust and connect" / "Cancel" (Escape = cancel). Trusting **adds the key that was read**
   to SSHRUST's file.
   `changed` → **blocking** red screen with no accept button by default; it shows the file
   and the standard command `ssh-keygen -R "[host]:port" -f "<file>"` (russh's line numbers
   are wrong after a comment line, so they are not shown).
   **Deliberate replacement** (the user's decision): a secondary red button "Trust the new
   key" appears; it stays disabled until the **exact host name** has been retyped
   (`replace_confirmed`). `KnownHosts::replace` then removes this host's plain-text entries
   from SSHRUST's file (copy to `<file>.old`, like `ssh-keygen -R`), records the new key, and
   the key is checked again. If the old key is in a read-only file (`~/.ssh/known_hosts`),
   the button is offered too (the user's decision, v0.2): that file is not modified (the
   `ssh-keygen -R` command is shown to clean it up), but a key approved in SSHRUST's file
   **is authoritative** for the host: `check` reads that file first and answers "known"
   without looking at the read-only files. Rationale: this key can only have been written
   there by an explicit decision (trust at the first connection, or replacement after
   retyping the name). A key known ONLY to a read-only file stays blocked if another file
   knows a different key.
3. The session checks the key again with the `KnownHosts` policy: if it changed between
   reading and connecting, the connection fails (`UnknownHostKey` / `HostKeyChanged`).

The form's "Test connection" button follows the same rules; "Trust this key" writes the key
that was read to SSHRUST's file.

### Migration from step 4

Fingerprints approved at step 4 (`fingerprint` field of `hosts.toml`): at the first check,
if the server key has **the same fingerprint**, it is added to `known_hosts` and the field is
cleared; if it is **different**, the connection is blocked. The field is never written again.

### "Fixed fingerprint" policy

`HostKeyPolicy::Fingerprint` (exact expected fingerprint) is used by the tests and the CLI
(`crates/core/examples/shell.rs`). There is **no** policy that accepts any key.

## Encrypted keychain (5c)

Code: `crates/vault/src/lib.rs` (core), `crates/app/src/locking.rs` (application).

### Cryptographic choice

**age** (crate `age` 0.13, no options): the master password is derived with **scrypt**, the
content is encrypted and authenticated with streaming **ChaCha20-Poly1305**. We wrote no
format, no nonce handling and no parameters: everything is delegated to age (specified
format, recoverable with the `age`/`rage` tool). scrypt cost tuned by age for ~1 s:
**1.2 s** measured here in release (`cargo run --release -p sshrust-vault --example kdf_timing`).
When opening, age refuses a cost more than 16 times the machine's (protection against a
booby-trapped file).

### File

`~/.config/sshrust/vault.age` (`SSHRUST_VAULT_FILE`), written atomically (temporary file then
rename), permissions **0600**. On Windows (`%APPDATA%\sshrust\config\vault.age`), Unix bits do
not exist: the file inherits the user profile's permissions (the user, SYSTEM and
administrators only), which is equivalent to 0600; it is encrypted anyway. Same for
`hosts.toml`. Decrypted content: TOML `version` + list of `host_id` / `secret` (passwords and
passphrases only; private keys stay in their own files). Unreadable in a text editor: checked
by a test (no secret, field name or master password in the bytes).

### In memory

- Open keychain: secrets in `Zeroizing<String>`, master password in a `SecretString` (wiped
  on drop). **Locking = destroying the `Vault` value.**
- The decrypted content read from disk goes through a `Zeroizing` buffer, then each `String`
  is **moved** (same buffer) into a `Zeroizing`.
- To write, `save_job` serialises into a `Zeroizing` buffer and wipes the temporary copies of
  the secrets; the (slow) encryption then runs in `spawn_blocking`.
- `Debug` of `Vault`, `SaveJob` and `VaultHandoff`: no secret.

### Application

- Creation from the sidebar: master password typed twice, **at least 10 characters**
  (`check_master`), "cannot be recovered" warning.
- Existing keychain: **lock screen** at startup, **opaque** background (nothing visible
  underneath); at startup only, "Continue without the keychain" is possible. While this
  screen is shown, **no key** reaches the sessions or the shortcuts.
- Wrong password: message, field cleared, try again.
- Secrets: the connection prompt offers "Save in the keychain" (if open); when connecting,
  the lookup order is: keychain, then remembered for the session, then prompt. Deleting a
  host forgets its secret; the host menu can forget a secret that has become wrong (it is
  never deleted automatically).
- Manual locking: keychain destroyed, "for this session" secrets wiped, lock screen that can
  NOT be bypassed. Open sessions keep running underneath.
- Writes: one at a time (`SaveQueue`); a request during a write triggers another one with the
  latest state, so an old save never overwrites a newer one.

### Locking (5d)

- **Automatic** after **15 minutes** without activity (`AUTO_LOCK_AFTER`;
  `SSHRUST_AUTO_LOCK_SECS` for testing, minimum 5 s). Activity = key press, click, wheel,
  including in a field; NOT mouse moves (too frequent) nor session output (which is not a
  human presence).
- **Manual**: Ctrl+Shift+L or the "Lock now" button of the Keychain page.
- Only active if a keychain exists (its master password unlocks) and the screen is not
  already locked. Without a keychain, Ctrl+Shift+L explains that one must be created.
- Effect: decrypted keychain destroyed, "for this session" secrets wiped, modal closed, lock
  screen that **cannot be bypassed** and is opaque; no key reaches the sessions, which keep
  running underneath.
- When unlocking, the inactivity clock restarts from zero (otherwise it would lock again at
  once).
- Checked by a timer every `delay / 4` (bounded between 1 and 30 s).

### Known limits (keychain)

- Typed text (master password, secrets) goes through iced `String`s and through the internal
  buffers of `toml`/`age`: not wiped.
- The master password stays in memory while the keychain is open (needed to re-encrypt on
  every change).
- The master password can be changed in Settings › Security (`Vault::change_master`, after
  `Vault::verify_master`).

## SSH agent (5e)

Code: `crates/core/src/session.rs` (`authenticate_with_agent`).

- Private keys **stay in the agent**: SSHRUST never reads or receives the key; the agent signs
  the authentication challenge. No secret is requested or stored.
- Unix: `SSH_AUTH_SOCK` socket (or an explicit path, used by the tests).
- Windows: the `SSH_AUTH_SOCK` named pipe if set, otherwise the "OpenSSH Authentication Agent"
  service (`\\.\pipe\openssh-ssh-agent`), otherwise Pageant (PuTTY). The agent is reached
  **before** the server: missing or empty agent = clear error, with no network traffic.
- Each identity in the agent is offered until one is accepted (best RSA hash chosen if
  needed). Beware: an agent loaded with many keys can hit the server's `MaxAuthTries`, as
  with OpenSSH.
- Agent forwarding to the server is **not** enabled.

## Clickable links (10c)

Terminal text comes from the server: a displayed link (plain address, or an OSC 8 link whose
visible text may differ from the address) cannot be trusted.

- Opened only by a deliberate gesture: Ctrl+click (Cmd+click on macOS) on the link underlined
  while hovering with Ctrl held. Never opened automatically.
- Allowed schemes: `http://`, `https://`, `mailto:` (`links::is_openable`, tested). Refused:
  `file://`, local paths, `javascript:`, `smb://`, any other scheme; addresses longer than
  2,048 bytes, or with a space or a control character. A refused link is not even underlined.
- Opened with the `webbrowser` crate (default browser) rather than `open`: `open` hands the
  target to the system opener, which would also launch a file or an executable. The filter is
  checked again right before the call, which happens off the UI thread.

## Tunnels (11) — reviewed on 2026-12-12

- **Fixed during the review**: a -R tunnel on a FIXED port was registered under port 0
  (russh 0.66 returns 0 when the server's reply contains no port): every channel was refused
  and `stop()` cancelled the wrong port, so the listener stayed open on the server (test
  `remote_tunnel_on_a_fixed_port_works_and_is_released`). The form no longer rewrites a
  hand-chosen listening address (e.g. `192.168.1.10`) to `0.0.0.0`, and the checkbox shows
  the actual address. A repeated accept error no longer makes the listening loop spin (100 ms
  pause).

- **Listening**: `127.0.0.1` by default. Listening on another address (`0.0.0.0`) is an
  explicit checkbox in the form, with a warning; the tunnel then carries a red "network"
  badge and the preview reminds it (`TunnelSpec::is_exposed`, tested). The listening address
  must be a literal IP (or `localhost`): no DNS name that could target an unexpected
  interface.
- **Remote tunnel (-R)**: the server can open a `forwarded-tcpip` channel ONLY for a tunnel
  requested by this session (exact address and port); any other channel is refused
  ("administratively prohibited") with no local connection. With `GatewayPorts no` (the
  common case), the server only listens on its loopback.
- **Connection**: one dedicated SSH connection per host, opened through the normal flow (host
  key read then confirmed or blocked, secret from the keychain or prompt) and closed when the
  host's last tunnel stops; dropping the connection stops all its tunnels.
- **File**: tunnels are stored in `hosts.toml` (`[[hosts.tunnel]]`), with no secret.
- **Known limit**: a local tunnel accepts any connection that reaches its port (like
  `ssh -L`); on `127.0.0.1`, that includes other accounts on the same machine.
- **Test server**: `docker/Dockerfile` adds `cont-init/50-tunnels`
  (`AllowTcpForwarding yes`, `GatewayPorts` left at `no`).

## Jump hosts / ProxyJump (12) — reviewed on 2026-12-12

- **Key checked at EVERY hop**: each jump host, then the target, goes through the flow of a
  direct host, in order: key read (`Session::probe_host_key` through the hops already
  crossed, accepting nothing), confirmed if unknown, connection BLOCKED if changed; a secret
  for each hop (keychain, remembered or prompt). Nothing is sent to the target before every
  hop has been checked. The session then checks each key again (`known_hosts`), as for a
  direct connection (tests `changed_jump_key_blocks_before_anything_else`,
  `changed_key_behind_the_jump_blocks`).
- **Never direct**: a host that goes through a jump host is never reached directly, even if
  the flow was interrupted (`a_host_behind_a_jump_never_connects_directly`). A deleted jump
  host or a loop stops the connection before any key is read (`JumpError`). During a flow,
  any other connection is refused (a late key read cannot open a session to the jump host).
- **What a jump host sees**: only end-to-end encrypted traffic (`direct-tcpip` channel then
  `connect_stream`); no agent forwarding (`ForwardAgent`) is requested. The jump host knows
  the target's address and port.
- **Errors**: `Error::Jump` names the failing jump host (`jump host "bastion": …`) and keeps
  the nature of its cause (a changed key is never retried automatically).
- **Reconnection**: automatic only if the secret of the target AND of every jump host is
  available without a prompt; otherwise the session is reopened from the Hosts page.
- **Form**: the "Jump host (ProxyJump)" list only offers hosts that do not create a loop;
  saving checks it again. Deleting a host used as a jump host shows which hosts depend on
  it. "Test connection" does not read the key of a host behind a jump host (it is read at the
  first connection, through the jump host).
- **Import**: a `ProxyJump` naming a single, already known host is imported; chains (`a,b`),
  `user@host:port` forms and `none` are not (reported after the import).
- **Known limits**: tests run on a single server that reaches itself (not two distinct host
  keys); the hops' secrets are copied while the next hop's key is read (`Zeroizing`, wiped
  afterwards).

## SFTP: several items and folders (15)

- A name received from the server is never used locally if it could leave the chosen folder:
  `is_safe_name` refuses the empty name, `.`, `..`, `/`, `\\`, the null character (and `:` on
  Windows). The item is skipped and counted ("N skipped") instead of being written.
- Inside a transferred folder, symbolic links and special files are never followed (neither
  locally nor on the server): no copy outside the tree and no loop. Depth limited to 32
  levels. Only items picked by hand are followed if they are links (as before).
- Overwriting: every item already present at the destination is listed in a single
  confirmation; an existing folder is completed (its files with the same name are replaced).
- An interrupted file is handled as before (`.part` deleted locally, partial file deleted on
  the server); the files of the batch already copied are kept.

## Updates (16)

- Only source: `api.github.com/repos/hermash-git/SSHrust/releases/latest` over HTTPS (rustls,
  bundled Mozilla roots); drafts and pre-releases are never offered; a version is only offered
  if it is NEWER (no downgrade).
- A package is only offered if a `.minisig` signature is published next to it. The package is
  downloaded IN MEMORY (512 MB at most) and nothing is written to disk before the minisign
  check (`minisign-verify`, pre-hashed Ed25519, no homemade cryptography) with the public key
  BUILT INTO the application.
- The (signed) trusted comment must contain `file:<name of the downloaded file>`: an old,
  correctly signed package cannot be served again under the name of a new version.
- Installation: AppImage replaced through a temporary file + rename (never half-written);
  Windows installer launched, then the app closes; DMG opened (the user drags the app);
  `.deb` saved with the `sudo apt install …` command (the application never elevates its
  privileges).
- Private key: GitHub secret `MINISIGN_SECRET_KEY`, used only by the workflow's `sign` job
  (temporary 0600 file deleted after use); it never goes through Claude. The project's public
  key is built into `update.rs` (`PUBLIC_KEY`, ID `A1801DA882CBF805`, Ed25519 created with
  `minisign -G -E -W`: otherwise minisign 2.x creates an SLH-DSA key that neither
  `minisign-verify` nor the workflow's minisign 0.11 can read). If the private key is lost or
  leaked: new key pair, new secret, and a new version of the application that users install
  by hand.
- Privacy: at most one request a day, can be turned off (Settings › Updates); only the
  `User-Agent: SSHRUST/<version>` header is sent.
- Limit: v0.1.0 does not know about updates; v0.2.0 has to be installed by hand once.

## Post-quantum key exchange — 2026-12-15

Threat: **"store now, decrypt later"**. Someone who records SSH traffic today could decrypt
it once a large quantum computer can break the classical key exchanges (X25519, ECDH, DH).
What a session carries (passwords typed in the terminal, files, configurations) can stay
sensitive for years, so protection has to start now. The host key and authentication are not
affected by this threat: they only matter at the moment of the connection.

Code: `crates/core/src/session.rs` (`KEX_ORDER`, `is_post_quantum_kex`, `Algorithms::kex`),
`crates/app/src/app.rs` (status bar).

- **Hybrid exchanges first** (`KEX_ORDER`, written in SSHRUST rather than taken from russh, so
  that a russh upgrade cannot change it silently): `mlkem768x25519-sha256` (ML-KEM-768,
  FIPS 203, the OpenSSH 10 default), `sntrup761x25519-sha512` and its older name
  `sntrup761x25519-sha512@openssh.com` (OpenSSH 8.5 to 9.x), then the NIST curve hybrids
  `mlkem768nistp256-sha256` and `mlkem1024nistp384-sha384`. Classical exchanges come after:
  `curve25519-sha256`, then the Diffie-Hellman groups (SHA-256 and SHA-512 only, never SHA-1).
- **Hybrid** means the post-quantum algorithm is combined with X25519 (or a NIST curve): the
  session is broken only if **both** are. A flaw in the young post-quantum implementations
  therefore does not bring the protection below today's classical level.
- **The client chooses**: in SSH the first algorithm of the client's list that the server also
  offers wins, even if the server prefers a classical one (tested).
- **Older servers still connect** with a classical exchange; the session is then flagged.
- **Status bar**: the negotiated exchange (`mlkem768x25519`, `sntrup761x25519`,
  `curve25519`…) followed by a "Post-quantum" badge (green) or "Not post-quantum" (orange).
- **Libraries** (russh 0.66.1, Apache-2.0): ML-KEM comes from `ml-kem` 0.3 (RustCrypto,
  Apache-2.0 OR MIT, russh default feature `kex-mlkem`); sntrup761 comes from `sntrup-kem`
  **0.1.0-rc.0** (RustCrypto, MIT OR Apache-2.0, feature `kex-sntrup` turned on by SSHRUST).
  The latter is a **release candidate**, pinned by russh, and to our knowledge neither crate has had a
  published independent audit: an accepted risk thanks to the hybrid construction.
- Strict key exchange (`kex-strict-c-v00@openssh.com`, the fix for the Terrapin attack)
  stays offered.

Out of scope: post-quantum host keys and signatures (ML-DSA): they protect the connection
when it is made, not recorded traffic, and servers do not offer them yet.

Tests: `post_quantum_kex_comes_first` (order, no SHA-1, strict kex, every name known to
russh); `tests/kex_pq.rs`, without Docker, against a local russh server: ML-KEM and sntrup
negotiated, the client order wins over a server that prefers curve25519, a classical server
still connects and is flagged; `key_exchange_is_post_quantum` (Docker): the test server
negotiates `sntrup761x25519-sha512` (Debian OpenSSH 9.2) or `mlkem768x25519-sha256`
(OpenSSH 10.3 image).

## Session logs (20) — 2026-12-15

Threat: the log is **a copy on disk, in clear text, of everything the server displays**. It
may contain secrets shown on screen (a password printed by a script, a key, a token, a
configuration). Passwords typed at a prompt are not logged, because the server does not echo
them; everything else that is typed is echoed by the server and logged.

Code: `crates/terminal/src/log_text.rs` (text extraction), `crates/app/src/session_log.rs`
(files), `crates/app/src/session.rs` (copy of the output).

- **Off by default**: a global switch (Settings › Session logs) and a per-host switch (host
  form). A visible warning explains the risk in both places.
- **Files `0600`, folders created `0700`** (Linux, macOS). An existing folder chosen by the
  user keeps its permissions. On Windows, files inherit the permissions of the user profile.
  **Logs are not encrypted** (possible later).
- **The file name never leaves the folder**: the variables (`{host}`, `{user}`…) and the
  template are cleaned (`/`, `\`, `:`, `..` and control characters replaced).
- **Plain text only**: every escape sequence (colours, titles, OSC 8 links, clipboard
  requests…) is removed by the `vte` parser that alacritty uses; a full-screen application
  (vim, htop, less) is replaced by one line. A log opened in a terminal (`cat`) cannot send it
  sequences.
- **Never slows the session**: the bytes go to a dedicated thread through a queue bounded to
  32 MiB of pending bytes (memory cannot grow without limit), without waiting; if the disk cannot keep up, the missing bytes are counted and the log says
  so (`[N bytes lost…]`). A write error (full disk) stops the log, not the session.
- **Rotation without deletion**: past the chosen size, output goes to `name.2.log`,
  `name.3.log`…; SSHRUST never deletes a log.

Tests: `log_text::tests` (sequences, UTF-8 split between packets, corrections, full screen,
endless line), `session_log::tests` (names, 0600 / 0700, reconnection, rotation, full queue),
`tests/log_docker.rs` (real session: no ESC byte, 0600; 20 MB flood with and without log).

## Shared typing in split panes (21) — 2026-12-15

Threat: a command typed in one pane also runs on every other server (for example a `reboot`
meant for one machine), because the user forgot that shared typing was on.

Code: `crates/app/src/panes.rs` (`broadcast_targets`, `broadcast_key`, `broadcast_paste`).

- **Off at start**, never saved in the settings; it can only be turned on with two panes or
  more and **stops by itself** as soon as one pane is left.
- **Visible all the time**: while it is on, a red banner on the tab bar says how many panes
  receive the input, with a "Stop" button, and every pane has a red frame. Nothing hides them.
- **Only typed keys and pastes**: shortcuts (copy, scrolling, search, application shortcuts),
  snippets, the button bar and the snippets window (Ctrl+Shift+S, "⋯") still go to one
  session only. Mouse events stay local.
- **Each terminal encodes its own keys** (application cursor mode of vim, bracketed paste):
  the same key is not blindly copied as bytes from one session to another.
- Only the **connected** sessions **shown in a pane** receive the input; a session hidden in a
  tab never does.

Tests: `panes::tests` (off at start, targets, per-terminal encoding, stop below two panes) and
`crates/app/tests/panes_docker.rs` (one command typed once reaches four real sessions).

## Logon actions (23) — 2026-12-16

Code: `crates/app/src/logon.rs` (`LogonRun`), `crates/core/src/hosts.rs` (`LogonAction`),
`crates/vault/src/lib.rs` (`action_secrets`).

Threat: an action sends a secret (an `enable` password, for example) to the wrong place: to
another session, before the expected prompt, or into a file in clear text.

- **No secret in `hosts.toml`**: an action only says "send the secret of action N". The secret
  is in the encrypted keychain (`[[action_secrets]]` inside the age file, keyed by the action's
  identifier), or asked for in a masked prompt ("Remember for this session" keeps it in memory,
  wiped on lock). Duplicating a host gives its actions new identifiers: the copy never reuses
  the original's secret. The secret of a deleted action is removed from the keychain (at the
  next save of a host or folder while the keychain is unlocked).
- **Sent only to its session**, after the server's host key has been checked like any
  connection, and only once the expected text has appeared. Shared typing, other panes and
  other tabs never receive it.
- **The echo cannot trigger the next action**: the text is searched only in what the server
  shows after the last send, and the line of that send (its echo) is skipped until its line
  break. A command that contains `Password:` therefore never releases the secret by itself.
- **Bounded**: at most 16 actions, a delay of 1 to 120 s per action (a value edited by hand is
  clamped), expected text of 256 characters at most, regular expressions with a size limit.
  A text not seen in time stops the chain with a message in the terminal; nothing more is sent.
- **Limits**: a server you connected to can still display the expected text to obtain the
  secret; that is the nature of the feature, so only put secrets on hosts you trust. The bytes
  sent go through russh, whose buffers are not wiped (same limit as passwords). An older
  version of SSHRUST opens a keychain holding action secrets but drops them if it saves it.

Tests: `logon::tests` (echo ignored, old prompt ignored, delay, regex, secret asked once and
sent to its session only, cancel and stop), `hosts::tests` (identifiers, inheritance, copy),
vault tests (separate storage, old keychain) and `crates/app/tests/logon_docker.rs` (two
actions on a real session, secret never shown, text never seen stops the chain).

## Telnet (24a) — 2026-12-16, to be reviewed

Code: `crates/core/src/telnet.rs` (codec), `crates/app/src/session.rs` (`run_telnet`),
`crates/core/src/hosts.rs` (`Protocol`).

Threat: Telnet sends everything **in clear text**, passwords included, and authenticates
nothing: anyone on the path can read and change the traffic. SSHRUST only offers it for
devices that do not speak SSH, and never lets it look like a protected session.

- **Warning that cannot be hidden**: a red "Telnet · unencrypted" pill in the session header,
  in the status bar and on the host card, plus a red box in the host form. No setting turns
  them off.
- **Nothing SSH-like is pretended**: no host key, no SSH authentication, no SFTP, tunnels or
  jump hosts (a jump inherited from a folder is ignored, never used to reach the device). The
  form hides those sections; asking for SFTP or a tunnel on a Telnet host is refused.
- **No stored secret**: the login and password are typed in the terminal. A logon action that
  sends a secret asks for it **every time**: the keychain and "Remember for this session" are
  never used for a Telnet session, even if the same action already has a saved secret, and the
  prompt says the secret will cross the network in clear text.
- **No automatic reconnection**: only the "Reconnect" button, so nothing reconnects in clear
  text on its own.
- **Minimal negotiation** (RFC 854, NAWS RFC 1073, terminal type RFC 1091): the client accepts
  only the server's ECHO and SUPPRESS-GO-AHEAD and offers only NAWS, TERMINAL-TYPE
  (`XTERM-256COLOR`) and SUPPRESS-GO-AHEAD; every other option is refused. It answers only a
  change of state (no negotiation loop), keeps at most 1 KiB of a sub-negotiation, and doubles
  the byte 255 in what it sends. Pure module, unit tested.
- **Limits**: the session log, if enabled, records the Telnet session like an SSH one
  (passwords are not in it as long as the server does not echo them). A server or anyone on
  the path can display the expected text of a logon action to obtain its secret: with Telnet
  this is also readable on the network, hence the prompt every time.

Tests: `telnet::tests` (negotiation, escaping, `CR NUL`, oversized sub-negotiation),
`chain::tests::a_telnet_host_opens_directly_and_refuses_sftp_and_tunnels`,
`logon::tests::in_the_app::a_telnet_session_always_asks_the_secret_and_never_keeps_it`,
`tab::tests::auto_reconnect_only_after_an_unexpected_loss`, form and file tests, and
`crates/app/tests/telnet_local.rs` against a local busybox `telnetd` (login by two actions,
window size and resize, vim, log without escape sequence or password, normal end on `exit`).

## Serial port (24b) — 2026-12-16, to be reviewed

Code: `crates/core/src/serial.rs` (`SerialLink`), `crates/app/src/session.rs` (`run_serial`),
`crates/core/src/hosts.rs` (`Host::serial`).

Threat: a serial console is a local cable, so nothing crosses the network, but it gives
administrator access to the device and the port can be held or read by another program on the
computer.

- **Library**: `serialport` 4.10 (MPL-2.0, maintained), built **without libudev**: on Linux
  the port list is read from `/sys/class/tty` (SSHRUST checks the folder exists, the library
  panics otherwise). MPL-2.0 is a per-file licence: SSHRUST uses the crate unchanged, which is
  compatible with `MIT OR Apache-2.0`.
- **Exclusive access**: the port is opened in exclusive mode (`TIOCEXCL` and `flock` on Unix),
  so another program cannot read or write it at the same time; a busy port gives a clear error.
  Closing the tab waits for the read and write threads, so the port is free again when the
  session reports its end ("Reconnect" can reopen it at once; the end-to-end test checks it).
- **Same rules as SSH for the rest**: no SFTP, tunnels or jump host (an inherited jump is
  ignored), no automatic reconnection. Logon action secrets may come from the keychain (the
  cable is local), unlike Telnet.
- **Neutral pill** "Serial · 9600 8N1" in the session header, the status bar and the host card,
  so the line settings are always visible.
- **Permissions**: SSHRUST never changes the rights of a device. On Linux a refused port gives a
  message suggesting the `dialout` group.
- **Limits**: line settings outside 5 to 8 data bits or 1 to 2 stop bits are refused (file
  edited by hand). The session log, if enabled, records the console like an SSH session. Not
  tested on real hardware (USB adapters, Cisco console cable), on Windows (`COM`) or on macOS:
  only pseudo-terminal pairs here.

Tests: `serial::tests` (settings, file format, missing port, virtual port both ways),
`chain::tests::a_serial_host_opens_directly_with_its_line_settings`,
`form::tests::serial_hosts_keep_the_port_name_and_line_settings`,
`errors::tests::serial_errors_say_what_to_do`, and `crates/app/tests/serial_local.rs` (the
real session task on a pseudo-terminal pair: both ways, log without escape sequence, normal end
with the port released, missing port, cable unplugged; runs in CI on Linux only: on macOS, `serialport` sets the speed with the `IOSSIOSPEED` ioctl, which fails on a pseudo-terminal, so these tests cannot run there; real adapters are not affected, but macOS serial remains untested).

## Server passwords on demand (25) — 2026-12-18, to be reviewed

Code: `crates/app/src/passwords.rs` (prompt detection, encoding, sending),
`crates/core/src/hosts.rs` (`SessionPassword`), `crates/vault/src/lib.rs` (`action_secrets`).

Threat: a password typed inside a session (`sudo`, `su`, `enable`) sent to the wrong session,
sent without the user knowing, shown on screen, or written in clear text on disk.

- **Storage**: `hosts.toml` keeps only the name, the optional prompt text and "press Enter"
  (`[[hosts.password]]` / `[[folder.password]]`). The secret goes to the encrypted keychain, in
  the same list as logon action secrets (one id sequence for both). With the keychain locked,
  nothing is saved: the password is asked at first use. A host without passwords takes its
  nearest folder's.
- **Never without a gesture**: nothing is sent automatically. Sending needs Ctrl+Shift+P, the
  header's "Password" button, a palette entry, or a click on the proposal bar. The bar only
  *offers* (it can be turned off in Settings › Terminal).
- **Its own session only**: the bytes go to the tab the gesture was made in, connected, and
  only if the password belongs to that tab's host (or its folder). Never to other panes, even
  with shared typing on: `Tab::send_password` writes directly, outside `broadcast_key`.
- **Prompt detection** (for the bar and the shortcut): the line of the cursor, up to the cursor,
  only when the view is at the bottom; it must end with `:` and contain *password*,
  *passphrase*, *mot de passe* or *passcode* (200 characters at most), or contain the entry's
  own prompt text. The proposal is dismissed after a send or "Ignore", and comes back on the
  next line (a new prompt after "Sorry, try again.").
- **Bytes sent**: the password without any control character (so no `ESC` or hidden newline),
  then `\r` if asked, in a buffer wiped after use (`Command::WriteSecret`, `Zeroizing`).
- **Telnet**: the password crosses the network in clear text; it is asked at **every** use,
  never taken from the keychain nor remembered, and the prompt shows the "clear text" warning.
- **Limits**: SSHRUST cannot know whether the server echoes what is typed; if it does (a prompt
  look-alike printed by a program), the password appears on screen. A server can print a
  password prompt on purpose: it then gets a *proposal*, never the password without a click.
  The detection ignores prompts drawn with cursor movements that leave the cursor elsewhere.
  A copy of the password lives in russh's buffers until it is sent (see "Known limits").

Tests: `passwords::tests` (prompts recognized without false alarms, proposal choice, encoding,
form editing; in the app: sent only after a gesture and to its own session, not to another
host's session nor to a disconnected one, Telnet always asks and never keeps, shortcut =
proposal / only one / palette / form, bar turned off), `hosts::tests::session_passwords_share_
secret_ids_and_are_inherited`, and `crates/app/tests/passwords_docker.rs` (real session:
`sudo -k; sudo true` with a wrong then the saved password, `code=0`, password neither on screen,
nor in the session log, nor in `hosts.toml`). The test container has no real `sudo`:
`docker/sudo/fake-sudo` imitates its prompt and runs the command without privileges; the
reference Docker image has a real one (`SUDO_ACCESS=true`), not run here.

## Plugins (27a) — 2026-12-19, to be reviewed

Code: `crates/plugin-api` (protocol), `crates/plugin` (sandbox, manifest, approvals, storage,
worker thread), `crates/app/src/plugins.rs` and `plugin_view.rs` (interface). Plugin authors'
guide: [plugins.md](plugins.md). Installing from GitHub, signatures and official plugins: see
the next section (27b).

Threats: a plugin that reads secrets, touches files or the network, freezes or fills the app,
or imitates a SSHRUST page to make the user type a password.

- **Sandbox**: a plugin is a WebAssembly module run by the `wasmi` interpreter. A module with
  **any import** is refused: it has no function to call outside itself (no file, network,
  clock, randomness, process). Also refused: a start function, several memories, a module over
  32 MB; SIMD and 64-bit memory are not compiled in.
- **Message machine**: SSHRUST sends an event, the plugin answers with a page *described* in
  JSON and requests. SSHRUST checks each request against the granted permissions, then runs it
  itself; a refused request is answered "refused" to the plugin and shown on its page.
- **Limits** (going past one stops the plugin, with the reason on its page): 64 MiB of memory,
  a fuel count of about 1 s of computing per event on a Raspberry Pi 5 (an endless loop is
  stopped in 0.77 s), 4 MiB per message, pages of 5,000 elements / 32 levels / 64 KiB per text,
  64 requests per answer, 32 chained events. Each plugin runs in its own thread: a busy plugin
  does not freeze the interface.
- **Permissions (0.1)**: `hosts.read` (id, name, address, port, user, folder, protocol: **never**
  a secret, a key path, an authentication method nor a fingerprint) and `storage` (1 MiB, its
  own JSON file in 0600). Nothing else exists in 0.1: no session, no keychain, no network.
- **Approval**: a new plugin does not run. The user allows it on the Plugins page, with one
  switch per permission and a red "unofficial, SSHRUST is not responsible" box. The approval is
  kept in `plugins.toml` (0600, next to `hosts.toml`) **with the SHA-256 of `plugin.wasm`**: a
  changed file stops the plugin until it is allowed again, and the file is re-read and its hash
  re-checked right before loading. A permission the user removed is not asked again; a new one
  asked by the plugin needs a new approval. A plugin can be disabled or forgotten.
- **Against imitation**: plugin sections sit under a "PLUGINS" label in the sidebar (2 per
  plugin at most); names of SSHRUST pages and words like Vault / Keychain / Password are
  reserved (case and accents ignored) for plugin names and section titles; each plugin page has
  a header drawn by SSHRUST, outside the plugin's area, that the plugin cannot hide: name,
  version, "Unofficial plugin", author, "SSHRUST is not responsible", link to its settings. The
  status bar says the plugin sees no secret. There is **no password field** in 0.1.
- **Limits**: a plugin can still draw a look-alike dialog *inside* its page (the header stays
  above it). The computing limit is counted in instructions: on a faster computer a plugin
  computes longer per event, up to about one second of the Pi's work. Memory used by `wasmi`
  itself to load a module is not counted in the 64 MiB (bounded by the 32 MB module limit).
  A plugin copied by hand is never official and nothing proves who wrote it.

Tests: `crates/plugin/tests/runtime.rs` (10 hand-written WAT modules: imports, start function,
endless loop and recursion, memory, bad answers, oversized pages), `tests/worker.rs` (requests
granted and refused, request loop), unit tests of the manifest (reserved names), approvals
(hash, permissions) and storage, `plugins::tests` in the app, and `tests/example.rs` (the real
example plugin built from Rust: page, hosts, storage kept across launches, everything refused
without permissions; `--ignored`, needs the `wasm32-unknown-unknown` target).

## Plugins from GitHub and official plugins (27b) — 2026-12-23, to be reviewed

Code: `crates/plugin/src/package.rs` (release, signatures, installation), `official.rs`
(official list), `crates/app/src/plugin_install.rs` (download), `plugins.rs` (checks,
updates). Threats: a forged or swapped package, a plugin taken over by someone else, an old
vulnerable version brought back, a community plugin passing as official.

- **Signed packages**: a release holds `<id>-<version>.wasm`, `<id>-<version>.toml` and a
  minisign `.minisig` for each. Every signature is checked (`minisign-verify`, no home-made
  crypto) and its trusted comment must name the file (`file:<name>`): a renamed file is
  refused. The manifest must have the release's id and version. Everything is downloaded **in
  memory**; nothing is written before the user allowed it on the confirmation card (key,
  permissions, origin). Installation writes a complete temporary folder, then renames it.
- **Author key kept (trust on first use)**: the manifest's `public_key` is kept in
  `plugins.toml` at the first installation; a release signed by another key is refused, like a
  changed host key. Changing it means uninstalling and reinstalling. A version that is not newer
  is refused (no silent downgrade); the previous version is kept for an explicit rollback. An id
  already installed from another repository, or copied by hand, is refused.
- **Official plugins**: a "plugins" key, distinct from the app's update key, signs the list
  `official.toml` (release of `hermash-git/sshrust-plugins`). A plugin is official only if its
  repository is listed **and** its package is signed by the "plugins" key (then the manifest's
  own key is ignored): taking over a listed repository is not enough to ship an "official"
  package. The id of an official plugin is reserved for its repository.
- **Catalog of official plugins** [0.4.1]: `catalog.toml`, in the same release, gives the name
  and description shown for each listed plugin. It is signed by the "plugins" key with its own
  file name in the trusted comment (a signature of `official.toml` does not pass for it), kept on
  disk 0600 and checked again when read. It is display only: it never makes a plugin official
  and installs nothing; "Install" goes through the usual confirmation and checks. Entries with
  a bad id, an empty or too long text (64 / 300 characters) or a control character are dropped.
  The list itself now ignores an unknown top-level field (entries stay strict), so it can grow
  without breaking released versions; signature and `serial` checks are unchanged.
- **Withdrawing a version**: the list can withdraw versions (`[[revoked]]`): they are no longer
  installed nor started. The list has a `serial`; an older list than the kept one is refused,
  so an old list cannot bring a withdrawn version back. The last valid list is kept on disk
  (0600, with its signature, checked again when read): pills stay right offline.
- **Updates**: checked at startup at most once a day (with the app's update setting) or on
  demand; installing an update goes through the same confirmation, and a **new** permission is
  asked again. An official plugin still runs in the sandbox with only the granted permissions.
- **Test override**: `SSHRUST_GITHUB_API` (the only way to use `http`) and
  `SSHRUST_PLUGINS_KEY`, honoured **only** together with `SSHRUST_GITHUB_API`; never against the
  real GitHub.
- **Limits**: the first installation trusts the key it finds (like the first connection to a
  host). If the "plugins" key leaks, every official plugin is exposed until the app embeds a new
  key; the withdrawal list limits the damage. GitHub allows 60 anonymous requests per hour (one
  per plugin per check). The "plugins" key is `53C54BDDA676E364` (minisign, Ed25519), created on
  the maintainer’s computer; its secret key never enters the repository. Not tested yet against the real GitHub, nor on Windows (renaming an open
  folder).

Tests: `crates/plugin/tests/package.rs` (forged signature, renamed file, other author key, not
newer, release/manifest mismatch, missing key, path outside the plugin folder, official list
signed / named / never going back, official release signed by the "plugins" key),
`plugins::tests` (install, update, rollback, uninstall; official, reserved, withdrawn, update
check), `tests/example.rs` (the plugin template built and run).

## Docker for plugins, host side (28a) — 2026-12-23, to be reviewed

Code: `crates/core/src/docker.rs` (HTTP over a `direct-streamlocal` channel), `crates/app/src/docker_link.rs`
(one connection per host), `plugin_docker.rs` (requests from plugins), the `docker` permission
in `crates/plugin`. Threats: a plugin reaching a server it was not given, a plugin making
prompts appear or reaching a secret, a plugin flooding the app.

- **Per host, never global**: the `docker` permission alone allows nothing; each host is ticked
  by hand in the plugin card, which says plainly that Docker access is root access. The plugin's
  thread checks the permission and the host before anything leaves it; revoking the permission
  forgets the hosts; a host cannot be ticked without the permission.
- **SSHRUST opens the connection**: same flow as a tab (host key confirmed or blocked, secret
  from the vault or a prompt, jump hosts). The plugin only sends a method, a path and a JSON body:
  never a command, an address or a secret. A new connection is only started while the plugin's
  page or window is shown; otherwise the request fails without any prompt.
- **Requests are checked**: method allowlist, path starting with `/`, printable ASCII, no `..`
  segment, 2,048 characters, body 1 MiB. Replies are bounded (512 KiB), streams grouped and
  capped (64 KiB per 250 ms, the rest counted as skipped), 16 requests and 4 streams per plugin.
  A reply for an older launch of the plugin is dropped.
- **Limits**: the socket path is `/var/run/docker.sock` (test override `SSHRUST_DOCKER_SOCKET`).
  A server with `AllowStreamLocalForwarding no`, or a user without access to the socket, gets an
  error for now (fallback on the `docker` command in 28c). Checked only against a fake daemon
  through the test OpenSSH, never against a real Docker.

Tests: `docker::tests` (request checks, every HTTP framing, multiplexed logs),
`crates/core/tests/docker_api.rs` and `crates/app/tests/docker_link.rs` (fake daemon through the
test sshd: call, chunked answer, followed logs with a split UTF-8 character, cancel, duplicate
id, missing socket), `worker::docker_requests_go_out_only_for_ticked_hosts`,
`approvals::docker_hosts_are_chosen_one_by_one_and_follow_the_permission`.

## Docker fallback and sudo (28c-1) — 2026-12-23, to be reviewed

- **Route chosen once per connection, before any request:** the socket (`direct-streamlocal`); if the server refuses it, `docker system dial-stdio` run over SSH (Docker 18.09+), which carries the **same API** on stdin/stdout, so the plugin requests are checked exactly as before; if the daemon refuses the user (`permission denied`), `sudo -n docker system dial-stdio` (works only without a password); if sudo wants a password, SSHRUST asks.
- **The plugin never chooses the route and never sees the password.** The question "Use sudo for Docker?" is a SSHRUST window (red box: root access, password for this connection only, Cancel = Docker without sudo); at most 3 passwords per connection; no answer within 5 minutes = no sudo. A saved password of the host (step 25) can be used with one click, only if it is known without a prompt (remembered or open keychain).
- **The password:** `Zeroizing`, written as the first line of `sudo -k -S -p '' docker system dial-stdio`, then the HTTP request. `-k`: sudo always reads the password, so it is never handed to Docker as request bytes (with a cached sudo timestamp, the line would otherwise reach the daemon). It is kept in memory **for the connection** (each request runs sudo again; one sudo authentication per request in the server logs) and forgotten with it; "Remember for this session" keeps it until the keychain locks, never on disk, never in the vault. `Debug` of the route and of the answer hides it. Same limit as for every password: russh copies the bytes into its own buffers (not wiped).
- **Errors** of `docker` and `sudo` are classified from their error output (first line, 300 characters at most, 4 KiB read): password needed, password refused, permission denied, no `dial-stdio`, other.
- **Test tools only** (never distributed): fake `docker` (`docker/docker/fake-docker`, `dial-stdio` to the fake daemon, "denied" mode) and fake `sudo` (`-n`, `-k`, `-S`, `-p`). Not verified: a real Docker, a real sudo (PAM, `requiretty`, `timestamp_type`).

## Docker compose and shell in a container (28c-2) — 2026-12-24, to be reviewed

- **`docker compose` (API 0.3) is a closed list:** `ls`, `up -d`, `down`, `restart`, `pull`. The plugin gives only the action, the project and its compose files; it never writes a command line. SSHRUST checks the project name (`[a-z0-9][a-z0-9_-]*`, 128 characters), the files (absolute paths, no control character, 8 at most), then **quotes every argument** (`'…'`, a `'` becoming `'\''`) and runs `docker compose …` on the host's Docker connection, through `sudo` exactly as the route of 28c-1 says (password on stdin, never in the command). A booby-trapped name such as `; rm -rf /` is refused before anything reaches the server (tested). Output: 512 KiB at most for each of stdout and stderr, 15 minutes at most; a failing command is not an error, its exit code and error output go back to the plugin.
- **"Shell in the container" (`docker_shell`, API 0.3):** the plugin only asks. SSHRUST checks the container name (`[A-Za-z0-9][A-Za-z0-9_.-]*`), refuses if the plugin's page is not shown or another window is open, then shows **its own confirmation** ("Open a shell in “web” on docker?", with the plugin's name). Only after "Open the shell" does it open a **normal terminal tab** through the usual connection path (host key, secret, jump hosts), whose PTY runs `docker exec -it '<container>' sh -c 'command -v bash … && exec bash || exec sh'` instead of the login shell. **The plugin does not see this terminal** (nothing typed or shown goes back to it). On a sudo route the command starts with plain `sudo`: sudo asks its password **in the terminal**, and the password bar of step 25 can type it; SSHRUST never types it for the plugin. A reconnection runs the command again. Cancelling the host's secret prompt forgets the pending tab, so a later connection does not become a container shell.
- **Test tools only:** the fake `docker` now also answers `compose ls/up/down/restart/pull` and `exec -it` (refused without a terminal, like the real one) and logs the arguments it received (`run/fakedocker-calls.log`), which proves that a path with a quote and spaces arrives as ONE argument. Not verified: a real Docker and a real `docker compose` plugin.

## Compose files edited by a plugin (33) — 2026-12-26, to be reviewed

Code: `crates/core/src/stack_file.rs` (read and write), `crates/app/src/stacks.rs` (which files are allowed), `docker_cli.rs` (`config`, `draft`, options). Threats: a plugin reaching another file of the server, a file lost or half written, a secret leaking.

- **New permission `docker.files`, off until you allow it**, on top of `docker` and only on the hosts ticked for Docker. It does not add much power (Docker access is already root access), but it says plainly that the plugin reads the `.env`, which often holds passwords: they are given to the plugin, which has no network of its own.
- **The plugin names a file, SSHRUST decides**: before each read or write SSHRUST runs `docker compose ls` itself and accepts only an absolute `.yml` / `.yaml` path listed for that project, or the `.env` next to one of them. Anything else is refused without touching the server's files. Projects removed by `down` stay allowed until the connection closes. Limit: whoever can create containers on the server can choose what `compose ls` lists (it comes from container labels), but only with these file names.
- **Paths of a tool in a container** (Dockhand, Portainer…): the path Docker lists may exist only inside that tool's container. SSHRUST then reads the container list itself, translates the allowed path through the mounts (no `..`, 8 containers at most, running ones first) and opens the file only if exactly one is found, otherwise it refuses. The rest of the path and the file name stay those of the listed file; the real path is shown on the page. Limit: whoever can create containers chooses the mounts, so can choose the folder (they already have root through Docker).
- **sudo for a folder reserved to root**: tried without a password first; if sudo wants one, SSHRUST asks in its own window (3 tries). The password is checked with a command that does nothing, wiped from memory at the end of the connection, never given to the plugin nor written. "Cancel" leaves the file closed. When a stack's files are only readable through sudo, its `docker compose` commands also run with sudo, so with root's registry logins, not yours.
- **Fixed commands**: the scripts are SSHRUST's own, arguments quoted, content on standard input. Only regular files, UTF-8, 60 KiB at most. Tried as the user first, then through Docker's sudo route (or `sudo -n`). The first line of the input must be a marker, so that a password sudo did not ask for never ends up in a file; the password is also removed from any output.
- **Never a silent overwrite**: a write carries the SHA-256 of the text that was read; if the file is different on the server, nothing is written and the plugin is told. The new text is first copied entirely to a temporary file and counted, the old one is kept aside, then the file is written in place (owner, mode and links kept). If that last step fails the old text is put back, or its place is given. A new `.env` is created with mode 600. Limit: a change made by someone else in the short time between the check and the write (one exchange with the server) is not seen.
- **Checking a draft** (`compose config -q`) gives the text on standard input and writes nothing; the output is only the errors, not the resolved file.
- **Display**: the Docker plugin hides the values of the `.env` until you ask, and never repeats a value in a message. Undo history and text stay in memory only, for 8 editors at most.

Tests: `stack_file` (in place, conflict, mode, refused files, sudo, password never in a file) and `docker_link::{a_stack_is_read_checked_saved_and_deployed_live, stacks_of_a_tool_in_a_container_are_opened_where_they_really_are}` through the test sshd with a fake `docker` and a fake `sudo`. Not verified: a real Docker, a real sudo, a real Dockhand.

## Images, volumes and networks in the Docker plugin (34) — 2026-12-26, to be reviewed

- **Followed POST** (`docker_stream` with `post`, API 0.5): same permission, same ticked hosts, same check of the path as every Docker request; no body. Cancelling closes the channel. It adds no power: a plugin could already send any POST, only with an answer limited to 512 KiB.
- **Browsing a volume starts a container on the server**, because Docker has no request to read a volume. It is made by the plugin through the usual requests, only after a click on "Browse": `busybox` or `alpine` already on the server (otherwise the download of `busybox` is offered, never started alone), volume mounted **read only**, no network, read-only root, every capability dropped except `DAC_READ_SEARCH` (read files of any owner), `no-new-privileges`, 32 processes. It is deleted when you close, change tab or host; if SSHRUST is cut, it stops and deletes itself after 10 minutes. Deleting it never deletes a volume.
- **Two fixed commands** run in it: list a folder, read the first 32 KiB of a regular file. The path is an argument of its own, never pasted in the command (tried with quotes, `$(…)` and spaces through a real busybox); links and pipes are not opened; names with a line break or control characters cannot be opened. The content of a file you open is given to the plugin.
- **Deletions**: always confirmed, never forced (Docker refuses what is still used), and impossible until the plugin has read which containers use what. Volumes are deleted one by one from the list shown, not by `prune`, whose rule changes between Docker versions. Limit: a volume whose stack was removed by `down` looks unused; the page says so.
- **Not shown**: values of an image's variables, password in the options of a network share. Build arguments written in the history of an image are shown, as `docker history` does.
- **Registries**: SSHRUST sends no credentials; the server contacts the registry itself, only when you check or download.

Tests: plugin (78) with recorded answers, `docker_link` for the followed POST (1 MB through the test sshd). Not verified: a real Docker, a real registry.

## Tailscale status and proposed hosts (29) — 2026-12-24, to be reviewed

- **SSHRUST runs the command, not the plugin:** `tailscale.read` makes SSHRUST run a fixed command, `tailscale status --json`, with no argument coming from the plugin, on THIS computer (Tailscale runs locally; nothing goes through a server). The program is the first `tailscale` found in `PATH`, then the usual Windows and macOS locations (`SSHRUST_TAILSCALE` overrides it for tests). 10 s at most, 8 MiB of output read at most, no console window on Windows.
- **Filtered data:** the plugin receives only the state, the MagicDNS suffix and, for each machine, id, name, MagicDNS name, Tailscale addresses (8 at most), OS, online, ACL tags and last seen; every text is cut to 256 characters with control characters removed (an escape sequence in a host name does not pass, tested). Node keys, the login URL (`AuthURL`), users and accounts are never given (tested on a sample answer).
- **Hosts are only added, after a SSHRUST window, every time:** `hosts.propose` gives a list; SSHRUST checks each entry (address = DNS name or IP only: `-oProxyCommand=…`, spaces, `;`, paths and escape sequences are refused, tested), sets aside addresses already in the host list (checked again when you confirm), and shows its own window listing names, addresses and tags, with the target folder. Nothing is written before "Add"; "Cancel" adds nothing. A plugin cannot delete or change a host, and its page must be shown with no other window open (a background plugin cannot make a window pop up).
- **New hosts are ordinary hosts:** folder named after the plugin, authentication and user inherited from that folder (else the local user), port 22, **no host key**: the first connection shows the usual confirmation. If you made a folder with the same name, its settings (jump host, user) apply to these hosts too: the window names the folder.
- **Badge:** a text of 24 characters at most next to the plugin's sections, coloured by SSHRUST; it is under the "PLUGINS" separator like the sections, so it cannot pass for a SSHRUST page.
- **Test tool only:** `docker/tailscale/fake-tailscale` (answers `status --json` from a file, "daemon down" and "stopped" modes). Not verified: a real Tailscale (none in the test container), Windows and macOS locations.

## Local terminal (30) — 2026-12-24, to be reviewed

- **No network, no secret:** a local tab runs a shell of THIS computer in a pseudo-terminal (`openpty` on Linux and macOS, ConPTY on Windows, through `alacritty_terminal`); it has no host, no host key, no saved password, no logon action, no button bar, no SFTP, no tunnel and no jump host. Saved passwords and logon secrets are never offered to it.
- **Which program:** the "Local shell" setting (program then arguments, split on spaces, no shell interpretation), else `$SHELL` as a login shell (`-l`) or `/bin/sh` on Linux, the user's login shell on macOS, PowerShell then `cmd.exe` on Windows. It runs with your rights, in your home folder, with `TERM=xterm-256color`; SSHRUST adds no other privilege.
- **Plugins cannot reach it:** no plugin request opens, reads or types into a local tab.
- **Shared typing:** a local tab in a pane receives shared typing like any other session (red banner and frames as usual).
- **Log:** only with "Log every session", in the usual log folder (`local-<shell>_…`, 0600); a shell can show sensitive data like any session.
- **End:** closing the tab sends SIGHUP to the shell (Unix) and waits for it in another thread; `exit` shows "Session ended" with "Restart", never an automatic restart.
- Not verified: Windows (ConPTY) and macOS were only compiled, not run.

## Unique identifiers (37) — 2026-12-26, to be reviewed

- **Flaw fixed** (present up to 0.4.1): a new host took "highest identifier + 1", so it could get
  the identifier of the last deleted host. It then inherited its tick in a plugin's Docker access
  (root on the host), and its password if the host had been deleted while the keychain was locked.
- New hosts, snippets, actions and passwords get a random identifier between 2^32 and 2^53
  (`rand`, thread generator). Identifiers are not secrets; randomness only avoids collisions,
  including between two machines. Existing small identifiers are kept.
- Deleting a host removes it from the Docker access of every plugin (those plugins restart),
  closes its Docker connection, and forgets its secrets in memory and in the keychain. Keychain
  locked: the identifier waits in `settings.toml` (`secrets_to_forget`) and the secret is
  forgotten at the next unlock, unless the host is back in the list.
- Limit: a tick inherited **before** this version cannot be told from a chosen one. Check the hosts
  ticked in the Docker plugin's card once.

## Folders and inherited settings (22) — 2026-12-15

Code: `crates/core/src/hosts.rs` (`Folder`, `HostStore::resolve`, `first_jump_error`).

- **No secret in a folder**: a folder holds a user name, an authentication *method* (password,
  key path or agent), a jump host, colours, buttons, highlighting and the log switch. Passwords
  and passphrases stay in the keychain or are asked for, as before.
- **An inherited jump host is checked like any other**: the host key of each hop is verified
  (confirmation, blocked if it changed). A folder jump that would make a loop, or a host that
  would jump through itself, is refused when the folder is saved; a host can never inherit
  itself as its jump.
- **Logging only adds**: a host is logged if the global switch, the host or one of its folders
  says so. A host cannot turn off a log asked for by its folder (no hidden way to escape it).
- **Old files open without loss**: a `hosts.toml` without folders opens unchanged; the old
  import group `~/.ssh/config` becomes the folder `SSH config` (a `/` in a group name would
  otherwise create a `~/.ssh` sub-folder).

Tests: `hosts::tests` (normalised paths, old file saved without loss, inheritance with the
host's own value winning, jump loops refused, snippet deletion cleaning folder bars) and
`home::tests` (folder settings saved, loop refused from the interface).

## Secrets (current state)

- Typed in a masked modal; the secret goes into a `SecretSlot` (single-use slot emptied when
  the session task reads it). The identity of the iced subscription relies on the slot's
  pointer: **no secret ever enters a hash**.
- "Remember for this session": `Zeroizing<String>` in memory, forgotten if a session to this
  host fails, wiped on close.
- Private key loaded **before** any connection (wrong passphrase = immediate failure, with no
  traffic); passphrase requested only if the key is encrypted.

### Known limits (copies that are not wiped)

- russh copies the password into an internal `String` and reads the key file into an internal
  `String`: not wiped.
- Text typed in the masked field goes through iced `String`s (messages, widget state): not
  wiped.
- These copies live in the process memory; they are never written to disk or logged.

## Tests

- Tunnels: validation (IP address, ports, name), exposure, TOML format; Docker
  (`tunnel_docker.rs`): traffic both ways through -L (sshd banner), server traffic coming back
  through -R (port assigned by the server), local port already in use; application task
  (`task_starts_reports_and_stops_a_tunnel`).
- `links.rs` / `engine.rs`: allowed and refused schemes (including `file://` in OSC 8),
  trailing punctuation removed, wrapped addresses, OSC 8 links; Docker:
  `links_sent_by_the_server_are_found`.
- `crates/vault` (10): round trip, persisted removal, wrong password, unreadable file in
  0600, tampering detected (header and content), master password change, refusal to overwrite
  a keychain, `Debug` without secrets, master password rules.
- `locking.rs`: write queue (never two at once, replays the latest state), exact inactivity
  delay (and a clock going backwards), bounded check interval.
- `known_hosts.rs` (10): known / unknown / other types, changed key in the read-only file,
  "changed" wins over "known" unless approved in SSHRUST's file (which is authoritative),
  hashed names, writes limited to SSHRUST's file, missing files, unreadable entry = error,
  `ssh-keygen -R` command, replacement (other hosts kept, `.old` backup, read-only files never
  modified, replaced key accepted despite the old one in OpenSSH's file).
- `app.rs`: replacement confirmation (exact name, case included, never empty).
- `form.rs`: explicit trust required, changed key cannot be accepted, migration.
- Docker (`crates/core/tests/docker.rs`): `known_hosts_flow_unknown_then_known`,
  `known_hosts_changed_key_blocks`, wrong fixed fingerprint,
  `agent_authentication_with_real_ssh_agent` (real `ssh-agent`: empty, then `ssh-add`,
  successful connection, missing socket).

```bash
cargo test --workspace
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```
