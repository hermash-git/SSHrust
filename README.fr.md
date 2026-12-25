# SSHRUST

[English](README.md) · **Français**

Client SSH desktop **100 % Rust**, inspiré de Termius : simple, moderne, thème sombre ou clair.
Interface en [iced](https://iced.rs), terminal basé sur `alacritty_terminal`, SSH via `russh`, SFTP via `russh-sftp`. Pas de webview, pas de JavaScript, pas de libssh2.

> Statut : **v0.4.1** publiée (https://github.com/hermash-git/SSHrust/releases). v1 (étapes 0 à 9), v0.2 (étapes 10 à 16 : terminal avancé, tunnels, rebonds / ProxyJump, snippets et palette de commandes, sélection limitée au texte, SFTP multiple avec dossiers, mises à jour signées) et v0.3 (étapes 17 à 25 : interface en français et en anglais, surlignage de mots-clés, barre de boutons, journaux de session, volets côte à côte, dossiers imbriqués et réglages hérités, actions à la connexion, Telnet et port série, mots de passe de serveur à la demande, échange de clés post-quantique) et v0.4 (étapes 26 à 30 : plugins WebAssembly installés depuis GitHub et signés, plugins officiels Docker et Tailscale, terminal local ; 0.4.1 : plugins officiels listés et installés en un clic) terminées. Sécurité détaillée dans [docs/securite.md](docs/securite.md), écrans dans [docs/ecrans.md](docs/ecrans.md).

![Accueil](docs/captures/01-accueil.png)

| Terminal | SFTP |
|---|---|
| ![Terminal](docs/captures/03-terminal.png) | ![SFTP](docs/captures/04-sftp.png) |
| **Formulaire d'hôte** | **Réglages** |
| ![Formulaire](docs/captures/02-formulaire.png) | ![Réglages](docs/captures/06-reglages.png) |
| **Clé d'hôte inconnue** | **Clé d'hôte modifiée (bloquant)** |
| ![Clé inconnue](docs/captures/05-cle-inconnue.png) | ![Clé modifiée](docs/captures/08-cle-modifiee.png) |
| **Trousseau verrouillé** | **Trousseau** |
| ![Verrouillage](docs/captures/07-verrouillage.png) | ![Trousseau](docs/captures/11-trousseau.png) |
| **Thème clair** | |
| ![Accueil clair](docs/captures/09-accueil-clair.png) | |
| **Tunnels** | **Surlignage de mots-clés** |
| ![Tunnels](docs/captures/12-tunnels.png) | ![Surlignage de mots-clés](docs/captures/16-surlignage.png) |
| **Réglages du surlignage** | **Barre de boutons** |
| ![Réglages du surlignage](docs/captures/17-reglages-surlignage.png) | ![Barre de boutons](docs/captures/18-barre-boutons.png) |
| **Journaux de session** | **Volets côte à côte** |
| ![Journaux de session](docs/captures/19-reglages-journaux.png) | ![Volets côte à côte](docs/captures/20-volets.png) |
| **Dossiers imbriqués** | **Réglages d’un dossier** |
| ![Dossiers imbriqués](docs/captures/21-dossiers.png) | ![Réglages d’un dossier](docs/captures/22-reglages-dossier.png) |
| **Actions à la connexion** | **Telnet (non chiffré)** |
| ![Actions à la connexion](docs/captures/23-actions.png) | ![Session Telnet](docs/captures/24-telnet.png) |
| **Formulaire d’hôte Telnet** | **Console série** |
| ![Formulaire d’hôte Telnet](docs/captures/25-formulaire-telnet.png) | ![Session série](docs/captures/26-serie.png) |
| **Formulaire d’hôte série** | **Mots de passe de serveur (formulaire d’hôte)** |
| ![Formulaire d’hôte série](docs/captures/27-formulaire-serie.png) | ![Section Mots de passe du formulaire d’hôte](docs/captures/28-mots-de-passe.png) |
| **Proposition de mot de passe sur une invite sudo** | **Fenêtre des snippets (Ctrl+Maj+S)** |
| ![Barre de proposition de mot de passe](docs/captures/29-proposition-mot-de-passe.png) | ![Fenêtre des snippets](docs/captures/30-fenetre-snippets.png) |
| **Page d’un plugin (plugin d’exemple)** | **Autoriser un plugin (Réglages › Plugins)** |
| ![Page de plugin avec l’en-tête de SSHRUST](docs/captures/31-plugin.png) | ![Accord d’un plugin avec un interrupteur par permission](docs/captures/32-reglages-plugins.png) |

## Fonctionnalités

- **Hôtes** : cartes rangées dans des dossiers imbriqués (`Client/Site`) avec étiquettes colorées (prod, dev…), recherche instantanée, filtre « En ligne », menu contextuel (se connecter, SFTP, modifier, dupliquer, supprimer), import de `~/.ssh/config` (bandeau quand de nouveaux hôtes y sont détectés).
- **Dossiers et réglages hérités** : un dossier donne à ses hôtes et sous-dossiers un utilisateur, une méthode d’authentification, un rebond, une couleur, des boutons, du surlignage et un journal par défaut ; une valeur fixée sur l’hôte l’emporte. Une couleur par hôte ou dossier marque sa carte et son onglet (la production en rouge, par exemple).
- **Terminal** : onglets multiples, barre d'état (algorithmes négociés, taille), vim / htop / tmux avec la souris (Maj+clic pour sélectionner localement), couleurs 256 et vraies couleurs, historique à la molette, recherche dans l'historique (Ctrl+Maj+F, surlignage, compteur), liens cliquables (Ctrl+clic, seulement `http(s)://` et `mailto:`), sélection à la souris (double clic : mot, triple : ligne), copier-coller sûr (*bracketed paste* nettoyé).
- **Surlignage de mots-clés** : préréglages réseau, désactivés par défaut (états up / down, erreurs, avertissements, adresses IPv4 / IPv6 et MAC, noms d’interfaces Cisco, Junos et Linux) et règles personnelles (mot ou expression régulière, couleur du thème), pour toutes les sessions ou pour un hôte. Seul l'affichage change, jamais les octets reçus.
- **Authentification** : mot de passe, clé privée (avec passphrase), agent SSH (`SSH_AUTH_SOCK` ; sous Windows aussi le service « OpenSSH Authentication Agent » et Pageant).
- **Sécurité** : clé du serveur vérifiée à chaque connexion (confirmation la première fois, **blocage** si elle change, avec empreintes enregistrée et reçue côte à côte, `~/.ssh/known_hosts` lu sans jamais être modifié) ; trousseau chiffré facultatif (age) derrière un mot de passe maître ; verrouillage automatique. Échange de clés post-quantique en tête (hybride ML-KEM `mlkem768x25519-sha256`, puis `sntrup761x25519-sha512`) contre « enregistrer maintenant, déchiffrer plus tard », affiché dans la barre d’état avec un repère « Post-quantique ».
- **Fiabilité** : coupure détectée en ~45 s (keepalive), bandeau « Reconnecter », reconnexion automatique (3 essais) quand aucun mot de passe n'est à redemander.
- **Tunnels** : redirections locales (-L) et distantes (-R) enregistrées par hôte, interrupteur marche / arrêt, état, débit et connexions en direct, aperçu du trajet ; écoute sur 127.0.0.1 par défaut (0.0.0.0 seulement sur choix explicite, signalé en rouge) ; une connexion SSH dédiée par hôte, ouverte avec les mêmes vérifications (clé d'hôte, trousseau).
- **Rebonds (ProxyJump)** : un hôte peut passer par un ou plusieurs rebonds (champ « Rebond » du formulaire, import de `ProxyJump` depuis `~/.ssh/config`) ; la clé de chaque saut est vérifiée comme en direct (confirmation, blocage si elle change), chaque saut a son propre secret ; terminal, SFTP et tunnels passent par les rebonds.
- **Snippets et palette** : commandes enregistrées envoyées dans une ou plusieurs sessions (confirmation avant un envoi multiple) ; palette de commandes (Ctrl+Maj+K partout, Ctrl+K hors terminal) pour ouvrir hôtes, onglets, pages, snippets et actions au clavier, avec recherche approximative ; une fenêtre des snippets (Ctrl+Maj+S) envoie un snippet dans la session affichée.
- **Actions à la connexion** : par hôte ou par dossier, attendre un texte affiché par le serveur (mot ou regex) puis envoyer une commande ou un secret du trousseau, dans l’ordre (`terminal length 0`, `enable`…) ; jamais de secret dans `hosts.toml` ; un texte jamais vu à temps arrête la chaîne avec un message clair.
- **Telnet** pour les équipements sans SSH : pastille rouge « Telnet · non chiffré » impossible à masquer, négociation minimale (taille de fenêtre, type de terminal), aucun secret enregistré, ni SFTP, ni tunnels, ni rebond, ni reconnexion automatique.
- **Port série** (adaptateurs USB, `COM`, câbles console) : port choisi parmi ceux détectés ou tapé, débit, bits de données, parité, bits d’arrêt et contrôle de flux ; pastille neutre « Série · 9600 8N1 », accès exclusif au port, ni SFTP, ni tunnels, ni reconnexion automatique.
- **Mots de passe de serveur à la demande** : mots de passe `sudo`, `su`, `enable`… gardés dans le trousseau par hôte ou par dossier et tapés dans la session avec Ctrl+Maj+P, le bouton de l’en-tête, la palette, ou un clic quand une invite de mot de passe apparaît ; jamais envoyés sans geste ni vers une autre session.
- **Barre de boutons** : des snippets en boutons sous le terminal, une barre différente par hôte ; un clic envoie la commande dans la session affichée (Ctrl+Maj+B masque la barre) ; les boutons qui ne tiennent pas passent derrière « ⋯ ».
- **Journaux de session** (désactivés par défaut) : sortie du terminal enregistrée en texte brut, sans séquences ANSI, pour toutes les sessions ou pour les hôtes choisis ; horodatage optionnel, modèle de nom, rotation par taille (rien n’est jamais supprimé), fichiers lisibles par toi seul (`0600`). Les applications plein écran (vim, htop) ne sont pas journalisées.
- **Terminal local** : un shell de cette machine dans un onglet (Ctrl+Maj+N ou « + Terminal local »), avec le même terminal que les sessions SSH (recherche, liens, volets, snippets) ; shell choisi dans Réglages › Terminal.
- **Volets côte à côte** : la page Terminal se divise en 2 à 4 volets (Ctrl+Maj+D à droite, Ctrl+Maj+E en bas, Ctrl+Maj+X pour fermer un volet ; la session reste ouverte dans son onglet). Chaque session prend la taille de son volet ; séparateurs à déplacer, clic sur un onglet ou onglet glissé sur un volet. **Saisie partagée** (Ctrl+Maj+I) : ce qui est tapé part dans tous les volets, avec un bandeau rouge et des cadres rouges impossibles à masquer tant qu’elle est active ; toujours désactivée au lancement.
- **SFTP** : deux volets local / distant (taille, date, droits), sélection multiple (Ctrl+clic, Maj+clic), envoi et téléchargement de fichiers et de dossiers entiers avec progression, débit, temps restant, annulation et historique des transferts (≈ 250 Mo/s en local).
- **Mises à jour** : vérification au démarrage (au plus une fois par jour, désactivable) sur les releases GitHub, annonce dans la barre latérale, téléchargement puis vérification de la signature minisign avant toute installation (AppImage remplacée, installateur Windows lancé, DMG ouvert, `.deb` enregistré avec la commande à lancer).
- **Plugins** (API 0.4, instable) : des plugins WebAssembly ajoutent jusqu’à deux sections sous « PLUGINS » dans la barre latérale. Chacun tourne dans un bac à sable sans aucun accès propre (ni fichiers, ni réseau, jamais un secret), avec des limites de mémoire et de calcul ; il ne tourne qu’une fois autorisé, avec les permissions que vous choisissez, et à nouveau après toute modification de son fichier. Chaque page montre un en-tête de SSHRUST que le plugin ne peut pas masquer. Les plugins s’installent depuis leur propre dépôt GitHub (`auteur/dépôt` sur la page Plugins, toujours visible dans la barre latérale) : chaque fichier signé, rien d’écrit avant votre accord, clé de l’auteur retenue à la première installation, mises à jour annoncées au démarrage, version précédente gardée. Les plugins officiels portent une pastille verte (liste signée et clé « plugins ») ; tous les autres sont marqués non officiels. Une section s’ouvre en page ou en fenêtre au-dessus de la page en cours. Voir [docs/plugins.fr.md](docs/plugins.fr.md), l’exemple `examples/plugin-hello` et le modèle `templates/plugin`. Premier plugin officiel : **Docker** (`plugins/docker`) : conteneurs, journaux en direct, statistiques, images, volumes, réseaux et projets compose d’un serveur, et un shell dans un conteneur (après une confirmation de SSHRUST), par sa connexion SSH, rien à installer sur le serveur. Deuxième : **Tailscale** (`plugins/tailscale`, lecture seule) : les machines de votre tailnet avec leur état et leurs tags, ajoutées en hôtes après une confirmation de SSHRUST.
- **Réglages** : langue de l’interface (français, anglais, ou celle du système), thème sombre / clair, police du terminal (embarquée ou installée), taille, forme du curseur, aperçu en direct, délai de verrouillage, mot de passe maître.

## Installation

Paquets prêts à l’emploi sur la [page des releases](https://github.com/hermash-git/SSHrust/releases) : installeur Windows (NSIS `.exe`), macOS (`.dmg`, Apple Silicon, non signé : clic droit › Ouvrir au premier lancement), AppImage et `.deb` Linux. Chaque paquet est accompagné de sa signature `.minisig`. Ils sont construits par GitHub Actions (workflow « Paquets », lancement manuel ou tag `v*`).

### Construire soi-même les paquets Linux

Les paquets se construisent avec [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) :

```bash
cargo install cargo-packager --locked
```

```bash
cargo packager --release -p sshrust-app
```

Résultat dans `dist/` :

- `sshrust_0.2.0_x86_64.AppImage` : exécutable portable (`chmod +x`, puis lancer) ;
- `PKGBUILD` + `sshrust_0.2.0_x86_64.tar.gz` : paquet pour Arch / CachyOS (`cd dist && makepkg -si`).

La construction de l'AppImage télécharge linuxdeploy et appimagetool dans `~/.cache/.cargo-packager/`.

Ou directement depuis les sources :

```bash
cargo run --release -p sshrust-app
```

## Prise en main

1. Page **Hôtes** : « + Nouvel hôte » (ou « Importer ~/.ssh/config »), puis « Tester la connexion » et « Faire confiance à cette clé ».
2. « Terminal » sur la carte (ou double-clic, ou Entrée) pour ouvrir une session ; le mot de passe est demandé à la connexion, ou pris dans le trousseau. « SFTP » ouvre les fichiers.
3. Facultatif : page **Trousseau** (barre latérale) pour créer, déverrouiller ou verrouiller le trousseau chiffré, voir quels hôtes y ont un secret et les oublier.

## Raccourcis

| Action | Raccourci |
|---|---|
| Nouvel onglet (page Hôtes) / fermer l'onglet | Ctrl+Maj+T / Ctrl+Maj+W |
| Onglet suivant / précédent | Ctrl+Tab / Ctrl+Maj+Tab |
| Palette de commandes | Ctrl+Maj+K (Ctrl+K hors terminal) |
| Fenêtre des snippets (envoi dans la session affichée) | Ctrl+Maj+S |
| Terminal local | Ctrl+Maj+N |
| Verrouiller le trousseau | Ctrl+Maj+L |
| Copier / coller | Ctrl+Maj+C / Ctrl+Maj+V (ou Maj+Inser) |
| Sélectionner quand l'application capte la souris (vim, tmux, htop) | Maj + glisser |
| Rechercher dans l'historique (Entrée : plus ancien, Maj+Entrée : plus récent, Échap : fermer) | Ctrl+Maj+F |
| Ouvrir un lien dans le navigateur (souligné quand Ctrl est tenu ; Cmd sur macOS) | Ctrl + clic |
| Historique du terminal | molette, Maj+PageHaut / Maj+PageBas |
| Hôtes : choisir, se connecter, supprimer | ↑↓, Entrée, Suppr ; clic droit pour le menu |

## Fichiers

Sous Linux dans `~/.config/sshrust/`, sous Windows dans `%APPDATA%\sshrust\config\`, sous macOS dans `~/Library/Application Support/` (dossier sshrust) :

| Fichier | Contenu |
|---|---|
| `hosts.toml` | Hôtes, snippets et tunnels (aucun secret) |
| `known_hosts` | Clés d'hôtes approuvées dans SSHRUST (format OpenSSH) |
| `vault.age` | Trousseau chiffré (mots de passe, passphrases), si créé |
| `settings.toml` | Réglages |
| `plugins.toml` | Plugins autorisés : empreinte du fichier, permissions, activé ou non ; dépôt et clé d’auteur des plugins installés depuis GitHub |

Les plugins sont dans le dossier des données : `~/.local/share/sshrust/plugins/` sous Linux, `%APPDATA%\sshrust\data\plugins\` sous Windows, `~/Library/Application Support/sshrust/plugins/` sous macOS (leur stockage dans `plugin-data/` à côté).

Variables d'essai (pour ne pas toucher à la vraie configuration) : `SSHRUST_HOSTS_FILE`, `SSHRUST_SETTINGS_FILE`, `SSHRUST_SSH_CONFIG`, `SSHRUST_KNOWN_HOSTS`, `SSHRUST_SSH_KNOWN_HOSTS`, `SSHRUST_VAULT_FILE`, `SSHRUST_AUTO_LOCK_SECS`, `SSHRUST_KEEPALIVE_SECS`, `SSHRUST_PLUGINS_DIR`, `SSHRUST_PLUGIN_DATA_DIR`, `SSHRUST_GITHUB_API` (plugins depuis un serveur d’essai local ; `SSHRUST_PLUGINS_KEY` seulement avec lui).

## Développement

Prérequis : Rust ≥ 1.92 (edition 2024), Docker + Docker Compose pour le serveur de test.

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo test --workspace
```

Tests de bout en bout contre le serveur Docker local (voir [docker/README.md](docker/README.md)) :

```bash
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```

Autres outils :

- CLI SSH minimal : `cargo run -p sshrust-core --example shell -- <SHA256:…> [--key docker/test_key]` ;
- fluidité du terminal : `cargo run --release -p sshrust-app --example flood` ;
- coût du trousseau : `cargo run --release -p sshrust-vault --example kdf_timing` ;
- icône : `cargo run -p sshrust-app --example icon` ;
- plugin d’exemple et modèle de plugin (demandent `rustup target add wasm32-unknown-unknown`) : `cargo test -p sshrust-plugin --test example -- --ignored` (compile et charge aussi les plugins Docker et Tailscale) ;
- captures du README (données fictives, aucune connexion) : `SSHRUST_SCREENSHOT=docs/captures cargo run --release -p sshrust-app` (en anglais : `SSHRUST_SCREENSHOT=docs/captures/en SSHRUST_SCREENSHOT_LANG=en`).

| Dossier | Rôle |
|---|---|
| `crates/core` | SSH, sessions, known_hosts, SFTP, tunnels (sans dépendance à iced) |
| `crates/vault` | Trousseau chiffré (age) |
| `crates/terminal` | Moteur de terminal, saisie clavier, widget iced |
| `crates/app` | Application iced (écrans, thème, polices, réglages) |
| `crates/plugin-api`, `crates/plugin` | Protocole des plugins, puis bac à sable, manifeste, accords et stockage (sans dépendance à iced) |
| `crates/plugin-sdk`, `examples/plugin-hello`, `templates/plugin` | Bibliothèque pour écrire un plugin en Rust (dépendance git avec le tag de SSHRUST), plugin d’exemple, modèle de dépôt de plugin |
| `plugins/docker` | Plugin Docker officiel (publié dans son propre dépôt) |
| `plugins/tailscale` | Plugin Tailscale officiel, en lecture seule (publié dans son propre dépôt) |
| `docs/` | Spécification des écrans, document de sécurité, captures (françaises dans `docs/captures`, anglaises dans `docs/captures/en`) |
| `docker/` | Serveur SSH de test local (identifiants jetables) |

## Licence

Au choix : [MIT](LICENSE-MIT) ou [Apache-2.0](LICENSE-APACHE) (`MIT OR Apache-2.0`), comme l'essentiel de l'écosystème Rust. Polices embarquées : JetBrains Mono et Inter, sous SIL OFL 1.1 (voir `crates/app/assets/fonts/`).
