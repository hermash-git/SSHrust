**English** · [Français](plugins.fr.md)

# Writing a plugin (API 0.1, unstable)

> The plugin API is **unstable** during the whole v0.4: it can change from one version to the
> next. Installing from GitHub, signatures and official plugins arrive in step 27b.

A plugin is a **WebAssembly module without any import**: it cannot open a file, the network, a
clock or anything else on its own. It is a message machine: SSHRUST sends it an **event**, it
answers with the **page** to show (described, never drawn by the plugin) and **requests** that
SSHRUST checks against the permissions you granted, then runs itself.

## Folder of a plugin

One folder per plugin, named after its `id`, in the plugin folder shown in Settings › Plugins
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

[[section]]                  # 2 at most, shown under "Plugins" in the sidebar
id = "main"
title = { fr = "Bonjour", en = "Hello" }   # French required, English optional
```

Names reserved for SSHRUST (case and accents ignored), refused as plugin name or section title:
SSHRUST, Terminal, Hosts / Hôtes, SFTP, Tunnels, Snippets, Keychain / Trousseau, Settings /
Réglages, Vault / Coffre, Security / Sécurité, Updates / Mises à jour, Plugins, Password(s) /
Mot(s) de passe. An unknown field is refused.

## Permissions (0.1)

| Name | Gives |
|---|---|
| `hosts.read` | The host list: id, name, address, port, user, folder, protocol. **Never** a secret, a key path or an authentication method. |
| `storage` | Its own key → text storage, 1 MiB at most, kept between launches. |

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

Events (`type`): `init` (`api`, `lang` = `fr` or `en`, `granted`), `open` (`section`), `ui`
(`kind`: `click`, `input`, `submit`, `toggle`, `select`, `row`), `hosts`, `stored`, `refused`
(`request`, `reason`).

Response: `{"view": …, "requests": […]}`, both optional. Requests (`type`): `hosts`,
`storage_get` (`key`), `storage_set` (`key`, `value` or `null` to delete). Their answers come
back as events (`hosts`, `stored`, or `refused`).

Page elements (`type`): `column`, `row`, `card` (`children`), `text` (`text`, `style`: `title`,
`body`, `muted`, `mono`, `success`, `warning`, `error`), `button` (`id`, `label`, `style`:
`primary`, `secondary`, `danger`, `enabled`), `input` (`id`, `value`, `placeholder`), `toggle`,
`select`, `table` (`id`, `columns`, `rows` with `id` and `cells`), `log` (`lines`), `badge`
(`text`, `tone`), `divider`, `space`. There is **no password field** in 0.1. What you type in an
`input` stays shown until the plugin changes the field's value.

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

`crates/plugin-sdk` (temporary: it moves to its own repository in step 27b) writes the exports
for you:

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
