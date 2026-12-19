[English](plugins.md) · **Français**

# Écrire un plugin (API 0.1, instable)

> L'API des plugins est **instable** pendant toute la v0.4 : elle peut changer d'une version à
> l'autre. L'installation depuis GitHub, les signatures et les plugins officiels arrivent à
> l'étape 27b.

Un plugin est un **module WebAssembly sans aucun import** : il ne peut ouvrir seul ni fichier, ni
réseau, ni horloge, ni rien d'autre. C'est une machine à messages : SSHRUST lui envoie un
**événement**, il répond par la **page** à afficher (décrite, jamais dessinée par le plugin) et des
**demandes** que SSHRUST vérifie contre les permissions que vous avez accordées, puis exécute
lui-même.

## Dossier d'un plugin

Un dossier par plugin, au nom de son `id`, dans le dossier des plugins indiqué dans Réglages ›
Plugins (Linux : `~/.local/share/sshrust/plugins/`) :

```
plugins/
  hello/
    plugin.toml   manifeste
    plugin.wasm   module (32 Mo au plus)
```

## Manifeste (`plugin.toml`)

```toml
id = "hello"                 # 3 à 40 caractères : a-z, 0-9, -  (= nom du dossier)
name = "Hello"               # 1 à 32 caractères, pas un nom de SSHRUST
version = "0.1.0"            # x.y.z
api = "0.1"                  # version de l'API des plugins
author = "Moi"
description = { fr = "…", en = "…" }
permissions = ["hosts.read", "storage"]

[[section]]                  # 2 au plus, sous « Plugins » dans la barre latérale
id = "main"
title = { fr = "Bonjour", en = "Hello" }   # français obligatoire, anglais facultatif
```

Noms réservés à SSHRUST (casse et accents ignorés), refusés comme nom de plugin ou titre de
section : SSHRUST, Terminal, Hôtes / Hosts, SFTP, Tunnels, Snippets, Trousseau / Keychain,
Réglages / Settings, Coffre / Vault, Sécurité / Security, Mises à jour / Updates, Plugins, Mot(s)
de passe / Password(s). Un champ inconnu est refusé.

## Permissions (0.1)

| Nom | Donne |
|---|---|
| `hosts.read` | La liste des hôtes : identifiant, nom, adresse, port, utilisateur, dossier, protocole. **Jamais** un secret, un chemin de clé ni une méthode d'authentification. |
| `storage` | Son propre stockage clé → texte, 1 Mio au plus, gardé entre deux lancements. |

Vous les choisissez en autorisant le plugin et pouvez en retirer une à tout moment ; un plugin qui
en demande une nouvelle doit être autorisé à nouveau. L'autorisation est liée au SHA-256 de
`plugin.wasm` : un fichier modifié ne tourne plus tant que vous ne l'autorisez pas à nouveau.

## Exports du module

| Export | Signature | Rôle |
|---|---|---|
| `memory` | mémoire | mémoire linéaire du plugin |
| `sshrust_api` | `() -> i32` | version du protocole : `1` |
| `sshrust_alloc` | `(len: i32) -> i32` | réserve `len` octets pour le prochain événement, renvoie leur adresse |
| `sshrust_handle` | `(ptr: i32, len: i32) -> i64` | traite l'événement JSON écrit à `ptr` ; renvoie l'adresse de la réponse JSON dans les 32 bits de poids fort et sa longueur dans ceux de poids faible |

Refusés au chargement : tout import, une fonction de démarrage, plusieurs mémoires, SIMD, mémoire
64 bits.

## Messages (JSON)

Événements (`type`) : `init` (`api`, `lang` = `fr` ou `en`, `granted`), `open` (`section`), `ui`
(`kind` : `click`, `input`, `submit`, `toggle`, `select`, `row`), `hosts`, `stored`, `refused`
(`request`, `reason`).

Réponse : `{"view": …, "requests": […]}`, les deux facultatifs. Demandes (`type`) : `hosts`,
`storage_get` (`key`), `storage_set` (`key`, `value` ou `null` pour effacer). Leurs réponses
reviennent en événements (`hosts`, `stored`, ou `refused`).

Éléments de page (`type`) : `column`, `row`, `card` (`children`), `text` (`text`, `style` :
`title`, `body`, `muted`, `mono`, `success`, `warning`, `error`), `button` (`id`, `label`,
`style` : `primary`, `secondary`, `danger`, `enabled`), `input` (`id`, `value`, `placeholder`),
`toggle`, `select`, `table` (`id`, `columns`, `rows` avec `id` et `cells`), `log` (`lines`),
`badge` (`text`, `tone`), `divider`, `space`. Il n'y a **pas de champ de mot de passe** en 0.1.
Ce que vous tapez dans un `input` reste affiché tant que le plugin ne change pas la valeur du
champ.

## Limites

| | |
|---|---|
| Mémoire | 64 Mio |
| Calcul par événement | environ 1 s sur un Raspberry Pi 5 (compté en instructions) |
| Message | 4 Mio |
| Page | 5 000 éléments, 32 niveaux, 64 Kio par texte |
| Demandes | 64 par réponse, 32 événements enchaînés au plus |

Dépasser une limite, planter ou répondre un JSON invalide **arrête** le plugin, avec la raison
affichée sur sa page et un bouton « Redémarrer ».

## En Rust

`crates/plugin-sdk` (provisoire : il passe dans son propre dépôt à l'étape 27b) écrit les exports
à votre place :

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

`Cargo.toml` : `crate-type = ["cdylib"]` ; compiler avec
`cargo build --release --target wasm32-unknown-unknown`. Un exemple complet (compteur gardé dans
le stockage, liste des hôtes, note, en français et en anglais) est dans
[`examples/plugin-hello`](../examples/plugin-hello).
