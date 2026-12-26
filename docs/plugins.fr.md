[English](plugins.md) · **Français**

# Écrire un plugin (API 0.5, instable)

> L'API des plugins est **instable** pendant la v0.4 et la v0.5 : elle peut changer d'une version à
> l'autre. Un plugin écrit pour une version de l'API est refusé, avec un message, par un SSHRUST
> qui ne la parle pas.

Un plugin est un **module WebAssembly sans aucun import** : il ne peut ouvrir seul ni fichier, ni
réseau, ni horloge, ni rien d'autre. C'est une machine à messages : SSHRUST lui envoie un
**événement**, il répond par la **page** à afficher (décrite, jamais dessinée par le plugin) et des
**demandes** que SSHRUST vérifie contre les permissions que vous avez accordées, puis exécute
lui-même.

## Dossier d'un plugin

Un dossier par plugin, au nom de son `id`, dans le dossier des plugins indiqué sur la page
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
public_key = "RWQ…"          # votre clé publique minisign (obligatoire pour installer depuis GitHub)

[[section]]                  # 2 au plus, sous « Plugins » dans la barre latérale
id = "main"
title = { fr = "Bonjour", en = "Hello" }   # français obligatoire, anglais facultatif
display = "page"             # "page" (tout l'écran, par défaut) ou "popup" (fenêtre au-dessus de la page)
```

`display` n'est qu'une valeur par défaut : l'utilisateur choisit Page ou Fenêtre pour chaque
section sur la page Plugins.

Noms réservés à SSHRUST (casse et accents ignorés), refusés comme nom de plugin ou titre de
section : SSHRUST, Terminal, Hôtes / Hosts, SFTP, Tunnels, Snippets, Trousseau / Keychain,
Réglages / Settings, Coffre / Vault, Sécurité / Security, Mises à jour / Updates, Plugins, Mot(s)
de passe / Password(s). Un champ inconnu est refusé.

## Permissions

| Nom | Donne |
|---|---|
| `hosts.read` | La liste des hôtes : identifiant, nom, adresse, port, utilisateur, dossier, protocole. **Jamais** un secret, un chemin de clé ni une méthode d'authentification. |
| `storage` | Son propre stockage clé → texte, 1 Mio au plus, gardé entre deux lancements. |
| `tailscale.read` (0.4) | L’état Tailscale de **cet ordinateur**, lu par SSHRUST lui-même (voir plus bas) : noms, MagicDNS, adresses, OS, en ligne, tags, dernière connexion, état. Jamais de clé, d’adresse de connexion ni de compte. |
| `hosts.propose` (0.4) | Proposer des hôtes à ajouter. SSHRUST vous demande **à chaque fois** et se contente de les ajouter, dans le dossier du plugin : il ne supprime ni ne modifie jamais un hôte. |
| `docker.files` (0.5) | Avec `docker`, sur les mêmes hôtes cochés : lire et modifier les fichiers compose et le `.env` des projets compose que Docker donne, rien d’autre. C’est SSHRUST qui lit et écrit. |
| `docker` (0.2) | L’API Docker Engine des hôtes **que vous cochez un par un** dans la carte du plugin, par la connexion SSH de SSHRUST. L’accès Docker est un accès root sur ces hôtes. |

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

Événements (`type`) : `init` (`api`, `lang` = `fr` ou `en`, `granted`, `docker_hosts` en 0.2), `open` (`section`), `ui`
(`kind` : `click`, `input`, `submit`, `toggle`, `select`, `row`), `hosts`, `stored`, `refused`
(`request`, `reason`), et en 0.2 `docker_reply` (`id`, `status`, `body`), `docker_data`
(`id`, `data`), `docker_end` (`id`, `error` ou rien).

Réponse : `{"view": …, "requests": […]}`, les deux facultatifs. Demandes (`type`) : `hosts`,
`storage_get` (`key`), `storage_set` (`key`, `value` ou `null` pour effacer), et en 0.2 `docker` (`id`, `host`,
`method`, `path`, `body`), `docker_stream` (`id`, `host`, `path`, `post`), `docker_cancel` (`id`).
Leurs réponses reviennent en événements (`hosts`, `stored`, `docker_*`, ou `refused`).

Éléments de page (`type`) : `column`, `row`, `card` (`children`), `text` (`text`, `style` :
`title`, `body`, `muted`, `mono`, `success`, `warning`, `error`), `button` (`id`, `label`,
`style` : `primary`, `secondary`, `danger`, `enabled`), `input` (`id`, `value`, `placeholder`),
`toggle`, `select`, `table` (`id`, `columns`, `rows` avec `id` et `cells`), `log` (`lines`),
`badge` (`text`, `tone`), `divider`, `space`. Il n'y a **pas de champ de mot de passe** en 0.1.
Ce que vous tapez dans un `input` reste affiché tant que le plugin ne change pas la valeur du
champ.

## Docker (API 0.2)

### API 0.3 : compose et shell dans un conteneur

- `docker_compose` : `action` parmi `ls`, `up` (`up -d`), `down`, `restart`, `pull` ;
  `project` (`[a-z0-9][a-z0-9_-]*`) et `files` (chemins absolus, 8 au plus) pour toute action
  sauf `ls`, qui ne prend ni l’un ni l’autre. SSHRUST protège les arguments et utilise sudo si
  l’hôte en a besoin. Réponse : `docker_output` (`status`, `stdout`, `stderr`, `truncated` ;
  512 Kio au plus chacun ; compose écrit sa progression sur `stderr`), ou `docker_end` avec une
  erreur (projet invalide, connexion…). `ls` donne le JSON de `docker compose ls --all --format
  json` (`Name`, `Status`, `ConfigFiles` séparés par des virgules).
- `docker_shell` : `host` et `container` (id ou nom). SSHRUST demande à l’utilisateur, puis
  ouvre un onglet terminal qui lance `docker exec -it` (bash, sinon sh). Rien ne revient au
  plugin ; un refus (nom invalide, page non affichée, autre fenêtre ouverte) arrive en `refused`.
- Un plugin écrit pour la 0.2 continue de marcher ; déclarez `api = "0.3"` pour ces demandes.

Exemple complet : le plugin Docker officiel, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker) (listes, actions, journaux suivis, statistiques, compose, shell).

`init` donne `docker_hosts`, les identifiants des hôtes où vous avez coché Docker. Une demande
en nomme un ; tout autre hôte est refusé. SSHRUST ouvre **une connexion SSH par hôte** pour
Docker (le parcours habituel : clé d’hôte, secret, rebonds), séparée des onglets, et joint
`/var/run/docker.sock` par un canal `direct-streamlocal` : rien n’est installé sur le serveur et
le plugin ne voit aucun secret. La connexion ne s’ouvre **que pendant que la page ou la fenêtre
du plugin est affichée** (un plugin en arrière-plan ne fait jamais surgir d’invite) ; elle se
ferme après 10 minutes sans demande.

- `docker` : `method` parmi `GET POST PUT DELETE HEAD`, `path` qui commence par `/` (par exemple
  `/containers/json?all=1`), `body` en JSON, 1 Mio au plus. Réponse : `docker_reply` avec le
  statut HTTP et le corps (512 Kio au plus), ou `docker_end` avec une erreur.
- `docker_stream` : un GET qui continue d’envoyer (journaux avec `follow=1`, `stats`). Les
  données arrivent dans des événements `docker_data`, regroupées (au plus toutes les 250 ms,
  64 Kio chacun ; au-delà, une ligne dit combien d’octets ont été sautés), puis un `docker_end`.
  Les journaux sont démultiplexés (stdout et stderr ensemble). `docker_cancel` l’arrête. Avec
  `post: true` (API 0.5), c’est un POST sans corps dont la réponse décrit l’avancement :
  `/images/create` pour une image, quelle que soit sa taille ; l’annuler fait arrêter le
  téléchargement par Docker.
- Au plus 16 demandes et 4 flux à la fois par plugin ; un `id` déjà en cours est refusé.

## API 0.4 : Tailscale, hôtes proposés, pastille

- `tailscale_status` (`id`, permission `tailscale.read`) : SSHRUST lance la commande fixe
  `tailscale status --json` sur cet ordinateur (cherchée dans le `PATH`, puis
  `C:\Program Files\Tailscale\tailscale.exe` et
  `/Applications/Tailscale.app/Contents/MacOS/Tailscale`), 10 s au plus, et répond
  `tailscale_status` avec `status` (`state`, `magic_dns_suffix`, `self_id`, `machines` :
  `id`, `name`, `dns_name` sans le point final, `ips`, `os`, `online`, `tags`,
  `last_seen`) ou `error` : `not_installed`, `timeout`, `failed: <première ligne de
  l’erreur>` (par exemple démon arrêté), `invalid`. Une lecture à la fois par plugin.
- `propose_hosts` (`hosts` : `key`, `name`, `address`, `port` = 22 par défaut, `tags` ;
  permission `hosts.propose`, page affichée, aucune autre fenêtre ouverte) : SSHRUST écarte les
  entrées invalides (adresse = nom DNS ou IP seulement, nom sans caractère de contrôle,
  64 caractères), garde les tags en `[A-Za-z0-9_-]` (préfixe `tag:` retiré), met de côté les
  adresses déjà dans vos hôtes, et affiche sa propre fenêtre « <plugin> propose N hôtes ». Les
  hôtes ajoutés vont dans le dossier au nom du plugin, utilisateur hérité de ce dossier (sinon
  l’utilisateur local), sans clé d’hôte : elle est confirmée à la première connexion. Réponse :
  `hosts_added` (clés `added` et `existing`, `cancelled`). 200 hôtes au plus par proposition.
- `badge` dans toute réponse (`text` de 24 caractères au plus, `tone`) : un petit texte à côté
  des sections du plugin dans la barre latérale, dans la couleur du thème pour ce ton. Un texte
  vide la retire ; sans `badge`, elle ne change pas.
- Un plugin écrit pour les API 0.1 à 0.3 continue de marcher ; déclarez `api = "0.4"` pour
  ces demandes.

Exemple complet : le plugin Tailscale officiel dans `plugins/tailscale/`.

## API 0.5 : pages plus riches, minuterie

Nouveaux éléments de page. SSHRUST les dessine avec ses couleurs et ses icônes ; un plugin ne
donne toujours ni couleur, ni police, ni image.

- `grid` (`id`, `columns` avec `title` et `width` = part de la largeur de 1 à 100, `rows` avec
  `id`, `cells`, `selected`, `checked`, et `check_all`) : un tableau dont les cellules sont des
  éléments. Un clic hors d’un bouton donne `row` ; une case donne `check` (`id`, `row`,
  `value`), avec `row` vide pour la case de l’en-tête. Une cellule est coupée à sa colonne.
- `tabs` (`id`, `items` avec `id`, `label`, `icon`, `count`, et `selected`) : événement
  `select`.
- `search` (`id`, `value`, `placeholder`) : événements de `input`. Ne recopiez pas la frappe
  dans `value` : SSHRUST garde le texte tapé tant que `value` ne change pas, et une réponse en
  retard pourrait sinon faire perdre des lettres.
- `action` (`id`, `icon`, `label`, `style`, `compact`, `enabled`) : un bouton avec une icône,
  événement `click` ; `compact` = icône seule, le libellé devient la bulle d’aide.
- `status` (`text`, `tone`), `meter` (`value` de 0 à 100, `tone`), `sparkline` (`values`, 120
  au plus, `max`, `tone`), `icon` (`icon`, `tone`).
- Mise en page : `wrap` (passe à la ligne), `lines` (empilé sans espace), `bar` (`start`,
  `end`), `notice` (`tone`, `children`).
- Styles de texte `strong`, `caption`, `mono_caption` ; style de bouton `ghost` ; tons `info`,
  `accent`.
- Icônes (liste fermée) :
  `play`, `stop`, `restart`, `pause`, `terminal`, `log`, `trash`, `search`, `check`, `close`,
  `plus`, `refresh`, `upload`, `download`, `container`, `layers`, `disk`, `network`,
  `folder`, `dashboard`, `activity`, `warning`, `copy`, `key`, `back`, `more`,
  `chevron_down`, `chevron_right`.

### Éditeur de texte et fichiers compose

- `split` (`main`, `side`) : deux parties côte à côte, l’une sous l’autre en fenêtre étroite.
- `editor` (`id`, `value`, `revision`, `line`, `language` : `plain`, `yaml`, `env`, `marks` avec
  `line` à partir de 1 et `tone`) : un éditeur avec numéros de ligne, couleurs et annulation,
  60 Kio au plus. Le texte appartient à SSHRUST : `value` n’est prise que quand l’éditeur apparaît
  et quand `revision` change (lecture, correction), curseur sur `line`. Chaque modification donne
  `input` avec tout le texte, Ctrl+S donne `submit`. Le calcul est compté par événement : faites
  peu de chose à chaque frappe.
- `stack_read` (`id`, `host`, `project`, `file` ; permission `docker.files`) → `stack_file` (`id`,
  `file`, `content` et `version`, absents si le fichier n’existe pas), ou `docker_end` avec une erreur.
  Un outil qui tourne dans un conteneur (Dockhand, Portainer…) donne à Docker des chemins de SON
  conteneur : SSHRUST retrouve le vrai fichier derrière les montages, et `place` (`path`,
  `container`) dit où. Gardez dans vos demandes le chemin donné par Docker.
- `stack_write` (`id`, `host`, `project`, `file`, `content`, `version` lue, absente = le fichier ne
  doit pas encore exister) → `stack_saved` (`id`, `file`, `version`), `stack_conflict` (`id`,
  `file` : le fichier a changé sur le serveur, rien n’a été écrit) ou `docker_end`.
- `file` est un chemin absolu en `.yml` ou `.yaml` que `docker compose ls` donne pour ce projet, ou
  le `.env` à côté de l’un d’eux. Un projet supprimé par `down` garde ses fichiers jusqu’à la
  fermeture de la connexion.
- `docker_compose` accepte aussi `config` (vérifier seulement), `options` pour `up` (`pull_always`,
  `build`, `force_recreate`, `remove_orphans`), `draft` (`file`, `content`) pour `config` : vérifie le
  texte de l’éditeur à la place de ce fichier sans l’écrire, et `live` : la sortie arrive en
  `docker_data` pendant la commande, puis `docker_output` donne le code avec des sorties vides.

Demande `timer` (`id`, `seconds` de 1 à 3600, sans permission) : un événement `timer` (`id`),
une seule fois, et seulement quand une page du plugin est affichée et SSHRUST déverrouillé ; une
minuterie échue pendant que la page est cachée attend son retour. Le même `id` remplace la
précédente, 8 au plus. Demandez la suivante après l’arrivée des réponses, jamais avant, et
arrêtez-vous quand une demande échoue : une demande sur une connexion perdue fait reconnecter
SSHRUST.

Un plugin écrit pour les API 0.1 à 0.4 continue de marcher ; déclarez `api = "0.5"` pour ces
éléments. Exemple complet : le plugin Docker, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker)
(`src/containers.rs` pour la liste, `src/stacks.rs` pour l’éditeur).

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

`crates/plugin-sdk` écrit les exports à votre place. Il vit dans le dépôt de SSHRUST et s'utilise
comme dépendance git **avec le tag de la version de SSHRUST visée** (le SDK et l'API changent
ensemble) :

```toml
sshrust-plugin-sdk = { git = "https://github.com/hermash-git/SSHrust", tag = "v0.4.0" }
```

`Event` est `#[non_exhaustive]` : gardez une branche `_ => {}` dans votre `match`, pour qu’une
nouvelle version de l’API avec de nouveaux événements ne casse pas votre compilation.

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

## Partir du modèle

[`templates/plugin`](../templates/plugin) est le contenu du dépôt modèle
`sshrust-plugin-template` : un plugin minimal (compteur gardé dans le stockage), son manifeste et
un workflow GitHub qui le teste, le compile, le nomme, le signe et le publie. Son README donne les
étapes.

## Publier sur GitHub

Chaque plugin vit dans **son propre dépôt** et se met à jour par ses releases, sans attendre une
version de SSHRUST. On l'installe avec `auteur/dépôt` sur la page Plugins. La **dernière
release** doit contenir, pour le tag `vX.Y.Z` :

| Fichier | Contenu |
|---|---|
| `<id>-X.Y.Z.wasm` | le module |
| `<id>-X.Y.Z.toml` | le manifeste, avec le même `id` et la même `version` |
| `.minisig` de chacun | signature minisign dont le commentaire de confiance contient `file:<nom du fichier>` (le commentaire par défaut de minisign le fait) |

SSHRUST télécharge tout en mémoire, vérifie chaque signature avec la `public_key` du manifeste,
et n'écrit rien avant l'accord de l'utilisateur. Il **retient cette clé** à la première
installation : une release suivante signée par une autre clé est refusée (comme une clé d'hôte
changée). Pour changer de clé, les utilisateurs doivent désinstaller puis réinstaller. Une version
qui n'est pas plus récente que celle installée est refusée ; la version précédente est gardée pour
« Revenir à la version … ».

Générer la clé avec minisign : `minisign -G -W -E` (`-W` : sans mot de passe, pour le secret
de la CI ; `-E` : clé Ed25519 classique, la seule que SSHRUST lit ; nécessaire avec les versions récentes de minisign). Mettre la clé
**publique** dans `public_key` et le contenu de la clé **secrète** dans le secret du dépôt
`MINISIGN_SECRET_KEY`. Ne jamais commiter la clé secrète.

## Plugins officiels

Un plugin est **officiel** seulement si son dépôt est dans la liste officielle `official.toml`
(release de `hermash-git/sshrust-plugins`, signée par la clé « plugins » de SSHRUST, distincte de
celle de l'app) **et** si sa release est signée par cette même clé « plugins ». Alors :

- l'utilisateur voit une pastille verte « Plugin officiel » au lieu de la pastille orange
  « Plugin non officiel » ;
- l'`id` d'un plugin officiel est réservé : le même id depuis un autre dépôt est refusé ;
- la liste peut retirer une version (`[[revoked]]`) : elle ne s'installe plus et ne se lance plus.

La liste porte un numéro (`serial`) : une liste plus ancienne que celle déjà gardée est refusée,
pour qu'une vieille liste ne puisse pas remettre une version retirée. Un plugin officiel tourne
toujours dans le bac à sable, avec les seules permissions accordées.

La même release contient `catalog.toml` (signé par la même clé, sa signature nomme le fichier) :
le nom et la description, en français et en anglais, de chaque plugin listé. La page Plugins les
affiche sous « Plugins officiels », où chacun s'installe en un clic (la carte de confirmation
habituelle s'ouvre). Un catalogue absent ou invalide masque seulement les descriptions ; il ne
rend jamais un plugin officiel. Pour y figurer, un nouveau plugin officiel demande un
`[[plugin]]` dans `official.toml` et une entrée dans `catalog.toml` (`id`,
`name = { fr, en }`, `description = { fr, en }`, 64 et 300 caractères au plus).

## Mises à jour

SSHRUST vérifie la liste officielle et la dernière release de chaque plugin installé depuis GitHub
au démarrage (au plus une fois par jour, selon le réglage des mises à jour de l'app) ou avec
« Vérifier maintenant ». Une mise à jour s'affiche sur la carte du plugin et en « N ↑ » sur
l'entrée Plugins ; « Mettre à jour » montre la même confirmation qu'une installation et redemande
toute permission **nouvelle**.
