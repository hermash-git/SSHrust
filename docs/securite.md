# SSHRUST : sécurité (document de relecture)

État : étape 5, sous-étapes **5a** (russh 0.66.1) et **5b** (known_hosts). Le coffre (5c),
le verrouillage (5d) et l'agent SSH (5e) seront ajoutés ici.

## Menaces prises en compte

| Menace | Réponse |
|---|---|
| Interception de la connexion (homme du milieu) | Vérification de la clé d'hôte à chaque connexion ; clé modifiée = connexion bloquée |
| Serveur malveillant qui exploite le client | russh relevé à 0.66.1 (RUSTSEC-2026-0492, -0493, -0494 corrigées) |
| Secrets lisibles sur disque | Aucun mot de passe ni passphrase écrit sur disque (coffre chiffré à venir en 5c) |
| Secrets dans les journaux | Aucun `println!`/`tracing` de secret ; `Debug` masqué (`Auth`, `SecretSlot`) |
| Collage malveillant dans le terminal | `encode_paste` retire tous les caractères de contrôle (dont `ESC [ 201 ~`) |

Hors périmètre actuel : machine locale compromise (enregistreur de frappe, lecture de la
mémoire du processus), autorités de certification d'hôtes (`@cert-authority`), révocation
(`@revoked`).

## Vérification de la clé d'hôte (5b)

Code : `crates/core/src/known_hosts.rs`, `crates/core/src/session.rs` (`Client::check_server_key`),
`crates/app/src/app.rs` (`connect`, `on_host_key`), `crates/app/src/form.rs` (`judge`).

### Fichiers

- **`~/.config/sshrust/known_hosts`** (Linux ; `SSHRUST_KNOWN_HOSTS` pour un autre fichier) :
  format OpenSSH, seul fichier écrit par SSHRUST.
- **`~/.ssh/known_hosts`** (`SSHRUST_SSH_KNOWN_HOSTS`) : **lecture seule**, pour reconnaître
  les serveurs déjà approuvés avec OpenSSH. Les noms hachés (`HashKnownHosts`) sont reconnus.

### Règles (`KnownHosts::check`)

1. Une clé enregistrée **du même type mais différente**, dans **n'importe quel** fichier :
   `Changed` → connexion **bloquée**, même si un autre fichier connaît la clé présentée
   (plus strict que la recherche de russh, qui s'arrête à la première correspondance).
2. Clé identique trouvée et aucune différence ailleurs : `Known`.
3. Sinon `Unknown` ; `other_types = true` si l'hôte est connu avec d'autres types de clé
   (avertissement renforcé, comme OpenSSH).
4. Entrée illisible pour cet hôte, ou fichier illisible : **erreur** (refus, pas de
   supposition). Fichier absent : ignoré.

La comparaison porte sur les données de clé (`key_data`), pas sur le commentaire. Un
certificat d'hôte est vérifié par sa clé publique (aucune autorité gérée).

### Parcours de connexion (application)

1. `probe_host_key` : échange de clés avec un gestionnaire qui **mémorise puis refuse** la
   clé. Aucune authentification, aucun secret demandé ni envoyé.
2. `known` → suite (secret éventuel, puis session).
   `unknown` → modale « Clé d'hôte inconnue » : type, empreinte SHA256 complète,
   « Accepter et continuer » / « Annuler » (Échap = annuler). Accepter **ajoute la clé
   lue** au fichier de SSHRUST.
   `changed` → écran rouge **bloquant** sans bouton d'acceptation par défaut ; il indique le
   fichier et la commande standard `ssh-keygen -R "[hôte]:port" -f "<fichier>"` (les numéros
   de ligne de russh sont faux après une ligne de commentaire, on ne les affiche pas).
   **Remplacement volontaire** (décision de l'utilisateur) : si l'ancienne clé est dans le
   fichier de SSHRUST (ou est une empreinte de l'étape 4), un bouton rouge secondaire
   « Remplacer l'ancienne clé » apparaît ; il reste désactivé tant que le **nom exact de
   l'hôte** n'a pas été retapé (`replace_confirmed`). `KnownHosts::replace` retire alors les
   entrées en clair de cet hôte du fichier de SSHRUST (copie `<fichier>.old`, comme
   `ssh-keygen -R`) puis enregistre la nouvelle clé, et la clé est revérifiée. Si l'ancienne
   clé est dans un fichier en lecture seule (`~/.ssh/known_hosts`), aucun bouton : seule la
   commande est proposée, et la connexion reste bloquée tant qu'elle n'est pas retirée.
3. La session revérifie la clé avec la politique `KnownHosts` : si elle a changé entre la
   lecture et la connexion, la connexion échoue (`UnknownHostKey` / `HostKeyChanged`).

Le bouton « Tester la connexion » du formulaire suit les mêmes règles ; « Faire confiance »
écrit la clé lue dans le fichier de SSHRUST.

### Migration de l'étape 4

Les empreintes approuvées à l'étape 4 (champ `fingerprint` de `hosts.toml`) : à la première
vérification, si la clé du serveur a **la même empreinte**, elle est ajoutée à `known_hosts`
et le champ est effacé ; si elle est **différente**, la connexion est bloquée. Le champ n'est
plus jamais écrit.

### Politique « empreinte fixée »

`HostKeyPolicy::Fingerprint` (empreinte exacte attendue) sert aux tests et au CLI
(`crates/core/examples/shell.rs`). Il n'existe **aucune** politique qui accepte toute clé.

## Secrets (état actuel)

- Saisie dans une modale masquée ; le secret part dans un `SecretSlot` (emplacement à usage
  unique vidé à la lecture par la tâche de session). L'identité de l'abonnement iced repose
  sur le pointeur de l'emplacement : **aucun secret n'entre dans un hachage**.
- « Mémoriser pour cette session » : `Zeroizing<String>` en mémoire, oublié si une session
  de cet hôte échoue, effacé à la fermeture.
- Clé privée chargée **avant** toute connexion (mauvaise passphrase = échec immédiat, sans
  trafic) ; passphrase demandée seulement si la clé est chiffrée.

### Limites connues (copies non effacées)

- russh copie le mot de passe dans un `String` interne et lit le fichier de clé dans un
  `String` interne : non effacés.
- Le texte tapé dans le champ masqué transite par des `String` d'iced (messages, état du
  widget) : non effacés.
- Ces copies vivent dans la mémoire du processus ; elles ne sont jamais écrites sur disque ni
  journalisées.

## Tests

- `known_hosts.rs` (9) : connue / inconnue / autres types, clé changée dans le fichier en
  lecture seule, « changée » l'emporte sur « connue », noms hachés, écriture limitée au
  fichier de SSHRUST, fichiers absents, entrée illisible = erreur, commande `ssh-keygen -R`,
  remplacement (autres hôtes conservés, sauvegarde `.old`, fichiers en lecture seule jamais
  modifiés).
- `app.rs` : confirmation du remplacement (nom exact, casse comprise, jamais vide).
- `form.rs` : confiance explicite obligatoire, clé modifiée non acceptable, migration.
- Docker (`crates/core/tests/docker.rs`) : `known_hosts_flow_unknown_then_known`,
  `known_hosts_changed_key_blocks`, mauvaise empreinte fixée.

```bash
cargo test --workspace
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```
