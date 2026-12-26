[English](security.md) · **Français**

# SSHRUST : sécurité (document de relecture)

État : étape 5 complète : **5a** (russh 0.66.1), **5b** (known_hosts), **5c** (coffre),
**5d** (verrouillage), **5e** (agent SSH). Les étapes suivantes qui touchent à la sécurité ont
leur propre section plus bas.

Dans l'interface, le coffre chiffré s'appelle le **trousseau** ; dans le code, c'est toujours
le `vault` (`crates/vault`, `vault.age`).

## Menaces prises en compte

| Menace | Réponse |
|---|---|
| Interception de la connexion (homme du milieu) | Vérification de la clé d'hôte à chaque connexion ; clé modifiée = connexion bloquée |
| Serveur malveillant qui exploite le client | russh relevé à 0.66.1 (RUSTSEC-2026-0492, -0493, -0494 corrigées) |
| Secrets lisibles sur disque | Uniquement dans le coffre chiffré (age), sur demande explicite ; rien en clair |
| Secrets dans les journaux | Aucun `println!`/`tracing` de secret ; `Debug` masqué (`Auth`, `SecretSlot`) |
| Collage malveillant dans le terminal | `encode_paste` retire tous les caractères de contrôle (dont `ESC [ 201 ~`) |
| Trafic enregistré aujourd’hui, déchiffré plus tard par un ordinateur quantique | Échange de clés hybride post-quantique en tête (ML-KEM, sntrup761), affiché dans la barre d’état |
| Journal de session lu par quelqu’un d’autre | Désactivé par défaut, avertissement, fichiers en `0600` (Linux, macOS), séquences d’échappement retirées |
| Secret d’une action à la connexion envoyé au mauvais endroit | Seulement dans le trousseau, envoyé à sa propre session après le texte attendu, écho de l’envoi précédent ignoré |
| Commande tapée une fois, exécutée par erreur sur tous les serveurs (saisie partagée) | Désactivée au lancement, seulement à partir de 2 volets, bandeau et cadres rouges impossibles à masquer, arrêt automatique sous deux volets |
| Session Telnet lue ou modifiée sur le réseau | Pastille rouge « non chiffré » impossible à masquer, aucun secret enregistré (secrets d’action demandés à chaque fois), ni SFTP, ni tunnels, ni rebond, ni reconnexion automatique |
| Console série utilisée en même temps par un autre programme | Port ouvert en exclusif, rendu seulement quand les deux fils sont arrêtés ; aucun changement des droits du périphérique |
| Mot de passe de session (sudo, enable) envoyé à l’insu de l’utilisateur ou à un autre serveur | Seulement dans le trousseau, envoyé seulement après un geste (raccourci, bouton, palette, clic sur la proposition), à la session où il a été fait, sans caractère de contrôle ; Telnet le demande à chaque fois |
| Plugin qui lit des secrets, fige l’app ou imite une page de SSHRUST | WebAssembly sans aucun import, limites de mémoire et de calcul, fil dédié, permissions vérifiées par SSHRUST (jamais un secret), accord lié à l’empreinte du fichier, noms réservés et en-tête impossible à masquer |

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
   `unknown` → modale « Première connexion à ce serveur » : type, empreinte SHA256 complète,
   « Faire confiance et se connecter » / « Annuler » (Échap = annuler). Faire confiance
   **ajoute la clé lue** au fichier de SSHRUST.
   `changed` → écran rouge **bloquant** sans bouton d'acceptation par défaut ; il indique le
   fichier et la commande standard `ssh-keygen -R "[hôte]:port" -f "<fichier>"` (les numéros
   de ligne de russh sont faux après une ligne de commentaire, on ne les affiche pas).
   **Remplacement volontaire** (décision de l'utilisateur) : un bouton rouge secondaire
   « Faire confiance à la nouvelle clé » apparaît ; il reste désactivé tant que le **nom exact de
   l'hôte** n'a pas été retapé (`replace_confirmed`). `KnownHosts::replace` retire alors les
   entrées en clair de cet hôte du fichier de SSHRUST (copie `<fichier>.old`, comme
   `ssh-keygen -R`) puis enregistre la nouvelle clé, et la clé est revérifiée. Si l'ancienne
   clé est dans un fichier en lecture seule (`~/.ssh/known_hosts`), le bouton est aussi
   proposé (décision de l'utilisateur, v0.2) : ce fichier n'est pas modifié (la commande
   `ssh-keygen -R` est affichée pour le nettoyer), mais une clé approuvée dans le fichier de
   SSHRUST **fait foi** pour l'hôte : `check` lit d'abord ce fichier et répond « connue » sans
   consulter les fichiers en lecture seule. Justification : cette clé n'a pu y être écrite que
   par une décision explicite (confiance à la première connexion ou remplacement après avoir
   retapé le nom). Une clé qui n'est connue QUE d'un fichier en lecture seule reste bloquée si
   un autre fichier connaît une autre clé.
3. La session revérifie la clé avec la politique `KnownHosts` : si elle a changé entre la
   lecture et la connexion, la connexion échoue (`UnknownHostKey` / `HostKeyChanged`).

Le bouton « Tester la connexion » du formulaire suit les mêmes règles ; « Faire confiance à
cette clé » écrit la clé lue dans le fichier de SSHRUST.

### Migration de l'étape 4

Les empreintes approuvées à l'étape 4 (champ `fingerprint` de `hosts.toml`) : à la première
vérification, si la clé du serveur a **la même empreinte**, elle est ajoutée à `known_hosts`
et le champ est effacé ; si elle est **différente**, la connexion est bloquée. Le champ n'est
plus jamais écrit.

### Politique « empreinte fixée »

`HostKeyPolicy::Fingerprint` (empreinte exacte attendue) sert aux tests et au CLI
(`crates/core/examples/shell.rs`). Il n'existe **aucune** politique qui accepte toute clé.

## Coffre chiffré (5c)

Code : `crates/vault/src/lib.rs` (cœur), `crates/app/src/locking.rs` (application).

### Choix cryptographique

**age** (crate `age` 0.13, sans options) : le mot de passe maître est dérivé par **scrypt**,
le contenu chiffré et authentifié par **ChaCha20-Poly1305** en flux. Nous n'avons écrit ni
format, ni gestion de nonces, ni paramètres : tout est délégué à age (format spécifié,
récupérable avec l'outil `age`/`rage`). Coût scrypt réglé par age pour ~1 s : **1,2 s**
mesuré ici en release (`cargo run --release -p sshrust-vault --example kdf_timing`). À
l'ouverture, age refuse un coût supérieur d'un facteur 16 à celui de la machine
(protection contre un fichier piégé).

### Fichier

`~/.config/sshrust/vault.age` (`SSHRUST_VAULT_FILE`), écrit de façon atomique (temporaire puis
renommage), droits **0600**. Sous Windows (`%APPDATA%\sshrust\config\vault.age`), les bits
Unix n'existent pas : le fichier hérite des droits du profil utilisateur (l'utilisateur,
SYSTEM et les administrateurs seulement), ce qui équivaut à 0600 ; il reste de toute façon
chiffré. Même chose pour `hosts.toml`. Contenu déchiffré : TOML `version` + liste `host_id` / `secret`
(mots de passe et passphrases uniquement ; les clés privées restent dans leurs fichiers).
Illisible dans un éditeur : vérifié par un test (ni secret, ni nom de champ, ni mot de passe
maître dans les octets).

### En mémoire

- Coffre ouvert : secrets dans des `Zeroizing<String>`, mot de passe maître dans un
  `SecretString` (effacés à la destruction). **Verrouiller = détruire la valeur `Vault`.**
- Le contenu déchiffré lu sur disque passe par un tampon `Zeroizing`, puis chaque `String`
  est **déplacé** (même tampon) dans un `Zeroizing`.
- Pour écrire, `save_job` sérialise dans un tampon `Zeroizing` et efface les copies
  temporaires des secrets ; le chiffrement (lent) s'exécute ensuite dans `spawn_blocking`.
- `Debug` de `Vault`, `SaveJob` et `VaultHandoff` : aucun secret.

### Application

- Création depuis la barre latérale : mot de passe maître saisi deux fois, **10 caractères
  minimum** (`check_master`), avertissement « ne peut pas être récupéré ».
- Coffre existant : **écran de verrouillage** au démarrage, fond **opaque** (rien de visible
  dessous) ; au démarrage seulement, « Continuer sans le coffre » est possible. Pendant
  l'affichage de cet écran, **aucune touche** n'atteint les sessions ni les raccourcis.
  Libellé : « Continuer sans le trousseau ».
- Mauvais mot de passe : message, champ vidé, nouvel essai.
- Secrets : la modale de connexion propose « Enregistrer dans le trousseau » (si ouvert) ;
  à la connexion, ordre de recherche : coffre, puis mémorisé pour la session, puis saisie.
  Supprimer un hôte oublie son secret ; le menu de l'hôte permet d'oublier un secret devenu
  faux (il n'est jamais effacé automatiquement).
- Verrouillage manuel : coffre détruit, secrets « pour la
  session » effacés, écran de verrouillage NON contournable. Les sessions ouvertes restent
  actives dessous.
- Écritures : une seule à la fois (`SaveQueue`) ; une demande pendant une écriture en
  relance une avec l'état le plus récent, pour qu'une ancienne sauvegarde n'en écrase
  jamais une plus récente.

### Verrouillage (5d)

- **Automatique** après **15 minutes** sans activité (`AUTO_LOCK_AFTER` ;
  `SSHRUST_AUTO_LOCK_SECS` pour les essais, minimum 5 s). Activité = touche, clic, molette,
  y compris dans un champ ; PAS les mouvements de souris (trop fréquents) ni la sortie des
  sessions (qui n'est pas une présence humaine).
- **Manuel** : Ctrl+Maj+L ou le bouton « Verrouiller maintenant » de la page Trousseau.
- Actif seulement si un coffre existe (son mot de passe maître déverrouille) et que l'écran
  n'est pas déjà verrouillé. Sans coffre, Ctrl+Maj+L explique qu'il faut en créer un.
- Effet : coffre déchiffré détruit, secrets « pour la session » effacés, modale fermée,
  écran de verrouillage **non contournable** et opaque ; aucune touche n'atteint les
  sessions, qui continuent de tourner dessous.
- Au déverrouillage, l'horloge d'inactivité repart de zéro (sinon reverrouillage immédiat).
- Vérification par minuterie toutes les `délai / 4` (bornée entre 1 et 30 s).

### Limites connues (coffre)

- Le texte tapé (mot de passe maître, secrets) transite par des `String` d'iced et par les
  tampons internes de `toml`/`age` : non effacés.
- Le mot de passe maître reste en mémoire tant que le coffre est ouvert (nécessaire pour
  rechiffrer à chaque modification).
- Le mot de passe maître se change dans Réglages › Sécurité (`Vault::change_master`, après
  `Vault::verify_master`).

## Agent SSH (5e)

Code : `crates/core/src/session.rs` (`authenticate_with_agent`).

- Les clés privées **restent dans l'agent** : SSHRUST ne lit ni ne reçoit jamais la clé,
  l'agent signe le défi d'authentification. Aucun secret n'est demandé ni stocké.
- Unix : socket `SSH_AUTH_SOCK` (ou un chemin explicite, utilisé par les tests).
- Windows : tube nommé de `SSH_AUTH_SOCK` s'il est défini, sinon le service « OpenSSH
  Authentication Agent » (`\\.\pipe\openssh-ssh-agent`), sinon Pageant (PuTTY). L'agent est
  joint **avant** le serveur : agent absent ou vide = erreur claire, sans trafic réseau.
- Chaque identité de l'agent est proposée jusqu'à acceptation (meilleur hachage RSA choisi
  si besoin). Attention : un agent chargé de nombreuses clés peut atteindre le
  `MaxAuthTries` du serveur, comme avec OpenSSH.
- La transmission de l'agent au serveur (*agent forwarding*) n'est **pas** activée.

## Liens cliquables (10c)

Le texte du terminal vient du serveur : un lien affiché (adresse en clair ou lien OSC 8 dont le
texte visible peut être différent de l'adresse) n'est pas digne de confiance.

- Ouverture seulement par un geste volontaire : Ctrl+clic (Cmd+clic sur macOS) sur le lien
  souligné pendant le survol avec Ctrl. Jamais d'ouverture automatique.
- Schémas autorisés : `http://`, `https://`, `mailto:` (`links::is_openable`, testé). Refusés :
  `file://`, chemins locaux, `javascript:`, `smb://`, tout autre schéma ; adresses de plus de
  2 048 octets, avec espace ou caractère de contrôle. Un lien refusé n'est même pas souligné.
- Ouverture par la crate `webbrowser` (navigateur par défaut) plutôt que `open` : `open`
  confie la cible à l'ouvreur du système, qui lancerait aussi un fichier ou un exécutable.
  Le filtre est revérifié juste avant l'appel, qui se fait hors du fil d'interface.

## Tunnels (11) — relue le 2026-12-12

- **Corrigé à la relecture** : un tunnel -R sur un port FIXE était enregistré sous le port 0
  (russh 0.66 renvoie 0 quand la réponse du serveur ne contient pas de port) : canaux tous
  refusés et `stop()` annulait le mauvais port, l'écoute restait ouverte côté serveur
  (test `remote_tunnel_on_a_fixed_port_works_and_is_released`). Le formulaire ne réécrit
  plus en `0.0.0.0` une adresse d'écoute choisie à la main (ex. `192.168.1.10`), et la case
  affiche l'adresse réelle. Une erreur d'acceptation répétée ne fait plus tourner la boucle
  d'écoute à vide (pause de 100 ms).

- **Écoute** : `127.0.0.1` par défaut. Écouter sur une autre adresse (`0.0.0.0`) est une case
  à cocher explicite du formulaire, avec avertissement ; le tunnel porte ensuite une pastille
  rouge « réseau » et l'aperçu le rappelle (`TunnelSpec::is_exposed`, testé). L'adresse
  d'écoute doit être une IP littérale (ou `localhost`) : pas de nom DNS qui viserait une
  interface inattendue.
- **Tunnel distant (-R)** : le serveur ne peut ouvrir un canal `forwarded-tcpip` QUE pour un
  tunnel demandé par cette session (adresse et port exacts) ; tout autre canal est refusé
  (« administratively prohibited ») sans connexion locale. Avec `GatewayPorts no` (cas
  courant), le serveur n'écoute que sur sa boucle locale.
- **Connexion** : une connexion SSH dédiée par hôte, ouverte par le parcours normal (clé
  d'hôte lue puis confirmée ou bloquée, secret du trousseau ou invite) et fermée quand le
  dernier tunnel de l'hôte s'arrête ; abandonner la connexion arrête tous ses tunnels.
- **Fichier** : les tunnels sont dans `hosts.toml` (`[[hosts.tunnel]]`), sans aucun secret.
- **Limite connue** : un tunnel local accepte toute connexion qui atteint son port (comme
  `ssh -L`) ; sur `127.0.0.1`, cela inclut les autres comptes de la même machine.
- **Serveur de test** : `docker/Dockerfile` ajoute `cont-init/50-tunnels`
  (`AllowTcpForwarding yes`, `GatewayPorts` inchangé à `no`).

## Rebonds / ProxyJump (12) — relue le 2026-12-12

- **Clé vérifiée à CHAQUE saut** : chaque rebond, puis la cible, passent par le parcours d'un
  hôte direct, dans l'ordre : clé lue (`Session::probe_host_key` à travers les sauts déjà
  franchis, sans rien accepter), confirmée si inconnue, connexion BLOQUÉE si changée ; secret
  propre au saut (trousseau, mémorisé ou invite). Rien n'est envoyé à la cible avant que tous
  les sauts aient été vérifiés. La session revérifie ensuite chaque clé (`known_hosts`), comme
  en direct (tests `changed_jump_key_blocks_before_anything_else`,
  `changed_key_behind_the_jump_blocks`).
- **Jamais en direct** : un hôte qui passe par un rebond n'est jamais joint en direct, même si
  le parcours a été interrompu (`a_host_behind_a_jump_never_connects_directly`). Un rebond
  supprimé ou une boucle arrêtent la connexion avant toute lecture de clé (`JumpError`).
  Pendant un parcours, une autre connexion est refusée (une clé lue en retard ne peut pas
  ouvrir une session vers le rebond).
- **Ce que voit un rebond** : seulement du trafic chiffré de bout en bout (canal
  `direct-tcpip` puis `connect_stream`) ; aucun transfert d'agent (`ForwardAgent`) n'est
  demandé. Le rebond connaît l'adresse et le port de la cible.
- **Erreurs** : `Error::Jump` nomme le rebond fautif (« rebond « bastion » : … ») et garde la
  nature de sa cause (une clé changée n'est jamais réessayée automatiquement).
- **Reconnexion** : automatique seulement si le secret de la cible ET de chaque rebond est
  disponible sans invite ; sinon la session se rouvre depuis la page Hôtes.
- **Formulaire** : la liste « Rebond (ProxyJump) » ne propose que des hôtes qui ne créent pas de boucle ;
  l'enregistrement le revérifie. Supprimer un hôte utilisé comme rebond affiche lesquels en
  dépendent. « Tester » ne lit pas la clé d'un hôte derrière un rebond (elle l'est à la
  première connexion, à travers le rebond).
- **Import** : `ProxyJump` d'un seul nom d'hôte déjà connu est repris ; les chaînes
  (`a,b`), les formes `user@hôte:port` et `none` ne le sont pas (signalées après l'import).
- **Limites connues** : tests sur un seul serveur qui se rejoint lui-même (pas deux clés
  d'hôte distinctes) ; secrets des sauts copiés le temps de la lecture de clé du saut
  suivant (`Zeroizing`, effacés ensuite).

## SFTP : plusieurs éléments et dossiers (15)

- Un nom reçu du serveur n'est jamais utilisé en local s'il pourrait sortir du dossier choisi : `is_safe_name` refuse le vide, `.`, `..`, `/`, `\\`, le caractère nul (et `:` sous Windows). L'élément est ignoré et compté (« N ignorés ») au lieu d'être écrit.
- À l'intérieur d'un dossier transféré, les liens symboliques et fichiers spéciaux ne sont jamais suivis (ni en local, ni sur le serveur) : pas de copie hors de l'arborescence ni de boucle. Profondeur limitée à 32 niveaux. Seuls les éléments choisis à la main sont suivis s'ils sont des liens (comme avant).
- Écrasement : tout élément déjà présent à la destination est listé dans une confirmation unique ; un dossier existant est complété (ses fichiers de même nom remplacés).
- Un fichier interrompu reste traité comme avant (`.part` supprimé en local, fichier partiel supprimé sur le serveur) ; les fichiers déjà copiés du lot sont gardés.

## Mises à jour (16)

- Seule source : `api.github.com/repos/hermash-git/SSHrust/releases/latest` en HTTPS (rustls, racines Mozilla intégrées) ; brouillons et préversions jamais proposés ; une version n'est proposée que si elle est PLUS RÉCENTE (pas de retour en arrière).
- Un paquet n'est proposé que s'il a une signature `.minisig` publiée à côté. Le paquet est téléchargé EN MÉMOIRE (512 Mo au plus) et rien n'est écrit sur le disque avant la vérification minisign (`minisign-verify`, Ed25519 préhaché, sans cryptographie maison) avec la clé publique INTÉGRÉE à l'application.
- Le commentaire de confiance (signé) doit contenir `file:<nom du fichier téléchargé>` : un ancien paquet bien signé ne peut pas être resservi sous le nom d'une nouvelle version.
- Installation : AppImage remplacée par fichier temporaire + renommage (jamais à moitié écrite) ; installateur Windows lancé puis fermeture ; DMG ouvert (l'utilisateur glisse l'app) ; `.deb` enregistré avec la commande `sudo apt install …` (aucune élévation de droits par l'application).
- Clé privée : secret GitHub `MINISIGN_SECRET_KEY` utilisé seulement par le job `sign` du workflow (fichier temporaire 0600 supprimé après usage) ; elle ne passe jamais par Claude. Clé publique du projet intégrée dans `update.rs` (`PUBLIC_KEY`, identifiant `A1801DA882CBF805`, Ed25519 créée avec `minisign -G -E -W` : minisign 2.x crée sinon une clé SLH-DSA que `minisign-verify` et le minisign 0.11 du workflow ne lisent pas). Si la clé privée est perdue ou divulguée : nouvelle paire, nouveau secret, nouvelle version de l'application installée à la main par les utilisateurs.
- Vie privée : une requête par jour au plus, désactivable (Réglages › Mises à jour) ; seul l'en-tête `User-Agent: SSHRUST/<version>` est envoyé.
- Limite : la v0.1.0 ne connaît pas les mises à jour ; il faut installer la v0.2.0 à la main une fois.

## Échange de clés post-quantique — 2026-12-15

Menace : **« enregistrer maintenant, déchiffrer plus tard »**. Quelqu'un qui enregistre le
trafic SSH aujourd'hui pourrait le déchiffrer le jour où un grand ordinateur quantique saura
casser les échanges de clés classiques (X25519, ECDH, DH). Ce que transporte une session (mots
de passe tapés dans le terminal, fichiers, configurations) peut rester sensible des années :
la protection doit commencer maintenant. La clé d'hôte et l'authentification ne sont pas
concernées par cette menace : elles ne comptent qu'au moment de la connexion.

Code : `crates/core/src/session.rs` (`KEX_ORDER`, `is_post_quantum_kex`, `Algorithms::kex`),
`crates/app/src/app.rs` (barre d'état).

- **Hybrides en tête** (`KEX_ORDER`, écrit dans SSHRUST plutôt que repris de russh, pour
  qu'une mise à jour de russh ne le change pas sans qu'on le voie) : `mlkem768x25519-sha256`
  (ML-KEM-768, FIPS 203, le défaut d'OpenSSH 10), `sntrup761x25519-sha512` et son ancien nom
  `sntrup761x25519-sha512@openssh.com` (OpenSSH 8.5 à 9.x), puis les hybrides sur courbes NIST
  `mlkem768nistp256-sha256` et `mlkem1024nistp384-sha384`. Les échanges classiques viennent
  ensuite : `curve25519-sha256`, puis les groupes Diffie-Hellman (SHA-256 et SHA-512
  seulement, jamais SHA-1).
- **Hybride** : l'algorithme post-quantique est combiné à X25519 (ou à une courbe NIST) ; la
  session n'est cassée que si **les deux** le sont. Un défaut des jeunes implémentations
  post-quantiques ne fait donc pas descendre la protection sous le niveau classique actuel.
- **Le client choisit** : en SSH, le premier algorithme de la liste du client que le serveur
  connaît l'emporte, même si le serveur en préfère un classique (testé).
- **Les anciens serveurs restent joignables** avec un échange classique ; la session est
  alors signalée.
- **Barre d'état** : l'échange négocié (`mlkem768x25519`, `sntrup761x25519`, `curve25519`…)
  suivi d'un repère « Post-quantique » (vert) ou « Non post-quantique » (orange).
- **Bibliothèques** (russh 0.66.1, Apache-2.0) : ML-KEM vient de `ml-kem` 0.3 (RustCrypto,
  Apache-2.0 OR MIT, feature par défaut `kex-mlkem` de russh) ; sntrup761 vient de
  `sntrup-kem` **0.1.0-rc.0** (RustCrypto, MIT OR Apache-2.0, feature `kex-sntrup` activée
  par SSHRUST). Cette dernière est une **version candidate**, épinglée par russh, et à notre connaissance aucune
  des deux n'a d'audit indépendant publié : risque accepté grâce à la construction hybride.
- L'échange de clés strict (`kex-strict-c-v00@openssh.com`, la parade à l'attaque Terrapin)
  reste proposé.

Hors périmètre : clés d'hôte et signatures post-quantiques (ML-DSA) ; elles protègent la
connexion au moment où elle se fait, pas un trafic enregistré, et les serveurs ne les
proposent pas encore.

Tests : `post_quantum_kex_comes_first` (ordre, aucun SHA-1, strict kex, chaque nom connu de
russh) ; `tests/kex_pq.rs`, sans Docker, contre un serveur russh local : ML-KEM et sntrup
négociés, l'ordre du client l'emporte sur un serveur qui préfère curve25519, un serveur
classique reste joignable et est signalé ; `key_exchange_is_post_quantum` (Docker) : le
serveur de test négocie `sntrup761x25519-sha512` (OpenSSH 9.2 de Debian) ou
`mlkem768x25519-sha256` (image OpenSSH 10.3).

## Journaux de session (20) — 2026-12-15

Menace : le journal est **une copie sur disque, en clair, de tout ce que le serveur
affiche**. Il peut contenir des secrets affichés à l’écran (mot de passe imprimé par un
script, clé, jeton, configuration). Les mots de passe tapés à une invite ne sont pas
journalisés, car le serveur ne les renvoie pas ; tout le reste de ce qui est tapé est renvoyé
par le serveur, donc journalisé.

Code : `crates/terminal/src/log_text.rs` (extraction du texte), `crates/app/src/session_log.rs`
(fichiers), `crates/app/src/session.rs` (copie de la sortie).

- **Désactivé par défaut** : un interrupteur global (Réglages › Journaux) et un par hôte
  (formulaire d’hôte). Un avertissement visible explique le risque aux deux endroits.
- **Fichiers en `0600`, dossiers créés en `0700`** (Linux, macOS). Un dossier existant choisi
  par l’utilisateur garde ses droits. Sous Windows, les fichiers héritent des droits du profil
  de l’utilisateur. **Les journaux ne sont pas chiffrés** (possible plus tard).
- **Le nom du fichier ne sort jamais du dossier** : les variables (`{host}`, `{user}`…) et le
  modèle sont nettoyés (`/`, `\`, `:`, `..` et caractères de contrôle remplacés).
- **Texte brut seulement** : toutes les séquences d’échappement (couleurs, titres, liens
  OSC 8, demandes de presse-papiers…) sont retirées par le décodeur `vte` d’alacritty ; une
  application plein écran (vim, htop, less) est remplacée par une ligne. Un journal affiché
  dans un terminal (`cat`) ne peut pas lui envoyer de séquences.
- **Ne ralentit jamais la session** : les octets passent à un fil dédié par une file bornée à
  32 Mio d’octets en attente (la mémoire ne peut pas grossir sans limite), sans attente ; si le disque ne suit pas, les octets manquants sont comptés et le journal le
  dit (`[N octets perdus…]`). Une erreur d’écriture (disque plein) arrête le journal, pas la
  session.
- **Rotation sans suppression** : au-delà de la taille choisie, la suite va dans
  `nom.2.log`, `nom.3.log`… ; SSHRUST ne supprime jamais un journal.

Tests : `log_text::tests` (séquences, UTF-8 coupé entre paquets, corrections, plein écran,
ligne sans fin), `session_log::tests` (noms, 0600 / 0700, reconnexion, rotation, file
pleine), `tests/log_docker.rs` (vraie session : aucun octet ESC, 0600 ; flot de 20 Mo avec
et sans journal).

## Saisie partagée dans les volets (21) — 2026-12-15

Menace : une commande tapée dans un volet s’exécute aussi sur tous les autres serveurs (par
exemple un `reboot` destiné à une seule machine), parce qu’on a oublié que la saisie partagée
était active.

Code : `crates/app/src/panes.rs` (`broadcast_targets`, `broadcast_key`, `broadcast_paste`).

- **Désactivée au lancement**, jamais enregistrée dans les réglages ; elle ne s’active qu’avec
  au moins deux volets et **s’arrête d’elle-même** dès qu’il n’en reste qu’un.
- **Toujours visible** : tant qu’elle est active, un bandeau rouge dans la barre d’onglets
  indique combien de volets reçoivent la saisie, avec un bouton « Arrêter », et chaque volet a
  un cadre rouge. Rien ne les masque.
- **Seulement les touches tapées et les collages** : les raccourcis (copier, défiler, chercher,
  raccourcis de l’application), les snippets, la barre de boutons et la fenêtre des snippets
  (Ctrl+Maj+S, « ⋯ ») restent envoyés à une seule session. La souris reste locale.
- **Chaque terminal encode ses touches** (mode curseur applicatif de vim, collage encadré) : les
  octets d’une session ne sont pas recopiés tels quels dans une autre.
- Seules les sessions **connectées** et **affichées dans un volet** reçoivent la saisie ; une
  session cachée dans un onglet jamais.

Tests : `panes::tests` (désactivée au départ, cibles, encodage propre à chaque terminal, arrêt
sous deux volets) et `crates/app/tests/panes_docker.rs` (une commande tapée une fois arrive
dans quatre vraies sessions).

## Actions à la connexion (23) — 2026-12-16

Code : `crates/app/src/logon.rs` (`LogonRun`), `crates/core/src/hosts.rs` (`LogonAction`),
`crates/vault/src/lib.rs` (`action_secrets`).

Menace : une action envoie un secret (un mot de passe `enable`, par exemple) au mauvais
endroit : dans une autre session, avant l’invite attendue, ou en clair dans un fichier.

- **Aucun secret dans `hosts.toml`** : une action dit seulement « envoyer le secret de l’action
  N ». Le secret est dans le trousseau chiffré (`[[action_secrets]]` dans le fichier age, par
  identifiant d’action), ou demandé dans une invite masquée (« Mémoriser pour cette session »
  le garde en mémoire, effacé au verrouillage). Dupliquer un hôte donne de nouveaux identifiants
  à ses actions : la copie ne reprend jamais le secret de l’original. Le secret d’une action
  supprimée est retiré du trousseau (au prochain enregistrement d’un hôte ou d’un dossier,
  trousseau ouvert).
- **Envoyé à sa session seulement**, après la vérification de la clé d’hôte comme pour toute
  connexion, et seulement une fois le texte attendu apparu. La saisie partagée, les autres
  volets et les autres onglets ne le reçoivent jamais.
- **L’écho ne peut pas déclencher l’action suivante** : le texte n’est cherché que dans ce que
  le serveur affiche après le dernier envoi, et la ligne de cet envoi (son écho) est ignorée
  jusqu’à son saut de ligne. Une commande qui contient `Password:` ne libère donc jamais le
  secret d’elle-même.
- **Bornes** : 16 actions au plus, un délai de 1 à 120 s par action (une valeur modifiée à la
  main est ramenée dans ces bornes), un texte attendu de 256 caractères au plus, des
  expressions régulières de taille limitée. Un texte jamais vu à temps arrête la chaîne avec un
  message dans le terminal ; plus rien n’est envoyé.
- **Limites** : un serveur auquel on s’est connecté peut toujours afficher le texte attendu pour
  obtenir le secret ; c’est le principe de la fonction, donc ne mettre de secret que sur des
  hôtes de confiance. Les octets envoyés passent par russh, dont les tampons ne sont pas effacés
  (même limite que les mots de passe). Une version plus ancienne de SSHRUST ouvre un trousseau
  qui contient des secrets d’action, mais les perd si elle l’enregistre.

Tests : `logon::tests` (écho ignoré, ancienne invite ignorée, délai, regex, secret demandé une
fois et envoyé à sa seule session, annulation et arrêt), `hosts::tests` (identifiants,
héritage, copie), tests du coffre (stockage séparé, ancien trousseau) et
`crates/app/tests/logon_docker.rs` (deux actions sur une vraie session, secret jamais affiché,
texte jamais vu qui arrête la chaîne).

## Telnet (24a) — 2026-12-16, à relire

Code : `crates/core/src/telnet.rs` (codec), `crates/app/src/session.rs` (`run_telnet`),
`crates/core/src/hosts.rs` (`Protocol`).

Menace : Telnet envoie tout **en clair**, mots de passe compris, et n’authentifie rien :
n’importe qui sur le chemin peut lire et modifier le trafic. SSHRUST ne le propose que pour les
équipements qui ne connaissent pas SSH, et ne le fait jamais passer pour une session protégée.

- **Avertissement impossible à masquer** : pastille rouge « Telnet · non chiffré » dans
  l’en-tête de session, dans la barre d’état et sur la carte de l’hôte, plus un encadré rouge
  dans le formulaire. Aucun réglage ne les retire.
- **Rien de SSH n’est simulé** : ni clé d’hôte, ni authentification SSH, ni SFTP, tunnels ou
  rebonds (un rebond hérité d’un dossier est ignoré, jamais utilisé pour joindre
  l’équipement). Le formulaire masque ces sections ; demander SFTP ou un tunnel pour un hôte
  Telnet est refusé.
- **Aucun secret enregistré** : l’identifiant et le mot de passe se tapent dans le terminal.
  Une action à la connexion qui envoie un secret le demande **à chaque fois** : le trousseau et
  « Mémoriser pour cette session » ne servent jamais pour une session Telnet, même si la même
  action a déjà un secret enregistré, et l’invite rappelle que le secret passera en clair.
- **Pas de reconnexion automatique** : seulement le bouton « Reconnecter », pour que rien ne se
  reconnecte en clair tout seul.
- **Négociation minimale** (RFC 854, NAWS RFC 1073, type de terminal RFC 1091) : le client
  n’accepte du serveur que ECHO et SUPPRESS-GO-AHEAD et ne propose que NAWS, TERMINAL-TYPE
  (`XTERM-256COLOR`) et SUPPRESS-GO-AHEAD ; toute autre option est refusée. Il ne répond qu’à un
  changement d’état (pas de boucle de négociation), garde au plus 1 Kio d’une
  sous-négociation et double l’octet 255 dans ce qu’il envoie. Module pur, testé.
- **Limites** : le journal de session, s’il est activé, enregistre la session Telnet comme une
  session SSH (les mots de passe n’y sont pas tant que le serveur ne les affiche pas). Un
  serveur, ou quelqu’un sur le chemin, peut afficher le texte attendu d’une action pour obtenir
  son secret : en Telnet, celui-ci se lit aussi sur le réseau, d’où l’invite à chaque fois.

Tests : `telnet::tests` (négociation, échappement, `CR NUL`, sous-négociation trop longue),
`chain::tests::a_telnet_host_opens_directly_and_refuses_sftp_and_tunnels`,
`logon::tests::in_the_app::a_telnet_session_always_asks_the_secret_and_never_keeps_it`,
`tab::tests::auto_reconnect_only_after_an_unexpected_loss`, tests du formulaire et du fichier,
et `crates/app/tests/telnet_local.rs` contre un `telnetd` busybox local (connexion par deux
actions, taille de fenêtre et redimensionnement, vim, journal sans séquence d’échappement ni
mot de passe, fin normale sur `exit`).

## Port série (24b) — 2026-12-16, à relire

Code : `crates/core/src/serial.rs` (`SerialLink`), `crates/app/src/session.rs` (`run_serial`),
`crates/core/src/hosts.rs` (`Host::serial`).

Menace : une console série est un câble local, rien ne passe sur le réseau, mais elle donne un
accès administrateur à l’équipement, et le port peut être tenu ou lu par un autre programme de
l’ordinateur.

- **Bibliothèque** : `serialport` 4.10 (MPL-2.0, maintenue), compilée **sans libudev** : sous
  Linux, la liste des ports est lue dans `/sys/class/tty` (SSHRUST vérifie que le dossier
  existe, sinon la bibliothèque panique). La MPL-2.0 est une licence par fichier : SSHRUST
  utilise la crate sans la modifier, ce qui est compatible avec `MIT OR Apache-2.0`.
- **Accès exclusif** : le port est ouvert en mode exclusif (`TIOCEXCL` et `flock` sous Unix),
  un autre programme ne peut donc pas le lire ni l’écrire en même temps ; un port occupé donne
  une erreur claire. Fermer l’onglet attend les fils de lecture et d’écriture : le port est
  libre quand la session annonce sa fin (« Reconnecter » peut le rouvrir aussitôt ; le test de
  bout en bout le vérifie).
- **Mêmes règles que SSH pour le reste** : ni SFTP, ni tunnels, ni rebond (un rebond hérité est
  ignoré), pas de reconnexion automatique. Les secrets d’action peuvent venir du trousseau (le
  câble est local), contrairement à Telnet.
- **Pastille neutre** « Série · 9600 8N1 » dans l’en-tête de session, la barre d’état et la carte
  de l’hôte : les réglages de la ligne restent visibles.
- **Droits** : SSHRUST ne change jamais les droits d’un périphérique. Sous Linux, un port refusé
  donne un message qui suggère le groupe `dialout`.
- **Limites** : des réglages hors 5 à 8 bits de données ou 1 à 2 bits d’arrêt sont refusés
  (fichier modifié à la main). Le journal de session, s’il est activé, enregistre la console
  comme une session SSH. Pas testé sur du vrai matériel (adaptateurs USB, câble console Cisco),
  sous Windows (`COM`) ni sous macOS : seulement des paires de pseudo-terminaux ici.

Tests : `serial::tests` (réglages, format du fichier, port absent, port virtuel dans les deux
sens), `chain::tests::a_serial_host_opens_directly_with_its_line_settings`,
`form::tests::serial_hosts_keep_the_port_name_and_line_settings`,
`errors::tests::serial_errors_say_what_to_do` et `crates/app/tests/serial_local.rs` (la vraie
tâche de session sur une paire de pseudo-terminaux : deux sens, journal sans séquence
d’échappement, fin normale avec port rendu, port absent, câble débranché ; tourne en CI sous
Linux seulement : sous macOS, `serialport` règle le débit par l’ioctl `IOSSIOSPEED`, qui échoue
sur un pseudo-terminal, donc ces tests ne peuvent pas y tourner ; un vrai adaptateur n’est pas
concerné, mais le série sous macOS reste non testé).

## Mots de passe de serveur à la demande (25) — 2026-12-18, à relire

Code : `crates/app/src/passwords.rs` (repérage de l’invite, encodage, envoi),
`crates/core/src/hosts.rs` (`SessionPassword`), `crates/vault/src/lib.rs` (`action_secrets`).

Menace : un mot de passe tapé dans une session (`sudo`, `su`, `enable`) envoyé à la mauvaise
session, envoyé à l’insu de l’utilisateur, affiché à l’écran ou écrit en clair sur le disque.

- **Stockage** : `hosts.toml` ne garde que le nom, le texte d’invite éventuel et « appuyer sur
  Entrée » (`[[hosts.password]]` / `[[folder.password]]`). Le secret va dans le trousseau
  chiffré, dans la même liste que les secrets d’action (une seule suite d’identifiants pour les
  deux). Trousseau verrouillé : rien n’est enregistré, le mot de passe est demandé au premier
  envoi. Un hôte sans mot de passe prend ceux de son dossier le plus proche.
- **Jamais sans geste** : rien ne part tout seul. L’envoi demande Ctrl+Maj+P, le bouton « Mot
  de passe » de l’en-tête, une entrée de la palette ou un clic sur la barre de proposition. La
  barre ne fait que *proposer* (désactivable dans Réglages › Terminal).
- **Sa session seulement** : les octets vont à l’onglet où le geste a été fait, connecté, et
  seulement si le mot de passe appartient à l’hôte de cet onglet (ou à son dossier). Jamais aux
  autres volets, même avec la saisie partagée : `Tab::send_password` écrit directement, hors de
  `broadcast_key`.
- **Repérage de l’invite** (pour la barre et le raccourci) : la ligne du curseur, jusqu’au
  curseur, seulement quand la vue est en bas ; elle doit finir par `:` et contenir *password*,
  *passphrase*, *mot de passe* ou *passcode* (200 caractères au plus), ou contenir le texte
  d’invite propre à l’entrée. La proposition est écartée après un envoi ou « Ignorer », et
  revient à la ligne suivante (nouvelle invite après « Sorry, try again. »).
- **Octets envoyés** : le mot de passe sans aucun caractère de contrôle (donc ni `ESC` ni saut
  de ligne caché), puis `\r` si demandé, dans un tampon effacé après usage
  (`Command::WriteSecret`, `Zeroizing`).
- **Telnet** : le mot de passe passe en clair sur le réseau ; il est demandé à **chaque** envoi,
  jamais pris dans le trousseau ni mémorisé, et l’invite affiche l’avertissement « en clair ».
- **Limites** : SSHRUST ne peut pas savoir si le serveur affiche ce qui est tapé ; si c’est le
  cas (une fausse invite affichée par un programme), le mot de passe apparaît à l’écran. Un
  serveur peut afficher une invite exprès : il obtient alors une *proposition*, jamais le mot
  de passe sans clic. Le repérage ignore une invite dessinée par des déplacements du curseur
  qui le laissent ailleurs. Une copie du mot de passe vit dans les tampons de russh jusqu’à
  l’envoi (voir « Limites connues »).

Tests : `passwords::tests` (invites reconnues sans fausse alerte, choix de la proposition,
encodage, édition dans le formulaire ; dans l’app : envoi seulement après un geste et à sa
session, ni à la session d’un autre hôte ni à une session déconnectée, Telnet demande toujours
et ne garde jamais, raccourci = proposition / seul / palette / formulaire, barre désactivée),
`hosts::tests::session_passwords_share_secret_ids_and_are_inherited`, et
`crates/app/tests/passwords_docker.rs` (vraie session : `sudo -k; sudo true` avec un mauvais
puis le mot de passe enregistré, `code=0`, mot de passe ni à l’écran, ni dans le journal de
session, ni dans `hosts.toml`). Le conteneur de test n’a pas de vrai `sudo` :
`docker/sudo/fake-sudo` imite son invite et lance la commande sans privilège ; l’image Docker
de référence en a un vrai (`SUDO_ACCESS=true`), non lancée ici.

## Plugins (27a) — 2026-12-19, à relire

Code : `crates/plugin-api` (protocole), `crates/plugin` (bac à sable, manifeste, accords,
stockage, fil dédié), `crates/app/src/plugins.rs` et `plugin_view.rs` (interface). Guide des
auteurs : [plugins.fr.md](plugins.fr.md). Installation depuis GitHub, signatures et plugins
officiels : voir la section suivante (27b).

Menaces : un plugin qui lit des secrets, touche aux fichiers ou au réseau, fige ou remplit
l’app, ou imite une page de SSHRUST pour faire taper un mot de passe.

- **Bac à sable** : un plugin est un module WebAssembly exécuté par l’interpréteur `wasmi`. Un
  module avec **le moindre import** est refusé : il n’a aucune fonction à appeler hors de
  lui-même (ni fichier, ni réseau, ni horloge, ni hasard, ni processus). Refusés aussi : une
  fonction de démarrage, plusieurs mémoires, un module de plus de 32 Mo ; SIMD et mémoire
  64 bits ne sont pas compilés.
- **Machine à messages** : SSHRUST envoie un événement, le plugin répond par une page *décrite*
  en JSON et des demandes. SSHRUST vérifie chaque demande contre les permissions accordées puis
  l’exécute lui-même ; une demande refusée est répondue « refusée » au plugin et affichée sur sa
  page.
- **Limites** (en dépasser une arrête le plugin, raison affichée sur sa page) : 64 Mio de
  mémoire, compteur de calcul d’environ 1 s par événement sur un Raspberry Pi 5 (boucle sans
  fin arrêtée en 0,77 s), 4 Mio par message, pages de 5 000 éléments / 32 niveaux / 64 Kio par
  texte, 64 demandes par réponse, 32 événements enchaînés. Chaque plugin tourne dans son propre
  fil : un plugin occupé ne fige pas l’interface.
- **Permissions (0.1)** : `hosts.read` (identifiant, nom, adresse, port, utilisateur, dossier,
  protocole : **jamais** un secret, un chemin de clé, une méthode d’authentification ni une
  empreinte) et `storage` (1 Mio, son propre fichier JSON en 0600). Rien d’autre en 0.1 : ni
  session, ni trousseau, ni réseau.
- **Accord** : un nouveau plugin ne tourne pas. L’utilisateur l’autorise sur la page
  Plugins, avec un interrupteur par permission et un encadré rouge « non officiel, SSHRUST n’en
  est pas responsable ». L’accord est gardé dans `plugins.toml` (0600, à côté de `hosts.toml`)
  **avec le SHA-256 de `plugin.wasm`** : un fichier modifié arrête le plugin jusqu’à un nouvel
  accord, et le fichier est relu et son empreinte revérifiée juste avant le chargement. Une
  permission retirée par l’utilisateur n’est pas redemandée ; une nouvelle permission demandée
  par le plugin exige un nouvel accord. Un plugin peut être désactivé ou oublié.
- **Contre l’imitation** : les sections de plugin sont sous un libellé « PLUGINS » dans la barre
  latérale (2 par plugin au plus) ; les noms des pages de SSHRUST et des mots comme Coffre /
  Trousseau / Mot de passe sont réservés (casse et accents ignorés) pour les noms de plugin et
  les titres de section ; chaque page de plugin a un en-tête dessiné par SSHRUST, hors de la
  zone du plugin, qu’il ne peut pas masquer : nom, version, « Plugin non officiel », auteur,
  « SSHRUST n’en est pas responsable », lien vers ses réglages. La barre d’état dit que le
  plugin ne voit aucun secret. Il n’y a **pas de champ de mot de passe** en 0.1.
- **Limites** : un plugin peut encore dessiner une fausse boîte de dialogue *dans* sa page
  (l’en-tête reste au-dessus). La limite de calcul est comptée en instructions : sur un
  ordinateur plus rapide, un plugin calcule plus longtemps par événement, jusqu’à environ une
  seconde du travail du Pi. La mémoire utilisée par `wasmi` lui-même pour charger un module
  n’est pas comptée dans les 64 Mio (bornée par la limite de 32 Mo du module). Un plugin
  copié à la main n’est jamais officiel et rien ne prouve qui l’a écrit.

Tests : `crates/plugin/tests/runtime.rs` (10 modules WAT écrits à la main : imports, fonction
de démarrage, boucle et récursion sans fin, mémoire, réponses invalides, pages trop grandes),
`tests/worker.rs` (demandes accordées et refusées, boucle de demandes), tests unitaires du
manifeste (noms réservés), des accords (empreinte, permissions) et du stockage,
`plugins::tests` dans l’app, et `tests/example.rs` (le vrai plugin d’exemple compilé depuis
Rust : page, hôtes, stockage gardé entre deux lancements, tout refusé sans permission ;
`--ignored`, demande la cible `wasm32-unknown-unknown`).

## Plugins depuis GitHub et plugins officiels (27b) — 2026-12-23, à relire

Code : `crates/plugin/src/package.rs` (release, signatures, installation), `official.rs`
(liste officielle), `crates/app/src/plugin_install.rs` (téléchargement), `plugins.rs`
(vérifications, mises à jour). Menaces : un paquet falsifié ou échangé, un plugin repris par
quelqu’un d’autre, une vieille version vulnérable remise, un plugin communautaire qui se fait
passer pour officiel.

- **Paquets signés** : une release contient `<id>-<version>.wasm`, `<id>-<version>.toml` et un
  `.minisig` minisign pour chacun. Chaque signature est vérifiée (`minisign-verify`, pas de
  cryptographie maison) et son commentaire de confiance doit nommer le fichier
  (`file:<nom>`) : un fichier renommé est refusé. Le manifeste doit avoir l’id et la version de
  la release. Tout est téléchargé **en mémoire** ; rien n’est écrit avant l’accord de
  l’utilisateur sur la carte de confirmation (clé, permissions, origine). L’installation écrit un
  dossier temporaire complet, puis le renomme.
- **Clé d’auteur retenue (confiance à la première utilisation)** : la `public_key` du manifeste
  est retenue dans `plugins.toml` à la première installation ; une release signée par une autre
  clé est refusée, comme une clé d’hôte changée. La changer = désinstaller puis réinstaller. Une
  version qui n’est pas plus récente est refusée (pas de retour en arrière silencieux) ; la
  version précédente est gardée pour un retour volontaire. Un id déjà installé depuis un autre
  dépôt, ou copié à la main, est refusé.
- **Plugins officiels** : une clé « plugins », distincte de celle des mises à jour de l’app, signe
  la liste `official.toml` (release de `hermash-git/sshrust-plugins`). Un plugin n’est officiel
  que si son dépôt est listé **et** si son paquet est signé par la clé « plugins » (la clé du
  manifeste est alors ignorée) : reprendre un dépôt listé ne suffit pas pour livrer un paquet
  « officiel ». L’id d’un plugin officiel est réservé à son dépôt.
- **Catalogue des plugins officiels** [0.4.1] : `catalog.toml`, dans la même release, donne le nom
  et la description affichés pour chaque plugin listé. Il est signé par la clé « plugins » avec
  son propre nom de fichier dans le commentaire de confiance (une signature d’`official.toml` ne
  passe pas pour lui), gardé sur le disque en 0600 et revérifié à la lecture. Il ne sert qu’à
  l’affichage : il ne rend jamais un plugin officiel et n’installe rien ; « Installer » passe par
  la confirmation et les contrôles habituels. Une entrée avec un id invalide, un texte vide ou
  trop long (64 / 300 caractères) ou un caractère de contrôle est écartée. La liste ignore
  désormais un champ inconnu au premier niveau (les entrées restent strictes), pour s’enrichir
  sans casser les versions publiées ; signature et `serial` sont vérifiés comme avant.
- **Retrait d’une version** : la liste peut retirer des versions (`[[revoked]]`) : elles ne
  s’installent plus et ne se lancent plus. La liste porte un `serial` ; une liste plus ancienne
  que celle gardée est refusée, pour qu’une vieille liste ne remette pas une version retirée. La
  dernière liste valide est gardée sur le disque (0600, avec sa signature, revérifiée à la
  lecture) : les pastilles restent justes hors ligne.
- **Mises à jour** : vérifiées au démarrage au plus une fois par jour (selon le réglage des mises
  à jour de l’app) ou à la demande ; installer une mise à jour passe par la même confirmation, et
  une permission **nouvelle** est redemandée. Un plugin officiel tourne toujours dans le bac à
  sable avec les seules permissions accordées.
- **Surcharge d’essai** : `SSHRUST_GITHUB_API` (seul moyen d’utiliser `http`) et
  `SSHRUST_PLUGINS_KEY`, honorée **seulement** avec `SSHRUST_GITHUB_API` ; jamais face au vrai
  GitHub.
- **Limites** : la première installation fait confiance à la clé trouvée (comme la première
  connexion à un hôte). Si la clé « plugins » fuit, tous les plugins officiels sont exposés
  jusqu’à ce que l’app intègre une nouvelle clé ; la liste des retraits limite les dégâts. GitHub
  permet 60 requêtes anonymes par heure (une par plugin et par vérification). La clé « plugins »
  est `53C54BDDA676E364` (minisign, Ed25519), créée sur le poste du mainteneur ; sa clé secrète
  n’entre jamais dans le dépôt. Pas encore essayé avec le vrai GitHub, ni sous Windows (renommage d’un dossier
  ouvert).

Tests : `crates/plugin/tests/package.rs` (signature falsifiée, fichier renommé, autre clé
d’auteur, version non plus récente, release et manifeste différents, clé absente, chemin hors du
dossier des plugins, liste officielle signée / nommée / jamais en arrière, release officielle
signée par la clé « plugins »), `plugins::tests` (installation, mise à jour, retour,
désinstallation ; officiel, réservé, retiré, vérification des mises à jour),
`tests/example.rs` (le modèle de plugin compilé et lancé).

## Docker pour les plugins, côté SSHRUST (28a) — 2026-12-23, à relire

Code : `crates/core/src/docker.rs` (HTTP sur un canal `direct-streamlocal`), `crates/app/src/docker_link.rs`
(une connexion par hôte), `plugin_docker.rs` (demandes des plugins), permission `docker` dans
`crates/plugin`. Menaces : un plugin qui joint un serveur qu’on ne lui a pas donné, qui fait
surgir des invites ou atteint un secret, qui noie l’app.

- **Par hôte, jamais global** : la permission `docker` seule ne permet rien ; chaque hôte est coché
  à la main dans la carte du plugin, qui dit tel quel que l’accès Docker est un accès root. Le fil
  du plugin vérifie la permission et l’hôte avant que rien ne sorte ; retirer la permission oublie
  les hôtes ; un hôte ne peut pas être coché sans la permission.
- **SSHRUST ouvre la connexion** : même parcours qu’un onglet (clé d’hôte confirmée ou bloquée,
  secret du trousseau ou invite, rebonds). Le plugin n’envoie qu’une méthode, un chemin et un corps
  JSON : jamais une commande, une adresse ni un secret. Une nouvelle connexion ne démarre que si la
  page ou la fenêtre du plugin est affichée ; sinon la demande échoue sans invite.
- **Demandes vérifiées** : méthodes permises, chemin qui commence par `/`, ASCII imprimable, aucun
  segment `..`, 2 048 caractères, corps de 1 Mio. Réponses bornées (512 Kio), flux regroupés et
  plafonnés (64 Kio par 250 ms, le reste compté comme sauté), 16 demandes et 4 flux par plugin.
  Une réponse destinée à un ancien lancement du plugin est jetée.
- **Limites** : le socket est `/var/run/docker.sock` (surcharge d’essai `SSHRUST_DOCKER_SOCKET`).
  Un serveur avec `AllowStreamLocalForwarding no`, ou un utilisateur sans accès au socket, reçoit
  une erreur pour l’instant (repli sur la commande `docker` en 28c). Vérifié seulement contre un
  faux démon à travers l’OpenSSH de test, jamais contre un vrai Docker.

Tests : `docker::tests` (vérification des demandes, chaque découpage HTTP, journaux multiplexés),
`crates/core/tests/docker_api.rs` et `crates/app/tests/docker_link.rs` (faux démon à travers le
sshd de test : appel, réponse en morceaux, journaux suivis avec un caractère UTF-8 coupé,
annulation, identifiant en double, socket absent), `worker::docker_requests_go_out_only_for_ticked_hosts`,
`approvals::docker_hosts_are_chosen_one_by_one_and_follow_the_permission`.

## Docker compose et shell dans un conteneur (28c-2) — 2026-12-24, à relire

- **`docker compose` (API 0.3) est une liste fermée :** `ls`, `up -d`, `down`, `restart`, `pull`. Le plugin ne donne que l’action, le projet et ses fichiers compose ; il n’écrit jamais de ligne de commande. SSHRUST vérifie le nom du projet (`[a-z0-9][a-z0-9_-]*`, 128 caractères), les fichiers (chemins absolus, sans caractère de contrôle, 8 au plus), puis **protège chaque argument** (`'…'`, un `'` devenant `'\''`) et lance `docker compose …` sur la connexion Docker de l’hôte, par `sudo` exactement comme le dit le chemin de 28c-1 (mot de passe sur l’entrée standard, jamais dans la commande). Un nom piégé comme `; rm -rf /` est refusé avant que rien n’arrive au serveur (testé). Sortie : 512 Kio au plus pour la sortie standard et pour la sortie d’erreur, 15 minutes au plus ; une commande qui échoue n’est pas une erreur, son code de sortie et sa sortie d’erreur reviennent au plugin.
- **« Shell dans le conteneur » (`docker_shell`, API 0.3) :** le plugin ne fait que demander. SSHRUST vérifie le nom du conteneur (`[A-Za-z0-9][A-Za-z0-9_.-]*`), refuse si la page du plugin n’est pas affichée ou si une autre fenêtre est ouverte, puis affiche **sa propre confirmation** (« Ouvrir un shell dans « web » sur docker ? », avec le nom du plugin). Seulement après « Ouvrir le shell », il ouvre un **onglet terminal normal** par le parcours habituel (clé d’hôte, secret, rebonds), dont le PTY lance `docker exec -it '<conteneur>' sh -c 'command -v bash … && exec bash || exec sh'` au lieu du shell de connexion. **Le plugin ne voit pas ce terminal** (rien de ce qui y est tapé ou affiché ne lui revient). Sur un chemin par sudo, la commande commence par `sudo` tout court : sudo demande son mot de passe **dans le terminal**, et la barre des mots de passe de l’étape 25 peut le taper ; SSHRUST ne le tape jamais pour le plugin. Une reconnexion relance la commande. Annuler l’invite de secret de l’hôte oublie l’onglet en attente : une connexion suivante ne devient pas un shell de conteneur.
- **Outils de test seulement :** le faux `docker` répond aussi à `compose ls/up/down/restart/pull` et `exec -it` (refusé sans terminal, comme le vrai) et note les arguments reçus (`run/fakedocker-calls.log`), ce qui prouve qu’un chemin avec une apostrophe et des espaces arrive en UN argument. Non vérifié : un vrai Docker et un vrai `docker compose`.

## Repli Docker et sudo (28c-1) — 2026-12-23, à relire

- **Chemin choisi une fois par connexion, avant toute demande :** le socket (`direct-streamlocal`) ; si le serveur le refuse, `docker system dial-stdio` lancé par SSH (Docker 18.09+), qui fait passer **la même API** par l’entrée et la sortie standard : les demandes du plugin sont vérifiées exactement comme avant ; si le démon refuse l’utilisateur (`permission denied`), `sudo -n docker system dial-stdio` (seulement sans mot de passe) ; si sudo veut un mot de passe, SSHRUST demande.
- **Le plugin ne choisit jamais le chemin et ne voit jamais le mot de passe.** La question « Utiliser sudo pour Docker ? » est une fenêtre de SSHRUST (encadré rouge : accès root, mot de passe pour cette connexion seulement, Annuler = Docker sans sudo) ; 3 mots de passe au plus par connexion ; sans réponse en 5 minutes = sans sudo. Un mot de passe enregistré de l’hôte (étape 25) s’utilise d’un clic, seulement s’il est connu sans invite (mémorisé ou trousseau ouvert).
- **Le mot de passe :** `Zeroizing`, écrit en première ligne de `sudo -k -S -p '' docker system dial-stdio`, puis la requête HTTP. `-k` : sudo lit toujours le mot de passe, qui n’est donc jamais remis à Docker comme octets de requête (avec un horodatage sudo en cours, la ligne arriverait sinon au démon). Il est gardé en mémoire **pour la connexion** (chaque requête relance sudo ; une authentification sudo par requête dans les journaux du serveur) et oublié avec elle ; « Mémoriser pour cette session » le garde jusqu’au verrouillage du trousseau, jamais sur le disque, jamais dans le coffre. Le `Debug` du chemin et de la réponse le masque. Même limite que pour tout mot de passe : russh copie les octets dans ses propres tampons (non effacés).
- **Les erreurs** de `docker` et de `sudo` sont classées d’après leur sortie d’erreur (première ligne, 300 caractères au plus, 4 Kio lus) : mot de passe nécessaire, mot de passe refusé, permission refusée, pas de `dial-stdio`, autre.
- **Outils de test seulement** (jamais distribués) : faux `docker` (`docker/docker/fake-docker`, `dial-stdio` vers le faux démon, mode « denied ») et faux `sudo` (`-n`, `-k`, `-S`, `-p`). Non vérifié : un vrai Docker, un vrai sudo (PAM, `requiretty`, `timestamp_type`).

## Fichiers compose modifiés par un plugin (33) — 2026-12-26, à relire

Code : `crates/core/src/stack_file.rs` (lecture et écriture), `crates/app/src/stacks.rs` (fichiers permis), `docker_cli.rs` (`config`, `draft`, options). Menaces : un plugin qui atteint un autre fichier du serveur, un fichier perdu ou à moitié écrit, un secret qui fuit.

- **Nouvelle permission `docker.files`, refusée tant que vous ne l’accordez pas**, en plus de `docker` et seulement sur les hôtes cochés pour Docker. Elle ajoute peu de pouvoir (l’accès Docker est déjà un accès root), mais elle dit clairement que le plugin lit le `.env`, qui contient souvent des mots de passe : ils sont donnés au plugin, qui n’a aucun réseau à lui.
- **Le plugin nomme un fichier, SSHRUST décide** : avant chaque lecture ou écriture, SSHRUST lance lui-même `docker compose ls` et n’accepte qu’un chemin absolu en `.yml` / `.yaml` donné pour ce projet, ou le `.env` à côté de l’un d’eux. Tout le reste est refusé sans toucher aux fichiers du serveur. Les projets supprimés par `down` restent permis jusqu’à la fermeture de la connexion. Limite : qui peut créer des conteneurs sur le serveur peut choisir ce que `compose ls` donne (cela vient des étiquettes des conteneurs), mais seulement avec ces noms de fichiers.
- **Chemins d’un outil en conteneur** (Dockhand, Portainer…) : le chemin donné par Docker peut n’exister que dans le conteneur de cet outil. SSHRUST lit alors lui-même la liste des conteneurs, traduit le chemin permis par les montages (sans `..`, 8 conteneurs au plus, ceux en marche d’abord) et n’ouvre le fichier que s’il en trouve un seul, sinon il refuse. Le reste du chemin et le nom du fichier restent ceux du fichier donné par Docker ; le vrai chemin est affiché dans la page. Limite : qui peut créer des conteneurs choisit les montages, donc le dossier (il est déjà root par Docker).
- **sudo pour un dossier réservé à root** : essayé d’abord sans mot de passe ; si sudo en veut un, SSHRUST le demande dans sa propre fenêtre (3 essais). Le mot de passe est vérifié avec une commande qui ne fait rien, effacé de la mémoire à la fin de la connexion, jamais donné au plugin ni écrit. « Annuler » laisse le fichier fermé. Quand les fichiers d’une stack ne sont lisibles que par sudo, ses commandes `docker compose` passent aussi par sudo, donc avec les connexions aux registres de root, pas les vôtres.
- **Commandes fixes** : les scripts sont ceux de SSHRUST, arguments protégés, contenu sur l’entrée standard. Fichiers ordinaires seulement, UTF-8, 60 Kio au plus. Essai avec l’utilisateur, puis par le chemin sudo de Docker (ou `sudo -n`). La première ligne de l’entrée doit être un repère : un mot de passe que sudo n’a pas demandé ne finit jamais dans un fichier ; il est aussi retiré de toute sortie.
- **Jamais d’écrasement silencieux** : une écriture porte le SHA-256 du texte lu ; si le fichier est différent sur le serveur, rien n’est écrit et le plugin est prévenu. Le nouveau texte est d’abord copié en entier dans un fichier temporaire et compté, l’ancien est mis de côté, puis le fichier est écrit sur place (propriétaire, droits et liens gardés). Si cette dernière étape échoue, l’ancien texte est remis, ou son emplacement est donné. Un nouveau `.env` est créé avec les droits 600. Limite : un changement fait par quelqu’un d’autre dans le court instant entre le contrôle et l’écriture (un échange avec le serveur) n’est pas vu.
- **Vérifier un brouillon** (`compose config -q`) passe le texte sur l’entrée standard et n’écrit rien ; la sortie ne contient que les erreurs, pas le fichier résolu.
- **Affichage** : le plugin Docker masque les valeurs du `.env` jusqu’à votre demande et ne reprend jamais une valeur dans un message. L’historique d’annulation et le texte restent en mémoire seulement, pour 8 éditeurs au plus.

Tests : `stack_file` (sur place, conflit, droits, fichiers refusés, sudo, mot de passe jamais dans un fichier) et `docker_link::{a_stack_is_read_checked_saved_and_deployed_live, stacks_of_a_tool_in_a_container_are_opened_where_they_really_are}` par le sshd de test, avec un faux `docker` et un faux `sudo`. Non vérifié : un vrai Docker, un vrai sudo, un vrai Dockhand.

## Images, volumes et réseaux dans le plugin Docker (34) — 2026-12-26, à relire

- **POST suivi** (`docker_stream` avec `post`, API 0.5) : même permission, mêmes hôtes cochés, même vérification du chemin que toute demande Docker ; pas de corps. Annuler ferme le canal. Aucun pouvoir en plus : un plugin pouvait déjà envoyer n’importe quel POST, mais avec une réponse limitée à 512 Kio.
- **Parcourir un volume lance un conteneur sur le serveur**, car Docker n’a aucune demande pour lire un volume. Le plugin le crée par les demandes habituelles, seulement après un clic sur « Parcourir » : `busybox` ou `alpine` déjà présent (sinon le téléchargement de `busybox` est proposé, jamais lancé seul), volume monté en **lecture seule**, pas de réseau, racine en lecture seule, toutes les capacités retirées sauf `DAC_READ_SEARCH` (lire les fichiers de n’importe quel propriétaire), `no-new-privileges`, 32 processus. Il est supprimé à la fermeture ou au changement d’onglet ou d’hôte ; si SSHRUST est coupé, il s’arrête et se supprime seul après 10 minutes. Sa suppression n’emporte jamais un volume.
- **Deux commandes fixes** y tournent : lister un dossier, lire les 32 premiers Kio d’un fichier ordinaire. Le chemin est un argument à part, jamais collé dans la commande (essayé avec guillemets, `$(…)` et espaces dans un vrai busybox) ; liens et tubes ne sont pas ouverts ; un nom avec un saut de ligne ou un caractère de contrôle ne s’ouvre pas. Le contenu d’un fichier que vous ouvrez est donné au plugin.
- **Suppressions** : toujours confirmées, jamais forcées (Docker refuse ce qui sert encore), et impossibles tant que le plugin n’a pas lu quels conteneurs utilisent quoi. Les volumes sont supprimés un par un d’après la liste affichée, pas par `prune`, dont la règle change d’une version de Docker à l’autre. Limite : un volume dont la stack a été retirée par `down` paraît inutilisé ; la page le dit.
- **Jamais affichés** : les valeurs des variables d’une image, le mot de passe dans les options d’un partage réseau. Les arguments de construction écrits dans l’historique d’une image sont montrés, comme le fait `docker history`.
- **Registres** : SSHRUST n’envoie aucun identifiant ; c’est le serveur qui contacte le registre, seulement quand vous vérifiez ou téléchargez.

Tests : plugin (78) avec des réponses enregistrées, `docker_link` pour le POST suivi (1 Mo par le sshd de test). Non vérifié : un vrai Docker, un vrai registre.

## État Tailscale et hôtes proposés (29) — 2026-12-24, à relire

- **SSHRUST lance la commande, pas le plugin :** `tailscale.read` fait lancer par SSHRUST une commande fixe, `tailscale status --json`, sans aucun argument venu du plugin, sur CET ordinateur (Tailscale tourne en local ; rien ne passe par un serveur). Le programme est le premier `tailscale` trouvé dans le `PATH`, puis les emplacements habituels sous Windows et macOS (`SSHRUST_TAILSCALE` le remplace pour les essais). 10 s au plus, 8 Mio de sortie lus au plus, pas de fenêtre de console sous Windows.
- **Données filtrées :** le plugin ne reçoit que l’état, le suffixe MagicDNS et, pour chaque machine, identifiant, nom, nom MagicDNS, adresses Tailscale (8 au plus), OS, en ligne, tags ACL et dernière connexion ; chaque texte est coupé à 256 caractères, caractères de contrôle retirés (une séquence d’échappement dans un nom de machine ne passe pas, testé). Clés de nœud, adresse de connexion (`AuthURL`), utilisateurs et comptes ne sont jamais donnés (testé sur une réponse type).
- **Les hôtes sont seulement ajoutés, après une fenêtre de SSHRUST, à chaque fois :** `hosts.propose` donne une liste ; SSHRUST vérifie chaque entrée (adresse = nom DNS ou IP seulement : `-oProxyCommand=…`, espaces, `;`, chemins et séquences d’échappement refusés, testé), met de côté les adresses déjà dans la liste d’hôtes (revérifié à la confirmation), et affiche sa propre fenêtre avec les noms, adresses et tags, et le dossier de destination. Rien n’est écrit avant « Ajouter » ; « Annuler » n’ajoute rien. Un plugin ne peut ni supprimer ni modifier un hôte, et sa page doit être affichée sans autre fenêtre ouverte (un plugin en arrière-plan ne peut pas faire surgir de fenêtre).
- **Les nouveaux hôtes sont des hôtes ordinaires :** dossier au nom du plugin, authentification et utilisateur hérités de ce dossier (sinon l’utilisateur local), port 22, **sans clé d’hôte** : la première connexion affiche la confirmation habituelle. Si vous avez créé un dossier du même nom, ses réglages (rebond, utilisateur) s’appliquent aussi à ces hôtes : la fenêtre nomme le dossier.
- **Pastille :** un texte de 24 caractères au plus à côté des sections du plugin, coloré par SSHRUST ; elle est sous le séparateur « PLUGINS » comme les sections, elle ne peut donc pas passer pour une page de SSHRUST.
- **Outil d’essai seulement :** `docker/tailscale/fake-tailscale` (répond à `status --json` depuis un fichier, modes « démon injoignable » et « arrêté »). Non vérifié : un vrai Tailscale (aucun dans le conteneur de test), les emplacements Windows et macOS.

## Terminal local (30) — 2026-12-24, à relire

- **Ni réseau ni secret :** un onglet local lance un shell de CETTE machine dans un pseudo-terminal (`openpty` sous Linux et macOS, ConPTY sous Windows, par `alacritty_terminal`) ; il n’a ni hôte, ni clé d’hôte, ni mot de passe enregistré, ni action à la connexion, ni barre de boutons, ni SFTP, ni tunnel, ni rebond. Les mots de passe enregistrés et les secrets d’action ne lui sont jamais proposés.
- **Quel programme :** le réglage « Shell local » (programme puis arguments, découpés aux espaces, sans interprétation par un shell), sinon `$SHELL` en shell de connexion (`-l`) ou `/bin/sh` sous Linux, le shell de connexion de l’utilisateur sous macOS, PowerShell puis `cmd.exe` sous Windows. Il tourne avec vos droits, dans votre dossier personnel, avec `TERM=xterm-256color` ; SSHRUST n’ajoute aucun privilège.
- **Les plugins ne l’atteignent pas :** aucune demande de plugin n’ouvre, ne lit ni ne tape dans un onglet local.
- **Saisie partagée :** un onglet local dans un volet reçoit la saisie partagée comme toute session (bandeau et cadres rouges habituels).
- **Journal :** seulement avec « Journaliser toutes les sessions », dans le dossier habituel (`local-<shell>_…`, 0600) ; un shell peut afficher des données sensibles comme toute session.
- **Fin :** fermer l’onglet envoie SIGHUP au shell (Unix) et attend sa fin dans un autre fil ; `exit` affiche « Session terminée » avec « Relancer », jamais de relance automatique.
- Non vérifié : Windows (ConPTY) et macOS ont seulement été compilés, pas lancés.

## Identifiants uniques (37) — 2026-12-26, à relire

- **Défaut corrigé** (présent jusqu'à la 0.4.1) : un nouvel hôte prenait « le plus grand
  identifiant + 1 », donc parfois celui du dernier hôte supprimé. Il héritait alors de sa case dans
  l'accès Docker d'un plugin (root sur l'hôte), et de son mot de passe si l'hôte avait été supprimé
  trousseau fermé.
- Les nouveaux hôtes, snippets, actions et mots de passe reçoivent un identifiant au hasard entre
  2^32 et 2^53 (`rand`, générateur du fil). Un identifiant n'est pas un secret ; le hasard évite
  seulement les doublons, y compris entre deux machines. Les petits identifiants existants restent.
- Supprimer un hôte le retire de l'accès Docker de chaque plugin (ces plugins redémarrent), ferme sa
  connexion Docker et oublie ses secrets en mémoire et dans le trousseau. Trousseau fermé :
  l'identifiant attend dans `settings.toml` (`secrets_to_forget`) et le secret est oublié au
  prochain déverrouillage, sauf si l'hôte est revenu dans la liste.
- Limite : une case héritée **avant** cette version ne se distingue pas d'une case choisie.
  Vérifiez une fois les hôtes cochés dans la carte du plugin Docker.

## Dossiers et réglages hérités (22) — 2026-12-15

Code : `crates/core/src/hosts.rs` (`Folder`, `HostStore::resolve`, `first_jump_error`).

- **Aucun secret dans un dossier** : un dossier contient un nom d’utilisateur, une *méthode*
  d’authentification (mot de passe, chemin de clé ou agent), un rebond, des couleurs, des
  boutons, du surlignage et l’interrupteur de journal. Mots de passe et passphrases restent dans
  le trousseau ou sont demandés, comme avant.
- **Un rebond hérité est vérifié comme les autres** : la clé d’hôte de chaque saut est
  contrôlée (confirmation, blocage si elle a changé). Un rebond de dossier qui créerait une
  boucle, ou un hôte qui rebondirait par lui-même, est refusé à l’enregistrement du dossier ;
  un hôte n’hérite jamais de lui-même comme rebond.
- **Le journal ne fait qu’ajouter** : un hôte est journalisé si le réglage global, l’hôte ou
  l’un de ses dossiers le demande. Un hôte ne peut pas couper un journal demandé par son
  dossier (pas de moyen discret d’y échapper).
- **Les anciens fichiers s’ouvrent sans perte** : un `hosts.toml` sans dossiers s’ouvre tel
  quel ; l’ancien groupe d’import `~/.ssh/config` devient le dossier `SSH config` (sinon le
  `/` créerait un sous-dossier `~/.ssh`).

Tests : `hosts::tests` (chemins normalisés, ancien fichier enregistré sans perte, héritage où
la valeur de l’hôte l’emporte, boucles de rebond refusées, snippet supprimé retiré des barres
de dossier) et `home::tests` (réglages de dossier enregistrés, boucle refusée depuis
l’interface).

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

- Tunnels : validation (adresse IP, ports, nom), exposition, format TOML ; Docker (`tunnel_docker.rs`) : trafic dans les deux sens par -L (bannière du sshd), retour du trafic du serveur par -R (port attribué par le serveur), port local déjà pris ; tâche de l'application (`task_starts_reports_and_stops_a_tunnel`).

- `links.rs` / `engine.rs` : schémas autorisés et refusés (dont `file://` en OSC 8), ponctuation finale retirée, adresses repliées, liens OSC 8 ; Docker : `links_sent_by_the_server_are_found`.

- `crates/vault` (10) : aller-retour, suppression persistée, mauvais mot de passe, fichier
  illisible et en 0600, falsification détectée (en-tête et contenu), changement de mot de
  passe maître, refus d'écraser un coffre, `Debug` sans secret, règles du mot de passe maître.
- `locking.rs` : file d'écritures (jamais deux à la fois, rejoue l'état le plus récent),
  délai d'inactivité exact (et horloge qui recule), intervalle de vérification borné.

- `known_hosts.rs` (10) : connue / inconnue / autres types, clé changée dans le fichier en
  lecture seule, « changée » l'emporte sur « connue » sauf approbation dans le fichier de
  SSHRUST (qui fait foi), noms hachés, écriture limitée au
  fichier de SSHRUST, fichiers absents, entrée illisible = erreur, commande `ssh-keygen -R`,
  remplacement (autres hôtes conservés, sauvegarde `.old`, fichiers en lecture seule jamais
  modifiés, clé remplacée acceptée malgré l'ancienne chez OpenSSH).
- `app.rs` : confirmation du remplacement (nom exact, casse comprise, jamais vide).
- `form.rs` : confiance explicite obligatoire, clé modifiée non acceptable, migration.
- Docker (`crates/core/tests/docker.rs`) : `known_hosts_flow_unknown_then_known`,
  `known_hosts_changed_key_blocks`, mauvaise empreinte fixée,
  `agent_authentication_with_real_ssh_agent` (vrai `ssh-agent` : vide, puis `ssh-add`,
  connexion réussie, socket absente).

```bash
cargo test --workspace
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```
