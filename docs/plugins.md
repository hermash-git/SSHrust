**English** · [Français](plugins.fr.md)

# Writing a plugin (API 0.5, unstable)

> The plugin API is **unstable** during v0.4 and v0.5: it can change from one version to the
> next. A plugin built for one API version is refused, with a message, by a SSHRUST that does
> not speak it.

A plugin is a **WebAssembly module without any import**: it cannot open a file, the network, a
clock or anything else on its own. It is a message machine: SSHRUST sends it an **event**, it
answers with the **page** to show (described, never drawn by the plugin) and **requests** that
SSHRUST checks against the permissions you granted, then runs itself.

## Folder of a plugin

One folder per plugin, named after its `id`, in the plugin folder shown on the Plugins page
(Linux: `~/.local/share/sshrust/plugins/`):

```
plugins/
  hello/
    plugin.toml   manifest
    plugin.wasm   module (32 MB at most)
```

## Manifest (`plugin.toml`)

```toml
id = "hello"                 # 3 to 40 characters: a-z, 0-9, -  (= folder name)
name = "Hello"               # 1 to 32 characters, not a SSHRUST name
version = "0.1.0"            # x.y.z
api = "0.1"                  # plugin API version
author = "Me"
description = { fr = "…", en = "…" }
permissions = ["hosts.read", "storage"]
public_key = "RWQ…"          # your minisign public key (required to install from GitHub)

[[section]]                  # 2 at most, shown under "Plugins" in the sidebar
id = "main"
title = { fr = "Bonjour", en = "Hello" }   # French required, English optional
display = "page"             # "page" (whole screen, default) or "popup" (window over the page)
```

`display` is only a default: the user chooses Page or Window for each section on the Plugins
page.

Names reserved for SSHRUST (case and accents ignored), refused as plugin name or section title:
SSHRUST, Terminal, Hosts / Hôtes, SFTP, Tunnels, Snippets, Keychain / Trousseau, Settings /
Réglages, Vault / Coffre, Security / Sécurité, Updates / Mises à jour, Plugins, Password(s) /
Mot(s) de passe. An unknown field is refused.

## Permissions

| Name | Gives |
|---|---|
| `hosts.read` | The host list: id, name, address, port, user, folder, protocol. **Never** a secret, a key path or an authentication method. |
| `storage` | Its own key → text storage, 1 MiB at most, kept between launches. |
| `tailscale.read` (0.4) | The Tailscale status of **this computer**, read by SSHRUST itself (see below): names, MagicDNS, addresses, OS, online, tags, last seen, state. Never a key, a login URL or an account. |
| `hosts.propose` (0.4) | Propose hosts to add. SSHRUST asks you **every time** and only adds them, in the plugin's folder: it never deletes or changes a host. |
| `docker.files` (0.5) | With `docker`, on the same ticked hosts: read and change the compose files and the `.env` of the compose projects Docker lists, nothing else. SSHRUST does the reading and writing. |
| `docker` (0.2) | The Docker Engine API of the hosts **you tick one by one** in the plugin card, through SSHRUST's own SSH connection. Docker access is root access on those hosts. |

You choose them when allowing the plugin and can remove one at any time; a plugin that asks for a
new one needs a new approval. The approval is tied to the SHA-256 of `plugin.wasm`: a changed file
does not run until you allow it again.

## Module exports

| Export | Signature | Role |
|---|---|---|
| `memory` | memory | the plugin's linear memory |
| `sshrust_api` | `() -> i32` | protocol version: `1` |
| `sshrust_alloc` | `(len: i32) -> i32` | reserves `len` bytes for the next event, returns their address |
| `sshrust_handle` | `(ptr: i32, len: i32) -> i64` | handles the JSON event written at `ptr`; returns the address of the JSON response in the high 32 bits and its length in the low 32 bits |

Refused at load: any import, a start function, several memories, SIMD, 64-bit memory.

## Messages (JSON)

Events (`type`): `init` (`api`, `lang` = `fr` or `en`, `granted`, `docker_hosts` in 0.2), `open` (`section`), `ui`
(`kind`: `click`, `input`, `submit`, `toggle`, `select`, `row`), `hosts`, `stored`, `refused`
(`request`, `reason`), and in 0.2 `docker_reply` (`id`, `status`, `body`), `docker_data`
(`id`, `data`), `docker_end` (`id`, `error` or nothing).

Response: `{"view": …, "requests": […]}`, both optional. Requests (`type`): `hosts`,
`storage_get` (`key`), `storage_set` (`key`, `value` or `null` to delete), and in 0.2 `docker` (`id`, `host`,
`method`, `path`, `body`), `docker_stream` (`id`, `host`, `path`, `post`), `docker_cancel` (`id`).
Their answers come back as events (`hosts`, `stored`, `docker_*`, or `refused`).

Page elements (`type`): `column`, `row`, `card` (`children`), `text` (`text`, `style`: `title`,
`body`, `muted`, `mono`, `success`, `warning`, `error`), `button` (`id`, `label`, `style`:
`primary`, `secondary`, `danger`, `enabled`), `input` (`id`, `value`, `placeholder`), `toggle`,
`select`, `table` (`id`, `columns`, `rows` with `id` and `cells`), `log` (`lines`), `badge`
(`text`, `tone`), `divider`, `space`. There is **no password field** in 0.1. What you type in an
`input` stays shown until the plugin changes the field's value.

## Docker (API 0.2)

`init` gives `docker_hosts`, the ids of the hosts where you ticked Docker. A request names one
of them; any other host is refused. SSHRUST opens **one SSH connection per host** for Docker
(the usual connection flow: host key, secret, jump hosts), separate from the terminal tabs, and
reaches `/var/run/docker.sock` through a `direct-streamlocal` channel: nothing is installed on
the server and the plugin never sees a secret. The connection is opened **only while the
plugin's page or window is shown** (a background plugin never makes a prompt pop up); it closes
after 10 minutes without a request.

- `docker`: `method` among `GET POST PUT DELETE HEAD`, `path` starting with `/` (for example
  `/containers/json?all=1`), `body` JSON, 1 MiB at most. Answer: `docker_reply` with the HTTP
  status and the body (512 KiB at most), or `docker_end` with an error.
- `docker_stream`: a GET that keeps sending (logs with `follow=1`, `stats`). Its data arrives
  in `docker_data` events, grouped (at most every 250 ms, 64 KiB each; beyond, a line says how
  many bytes were skipped), then one `docker_end`. Logs are de-multiplexed (stdout and stderr
  together). `docker_cancel` stops it. With `post: true` (API 0.5) it is a POST without a body
  whose answer tells the progress: `/images/create` for an image, however big; cancelling it
  makes Docker stop the download.
- At most 16 requests and 4 streams at once per plugin; an `id` already running is refused.

### API 0.3: compose and shell in a container

- `docker_compose`: `action` among `ls`, `up` (`up -d`), `down`, `restart`, `pull`;
  `project` (`[a-z0-9][a-z0-9_-]*`) and `files` (absolute paths, 8 at most) for every
  action but `ls`, which takes neither. SSHRUST quotes the arguments and uses sudo if the host
  needs it. Answer: `docker_output` (`status`, `stdout`, `stderr`, `truncated`; 512 KiB
  at most each; compose writes its progress on `stderr`), or `docker_end` with an error
  (invalid project, connection…). `ls` gives the JSON of `docker compose ls --all --format
  json` (`Name`, `Status`, `ConfigFiles` separated by commas).
- `docker_shell`: `host` and `container` (id or name). SSHRUST asks the user, then opens a
  terminal tab running `docker exec -it` (bash, else sh). Nothing comes back to the plugin; a
  refusal (invalid name, page not shown, another window open) arrives as `refused`.
- A plugin written for 0.2 keeps working; declare `api = "0.3"` to use these requests.

A complete example is the official Docker plugin, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker) (lists, actions, followed logs, statistics, compose, shell).

## API 0.4: Tailscale, proposed hosts, badge

- `tailscale_status` (`id`, permission `tailscale.read`): SSHRUST runs the fixed command
  `tailscale status --json` on this computer (found in `PATH`, then
  `C:\Program Files\Tailscale\tailscale.exe` and
  `/Applications/Tailscale.app/Contents/MacOS/Tailscale`), 10 s at most, and answers
  `tailscale_status` with `status` (`state`, `magic_dns_suffix`, `self_id`, `machines`:
  `id`, `name`, `dns_name` without the final dot, `ips`, `os`, `online`, `tags`,
  `last_seen`) or `error`: `not_installed`, `timeout`, `failed: <first line of the
  error>` (for example the daemon is not running), `invalid`. One read at a time per plugin.
- `propose_hosts` (`hosts`: `key`, `name`, `address`, `port` = 22 by default, `tags`;
  permission `hosts.propose`, page shown, no other window open): SSHRUST drops invalid entries
  (address = DNS name or IP only, name without control characters, 64 characters), keeps tags as
  `[A-Za-z0-9_-]` (a `tag:` prefix is removed), sets aside addresses already in your hosts,
  and shows its own window "<plugin> proposes N hosts". Added hosts go into the folder named
  after the plugin, user inherited from that folder (else the local user), no host key: it is
  confirmed at the first connection. Answer: `hosts_added` (`added` and `existing` keys,
  `cancelled`). 200 hosts at most per proposal.
- `badge` in any response (`text` 24 characters at most, `tone`): a small text next to the
  plugin's sections in the sidebar, in the theme colour of the tone. An empty text removes it;
  no `badge` leaves it unchanged.
- A plugin written for 0.1 to 0.3 keeps working; declare `api = "0.4"` to use these.

Complete example: the official Tailscale plugin in `plugins/tailscale/`.

## API 0.5: richer pages, timer

New page elements. SSHRUST draws them with its own colours and icons; a plugin still gives no
colour, font or image.

- `grid` (`id`, `columns` with `title` and `width` = share of the width from 1 to 100, `rows`
  with `id`, `cells`, `selected`, `checked`, and `check_all`): a table whose cells are elements.
  A click outside a button gives `row`; a tick box gives `check` (`id`, `row`, `value`), with an
  empty `row` for the box of the header. A cell is cut at its column.
- `tabs` (`id`, `items` with `id`, `label`, `icon`, `count`, and `selected`): event `select`.
- `search` (`id`, `value`, `placeholder`): events of `input`. Do not copy what is typed into
  `value`: SSHRUST keeps the typed text as long as `value` does not change, and a late answer
  could otherwise drop letters.
- `action` (`id`, `icon`, `label`, `style`, `compact`, `enabled`): a button with an icon, event
  `click`; `compact` = icon only, the label becomes the tooltip.
- `status` (`text`, `tone`), `meter` (`value` 0 to 100, `tone`), `sparkline` (`values`, 120 at
  most, `max`, `tone`), `icon` (`icon`, `tone`).
- Layout: `wrap` (goes to the next line), `lines` (stacked without space), `bar` (`start`, `end`),
  `notice` (`tone`, `children`).
- Text styles `strong`, `caption`, `mono_caption`; button style `ghost`; tones `info`, `accent`.
- Icons (closed list):
  `play`, `stop`, `restart`, `pause`, `terminal`, `log`, `trash`, `search`, `check`, `close`,
  `plus`, `refresh`, `upload`, `download`, `container`, `layers`, `disk`, `network`,
  `folder`, `dashboard`, `activity`, `warning`, `copy`, `key`, `back`, `more`,
  `chevron_down`, `chevron_right`.

### Text editor and compose files

- `split` (`main`, `side`): two parts side by side, one above the other when narrow.
- `editor` (`id`, `value`, `revision`, `line`, `language`: `plain`, `yaml`, `env`, `marks` with
  `line` from 1 and `tone`): a text editor with line numbers, colours and undo, 60 KiB at most.
  SSHRUST owns the text: `value` is taken when the editor appears and when `revision` changes
  (loading, correction), with the cursor on `line`. Each change gives `input` with the whole text,
  Ctrl+S gives `submit`. Computing is counted per event: keep what you do on each key light.
- `stack_read` (`id`, `host`, `project`, `file`; permission `docker.files`) → `stack_file` (`id`, `file`,
  `content` and `version`, both absent if the file does not exist), or `docker_end` with an error.
  A tool running in a container (Dockhand, Portainer…) gives Docker paths of ITS container: SSHRUST
  finds the real file behind the mounts, and `place` (`path`, `container`) says where. Keep using the
  path Docker gave in your requests.
- `stack_write` (`id`, `host`, `project`, `file`, `content`, `version` as read, absent = the file must
  not exist yet) → `stack_saved` (`id`, `file`, `version`), `stack_conflict` (`id`, `file`: the file
  changed on the server, nothing was written) or `docker_end`.
- `file` must be an absolute `.yml` or `.yaml` path that `docker compose ls` gives for that project,
  or the `.env` next to one of them. A project removed by `down` keeps its files until the
  connection closes.
- `docker_compose` also takes `config` (check only), `options` for `up` (`pull_always`, `build`,
  `force_recreate`, `remove_orphans`), `draft` (`file`, `content`) for `config`: checks the text of the
  editor in place of that file without writing it, and `live`: the output arrives in `docker_data`
  while the command runs, then `docker_output` gives the exit code with empty outputs.

Request `timer` (`id`, `seconds` from 1 to 3600, no permission): one `timer` event (`id`), once,
and only while a page of the plugin is shown and SSHRUST is unlocked; a timer that ends while the
page is hidden waits for its return. The same `id` replaces the previous one, 8 at most. Ask for
the next one after your answers have arrived, never before, and stop when a request fails: a
request on a lost connection makes SSHRUST connect again.

A plugin written for 0.1 to 0.4 keeps working; declare `api = "0.5"` to use these. Complete
example: the Docker plugin, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker) (`src/containers.rs` for the list, `src/stacks.rs` for the editor).

## Limits

| | |
|---|---|
| Memory | 64 MiB |
| Computing per event | about 1 s on a Raspberry Pi 5 (counted in instructions) |
| Message | 4 MiB |
| Page | 5,000 elements, 32 levels, 64 KiB per text |
| Requests | 64 per response, 32 chained events at most |

Going past a limit, crashing or answering invalid JSON **stops** the plugin, with the reason
shown on its page and a "Restart" button.

## In Rust

`crates/plugin-sdk` writes the exports for you. It lives in the SSHRUST repository and is used
as a git dependency **with the tag of the SSHRUST version you target** (the SDK and the API
change together):

```toml
sshrust-plugin-sdk = { git = "https://github.com/hermash-git/SSHrust", tag = "v0.4.0" }
```

`Event` is `#[non_exhaustive]`: keep a `_ => {}` branch in your `match`, so a new API version
with new events does not break your build.

```rust
use sshrust_plugin_sdk::Plugin;
use sshrust_plugin_sdk::api::{Event, Response};

#[derive(Default)]
struct Hello;

impl Plugin for Hello {
    fn handle(&mut self, event: Event) -> Response {
        Response::default()
    }
}

sshrust_plugin_sdk::plugin!(Hello);
```

`Cargo.toml`: `crate-type = ["cdylib"]`; build with
`cargo build --release --target wasm32-unknown-unknown`. A complete example (counter kept in the
storage, host list, note, French and English) is in
[`examples/plugin-hello`](../examples/plugin-hello).

## Start from the template

[`templates/plugin`](../templates/plugin) is the content of the template repository
`sshrust-plugin-template`: a minimal plugin (counter kept in the storage), its manifest and a
GitHub workflow that tests, builds, names, signs and publishes it. Its README gives the steps.

## Publishing on GitHub

Each plugin lives in **its own repository** and is updated by its releases, without waiting for a
SSHRUST version. Users install it with `owner/repository` on the Plugins page. The **latest
release** must hold, for the tag `vX.Y.Z`:

| File | Content |
|---|---|
| `<id>-X.Y.Z.wasm` | the module |
| `<id>-X.Y.Z.toml` | the manifest, with the same `id` and `version` |
| `.minisig` of each | minisign signature whose trusted comment contains `file:<file name>` (minisign's default comment does) |

SSHRUST downloads everything in memory, checks every signature against the manifest's
`public_key`, and writes nothing before the user allowed it. It **keeps that key** at the first
installation: a later release signed by another key is refused (like a changed host key). To
change your key, users must uninstall and reinstall. A version that is not newer than the
installed one is refused; the previous version is kept for "Go back to version …".

Generate the key with minisign: `minisign -G -W -E` (`-W`: no password, for the CI secret;
`-E`: classic Ed25519 key, the only kind SSHRUST reads; recent minisign versions need it). Put the **public** key
in `public_key` and the content of the **secret** key in the repository secret
`MINISIGN_SECRET_KEY`. Never commit the secret key.

## Official plugins

A plugin is **official** only if its repository is in the official list `official.toml`
(release of `hermash-git/sshrust-plugins`, signed by the SSHRUST "plugins" key, distinct from
the app key) **and** its release is signed by that same "plugins" key. Then:

- the user sees a green "Official plugin" pill instead of the orange "Unofficial plugin" one;
- the `id` of an official plugin is reserved: the same id from another repository is refused;
- the list can withdraw a version (`[[revoked]]`): it is no longer installed nor started.

The list has a number (`serial`): an older list than the one already kept is refused, so an old
list cannot bring back a withdrawn version. An official plugin still runs in the sandbox with only
the permissions the user granted.

The same release holds `catalog.toml` (signed by the same key, its signature names the file):
the name and description, in French and English, of each listed plugin. The Plugins page shows
them under "Official plugins", where each one installs in one click (the usual confirmation card
opens). A missing or invalid catalog only hides the descriptions; it never makes a plugin
official. To appear there, a new official plugin needs a `[[plugin]]` in `official.toml` and an
entry in `catalog.toml` (`id`, `name = { fr, en }`, `description = { fr, en }`, at most 64 and
300 characters).

## Updates

SSHRUST checks the official list and the latest release of each plugin installed from GitHub at
startup (at most once a day, with the app's update setting) or with "Check now". An update shows
on the plugin's card and as "N ↑" on the Plugins entry; "Update" shows the same confirmation as
an installation and asks again for any **new** permission.
