# SSHRUST — consignes pour Claude

## État actuel

- **v0.1.0 publiée le 2026-12-09** (https://github.com/hermash-git/SSHrust/releases/tag/v0.1.0 : `.exe`, AppImage, `.deb`, DMG Apple Silicon ; notes = section du `CHANGELOG.md`). Pour la suite : nouvelle section dans `CHANGELOG.md`, PR `dev` → `main`, tag `vX.Y.Z` sur `main` (le workflow crée la release en brouillon, pointer son tag sur le bon `vX.Y.Z` avant de publier).
- **v1 terminée : les 8 étapes sont validées.** Les fonctions hors v1 (voir Roadmap) ne se font que sur demande. Licence : `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`, `license.workspace`). Paquets Windows (NSIS) / macOS (DMG, Apple Silicon, non signé) / Linux construits par GitHub Actions (`.github/workflows/release.yml`, manuel ou tag `v*`) ; CI `ci.yml` (fmt, clippy, tests sans Docker) ; dépôt `origin` = github.com/hermash-git/SSHrust. Image Docker de test FIXÉE (`10.3_p1-r2-ls243@sha256:161e0b67…`). La copie de la maquette dans `~/Documents/Perso/Claude/ArtCraft/` est À GARDER.
- **Étape 9 (apparence selon la maquette FigCraft) : validée.** Aucune étape en cours. Maquette : `SSHRUST-design.figcraft` (copie lisible par l'outil FigCraft dans `~/Documents/Perso/Claude/ArtCraft/`) ; décisions : éléments hors v1 masqués, mot « trousseau » dans l'interface (code et `vault.age` inchangés), friction « retaper le nom » gardée pour la clé modifiée, terminal en 13 pt par défaut. Fait : `ui.rs` (boutons primaire/secondaire/danger/lien rayon 10, champs sur fond, `tag_tone` testé, `switch`, `segmented`, `nav_item`, `section_label`, `card`/`modal`, `logo`), `nav.rs` (barre latérale permanente 232 px, `Page { Hosts, Terminal, Sftp, Settings }` remplace `show_settings`, `set_active`/`current_page`), onglets en pilules par page, en-tête de session (36 px, compté dans `terminal_grid`), barre d'état (algorithmes via `Session::algorithms()` remplis par `Handler::kex_done` — `russh::Names` est réexporté à la racine, le module `negotiation` est privé), page Hôtes en grille de cartes (3 colonnes, filtres Tous / En ligne, bandeau d'import `ssh_config_new`), formulaire en modale à sections (`FormSection`, « Tester » ouvre « Clé du serveur »), SFTP en tableaux (`Entry::permissions`, `permissions_string`), panneau « Transferts » (`history`), Réglages (cartes de thème, `CursorChoice` → `Engine::set_default_cursor` = style par défaut d'alacritty, DECSCUSR l'emporte, aperçu en direct, raccourcis), écran de verrouillage (« Afficher », remis à masqué à chaque verrouillage), alerte de clé modifiée (`HostKeyStatus::Changed { file, recorded }` : empreintes enregistrée et reçue). Page Trousseau (`keychain.rs`, `Page::Keychain`) : état, « Verrouiller maintenant », secrets enregistrés jamais affichés (« Oublier »), lien vers Réglages › Sécurité (`Message::OpenSettingsAt`). PIÈGE corrigé : l'entrée « Trousseau » de la barre latérale déclenchait l'action du trousseau (verrouiller quand il était ouvert) → l'utilisateur croyait ne pas pouvoir y entrer ; une entrée de navigation ouvre TOUJOURS une page (test `sidebar_entry_opens_the_page…`). Captures : 11 scènes (`07-verrouillage`, `08-cle-modifiee`, `11-trousseau` ajoutées ; le clair devient 09/10).
- Étape 8 validée : `settings.rs` (`settings.toml` : thème, police, taille, délai de verrouillage ; valeurs bornées ; atomique) — PIÈGE corrigé : `open_settings` doit activer `show_settings` (test `settings_tab_opens…`), `Theme::light()` (contraste AA testé), polices système via `fontdb` mesurées (`CellMetrics::from_font_face`, `fonts::measure_family`, `font_for` qui garde les noms `'static`), `settings_view.rs` (écran Réglages : Apparence / Terminal avec aperçu / Sécurité : délai, changement du mot de passe maître après `Vault::verify_master`), `capture.rs` (`SSHRUST_SCREENSHOT=dossier` : données fictives, `window::screenshot`, PNG via `png`), icône générée (`examples/icon.rs`, aussi icône de fenêtre), empaquetage `cargo packager --release -p sshrust-app` → AppImage + PKGBUILD dans `dist/` (ignoré). PIÈGE vérifié : le gras de JetBrains Mono déclare une graisse de 558 ; demander `Weight::Bold` (700) faisait retomber cosmic-text sur une police proportionnelle → le widget demande `Weight::Semibold`.
- Étape 7 validée : cœur = `sftp.rs` (`Session::open_sftp` via `russh-sftp` 4.0 sur `channel.into_stream()`, déjà pipeliné : 16 requêtes en vol ; `Sftp { home, canonicalize, list, exists, remove, upload, download }`, blocs de 256 Kio, `Progress`, `CancelFlag`, téléchargement vers `.part` puis renommage, envoi annulé = fichier distant supprimé, erreurs traduites ; `list_local`, `remote_join`, `remote_parent`). Débit local 100 Mo : ~250 Mo/s en release. Tests : `crates/core/tests/sftp_docker.rs`. App = `sftp_session.rs` (tâche par onglet, listes pendant un transfert, progression ~10/s, confirmation d'écrasement côté serveur), `sftp_tab.rs` (deux volets, chemin modifiable, un transfert à la fois, barre de progression/débit/reste/Annuler), ouverture depuis le menu de l'hôte ou la barre de statut d'une session, `TabKind { Terminal, Sftp }` mémorisé dans `opening` pendant le parcours de connexion.
- Étape 6 validée : cœur = `CloseReason { Exited, ConnectionLost, ServerDisconnected }` dans `ShellEvent::Closed` (raison fournie par `Handler::disconnected`, appelé AVANT la libération des canaux), `ConnectOptions` (keepalive 15 s × 3 ≈ 45 s), `Session::connect_with`, PTY et shell avec `want_reply` (`Error::ChannelRefused`), `Error::is_retryable()`. Test de vraie coupure : `crates/core/tests/network_cut.rs` (`docker pause`, binaire séparé). App = bandeau superposé « Connexion perdue » (Reconnecter / Fermer), reconnexion auto seulement sans invite (coffre ouvert, mémorisé, clé non chiffrée, agent), 3 essais 2/5/10 s, jamais après `exit` ni pour un refus ; reconnexion dans le même onglet (`Tab::restart`, nouveau `SecretSlot` = nouvel abonnement) ; fermeture d'onglet propre (abonnement gardé jusqu'à l'accusé de déconnexion, 5 s max). Surcharge d'essai : `SSHRUST_KEEPALIVE_SECS`.
- Étape 5 validée (relue) : détail complet dans `docs/securite.md`. russh 0.66.1 ; cœur = `known_hosts.rs` (`KnownHosts { check, learn, replace }`, fichier SSHRUST écrit + `~/.ssh/known_hosts` en lecture seule, « changée » l'emporte sur « connue », `ssh-keygen -R` au lieu des numéros de ligne faux de russh), `HostKeyPolicy { Fingerprint, KnownHosts }` dans `Target`, `probe_host_key` (clé lue puis refusée), `Auth::Agent { socket }` ; `crates/vault` = coffre age (scrypt ~1,2 s, `SaveJob` hors fil d'interface, 0600, atomique) ; app = `locking.rs` (création, écran de verrouillage opaque, verrouillage auto 15 min + Ctrl+Maj+L, `SaveQueue`), modales clé inconnue / clé modifiée (remplacement seulement en retapant le nom). Surcharges d'essai : `SSHRUST_KNOWN_HOSTS`, `SSHRUST_SSH_KNOWN_HOSTS`, `SSHRUST_VAULT_FILE`, `SSHRUST_AUTO_LOCK_SECS`.
- Étape 4 validée : cœur = `hosts.rs` (`Host` sans secret, `HostAuth { Password, Key { path }, Agent }`, empreinte approuvée, `HostStore` TOML atomique 0600, fichier illisible jamais réécrit, `import_ssh_config` via `ssh2-config`), `probe_fingerprint` (échange de clés avec empreinte attendue vide = jamais acceptée, aucune authentification), `key_needs_passphrase`, `CONNECT_TIMEOUT` 10 s. App = `home.rs` (liste groupée, recherche, menu contextuel sous la ligne, modales), `form.rs` (validation par champ, « Tester » puis « Faire confiance » explicite, empreinte modifiée = rouge sans acceptation, changer adresse/port efface l'empreinte), `storage.rs` (`~/.config/sshrust/hosts.toml`, surcharges `SSHRUST_HOSTS_FILE` / `SSHRUST_SSH_CONFIG`), invite de secret (modale masquée, « Mémoriser pour cette session » en mémoire, oublié si la session échoue), `SecretSlot` (emplacement à usage unique, hachage par pointeur). rust-version 1.92 (rfd). Exemple d'import : `docker/ssh_config.example`.
- Reporté : notifications en bas à droite (bandeau en haut de l'accueil pour l'instant), réapprobation d'une empreinte modifiée (étape 5), agent SSH (étape 5), menu contextuel à la position du curseur.
- Étape 3 validée : `sshrust-app` = `app.rs` (coque : onglet fixe « Hôtes » + un onglet par session, accueil squelette, barre de statut, raccourcis Ctrl+Maj+T / Ctrl+Maj+W / Ctrl+Tab), `tab.rs` (moteur + état d'une session), `session.rs` (abonnement `run_with((TabId, Connection))`, ordres `Write/Resize/Close`), `ui.rs` (composants : pastille, boutons, onglet, recherche, état vide, barre de statut), `fonts.rs` (JetBrains Mono + Inter embarquées, OFL ; `CellMetrics::from_font` via `ttf-parser` = 8,4 × 18 px à 14 px), `theme.rs` (+ `Layout`, `iced_theme()`). Lancement : `cargo run -p sshrust-app [-- <SHA256:…>]` (cible de test TEMPORAIRE en argument, secrets de test par défaut). Ctrl+PageHaut/Bas volontairement non utilisés (vim). `Subscription::map` exige une fonction sans capture : les événements de session portent le `TabId`.
- Étape 2 validée : `sshrust-terminal` = `engine.rs` (alacritty_terminal headless, sans iced : `Engine { feed, resize, scroll, snapshot, take_replies, input_mode, title, start/update/clear_selection, selection_text }`, palette externe avec couleur de sélection), `input.rs` (pur : `encode_key`, `key_for_terminal`, `encode_paste`), `widget.rs` (`TerminalView` canvas + `TerminalEvent` souris/molette, indicateur de défilement). `Theme::terminal_palette()` dans l'app. Démos : `cargo run --release -p sshrust-app --example flood` (l'exemple `terminal` a été remplacé par l'application elle-même à l'étape 3). Tests Docker : `SSHRUST_TEST_FP=… cargo test -p sshrust-terminal --test vim_docker -- --ignored`. Mesures : 71 Mo/s headless, images ~11 ms (p95 12,7 ms) en 130×40.
- Étape 1 validée : `sshrust-core` expose `Session::connect(&Target, &Auth)` (mot de passe ou clé + passphrase, empreinte SHA256 vérifiée, keepalive 30 s × 3), `Session::open_shell` → `Shell { write, resize, next_event }` (`ShellEvent::Output` / `Closed { exit_status }`), erreurs `Error` en français. CLI : `cargo run -p sshrust-core --example shell -- <SHA256:…> [--key docker/test_key]`. Tests Docker : `SSHRUST_TEST_FP=… cargo test -p sshrust-core -- --include-ignored`.
- Étape 0 validée : dépôt git, workspace Cargo (`core`, `vault`, `terminal`, `app`), `theme.rs` (structure `Theme`, `Theme::dark()`, exposée par `crates/app/src/lib.rs`), fenêtre iced vide, serveur SSH de test Docker (clé de test générée, voir `docker/README.md`).
- À rediscuter : le commit `22d0d08` ne compile pas seul (dépend du suivant) .

# Mission

Construire de zéro « SSHRUST » : un client SSH desktop 100 % Rust, inspiré de Termius (simple, moderne, thème sombre puis clair).
Interdits : Tauri, webview, JavaScript, xterm.js, libssh2 / crate `ssh2`. L'interface aussi est en Rust.

# Comment travailler (obligatoire)

- Répondre en français, de façon concise et concrète.
- Travailler UNE étape de la roadmap à la fois. Ne pas passer à la suivante tant que l'utilisateur n'a pas écrit « étape validée ».
- Avant de modifier un fichier, le lire, puis faire le plus petit changement possible. Jamais de réécriture complète si un petit diff suffit. Ne rien supprimer sans le dire. Ne pas toucher à ce qui n'est pas demandé.
- Expliquer en 2 ou 3 phrases le POURQUOI des choix non évidents.
- Si une API est inconnue ou une version douteuse, le dire : les API d'iced, de russh et d'alacritty_terminal changent. Vérifier dans les sources installées (`~/.cargo/registry/src/...`) ou sur docs.rs avant d'écrire du code, ne pas deviner.
- Avant toute crate : vérifier version, licence et maintenance (`cargo info`). Ne pas ajouter de dépendance sans l'annoncer en une phrase.
- Chaque étape se termine par des tests ou une vérification manuelle lançable : donner la commande exacte et ce qu'il faut observer.
- Commits réguliers et petits, messages en anglais au format conventionnel (`feat(core): …`, `chore: …`, `docs: …`, `fix: …`). Compte GitHub : hermash-git (configuré en local dans le dépôt). Jamais de `push` ni de `reset --hard` sans demande. Branche de travail : `dev` (suit `origin/dev`) ; on ne pousse plus directement sur `main`, qui ne reçoit `dev` que par fusion ou pull request demandée.
- À chaque étape validée, mettre à jour `CLAUDE.md` (section « État actuel ») et `README.md`.
- Dire honnêtement ce qui n'a pas pu être vérifié (par exemple une fenêtre graphique).

# Pile technique (décidée)

- Interface : **iced =0.14.0** avec les features `canvas` et `tokio` (version fixée, ne pas la changer sans demander).
- Terminal : **alacritty_terminal 0.26** (Apache-2.0), `default-features = false`, en mode headless, avec un widget de dessin maison en iced (canvas). Ne pas dépendre de `iced_term`.
- SSH : **russh 0.66** (relevé de 0.60 à l'étape 5 : RUSTSEC-2026-0492/0493/0494) + **tokio** (+ `russh-sftp` plus tard). Erreurs : **thiserror 2** ; **zeroize** pour tous les secrets.
- Plus tard : `ssh2-config` (lecture de `~/.ssh/config`), `serde` + `toml`, `directories`, `tracing`, `anyhow` (application uniquement), `cargo-packager`. Presse-papiers : à trancher à l'étape 2c entre `iced::clipboard` (intégré) et `arboard`. Coffre : `age` ou `argon2` + `chacha20poly1305` à trancher à l'étape 5, avec justification, avant d'écrire du code.
- Dev-dependency seulement : `crossterm 0.29` (mode raw pour le petit CLI de test).

# Organisation du workspace Cargo

- `crates/core` : SSH, sessions, known_hosts, SFTP. AUCUNE dépendance à iced. Testable en ligne de commande.
- `crates/vault` : coffre chiffré, secrets, verrouillage.
- `crates/terminal` : moteur alacritty_terminal + saisie clavier + widget iced.
- `crates/app` : application iced (écrans, navigation, thème dans `src/theme.rs`).
- `docker/` : serveur SSH de test.
- Edition 2024, rust-version 1.92 (relevée de 1.88 à l'étape 4 pour `rfd`), `unsafe_code = "forbid"`, clippy `-D warnings`, rustfmt.
- Le code métier ne dépend jamais de l'interface ; l'interface appelle le cœur par des messages.

# Environnement de test (Docker, jamais un vrai serveur)

`docker/compose.yml` avec l'image `lscr.io/linuxserver/openssh-server` (version fixée par étiquette + empreinte sha256), port lié à `127.0.0.1:2222`, utilisateur `test`, mot de passe jetable `sshrust-test`, `PASSWORD_ACCESS=true`.
- Volume `./config:/config` : conserve les clés d'hôte, donc l'empreinte reste identique si on recrée le conteneur.
- Clé Ed25519 de test jetable `docker/test_key` (passphrase `sshrust-key-pass`), `PUBLIC_KEY_FILE=/keys/test_key.pub`. `.gitignore` : `/target`, `/docker/config/`, `/docker/test_key*`.
- `DOCKER_MODS=linuxserver/mods:universal-package-install` et `INSTALL_PACKAGES=vim|htop|tmux` pour tester le terminal (installation de quelques dizaines de secondes après le démarrage).
- Génération de la clé : `docker exec sshrust-test ssh-keygen -t ed25519 -N <passphrase> -f /tmp/test_key` puis `docker cp`.
- Les exemples de test prennent l'empreinte d'hôte en 1er argument. Une mauvaise empreinte renvoie l'erreur `HostKeyMismatch` qui contient la vraie : c'est ainsi qu'on l'obtient la première fois.

# Roadmap (taille : S quelques jours, M 1 à 2 semaines, L 2 semaines ou plus)

- **0 · Préparation (S)** : workspace, rustfmt/clippy, README, serveur Docker de test, `theme.rs` avec les jetons ci-dessous. Fini quand `cargo build` et `cargo clippy` passent et que `ssh` classique se connecte au conteneur.
- **1 · Cœur SSH sans interface (M)** : connexion par mot de passe puis par clé Ed25519 avec passphrase, shell avec PTY, redimensionnement, keepalive, erreurs claires, petit CLI interactif. Fini quand le CLI donne un shell interactif et se ferme proprement.
- **2 · Terminal (L), le plus gros risque.** 2a : grille alacritty_terminal dans iced + mesure de fluidité (si impraticable, STOP et le dire : on étudie egui). 2b : canal SSH réel branché sur le moteur, saisie clavier, redimensionnement. 2c : historique de défilement, sélection à la souris, copier-coller. Fini quand vim, htop et tmux fonctionnent dans la fenêtre iced.
- **3 · Coque (M)** : barre latérale, onglets (plusieurs sessions), composants réutilisables basés sur `theme.rs`, polices embarquées (Inter + une police mono).
- **4 · Hôtes et stockage (M)** : liste en cartes, formulaire, serde + toml, import de `~/.ssh/config`.
- **5 · Sécurité (L), à faire relire** : known_hosts avec confirmation à la première connexion et BLOCAGE si l'empreinte change ; coffre avec mot de passe maître, zeroize, verrouillage automatique ; tests unitaires obligatoires.
- **6 · Fiabilité (M)** : reconnexion automatique, détection de coupure (tester vraiment le keepalive), messages d'erreur clairs.
- **7 · SFTP basique (M)** : deux volets, envoi et téléchargement de 100 Mo sans bloquer l'interface.
- **8 · Finitions (M)** : réglages, thème clair/sombre, installeurs, README avec captures.
## v0.2 (décidée le 2026-12-09 : les quatre familles, une étape à la fois, « étape validée » entre chaque)

- **10 · Terminal avancé (M)** — 10a VALIDÉE (2026-12-09) : `mouse.rs` (pur, testé : `encode_mouse`, X10 / UTF-8 / SGR, 1000 / 1002 / 1003, molette 64/65, modificateurs), `InputMode::mouse` + `Screen::mouse_tracking` lus des `TermMode` d'alacritty, widget : `TerminalEvent::{Mouse, MouseWheel}` quand l'application demande la souris, vue en bas et Maj non tenue (Maj = sélection locale) ; test Docker `mouse_reaches_vim_tmux_and_htop` (clic réel dans vim, suivi activé par tmux et htop). PIÈGE de test : attendre l'invite du shell après vim, sinon vim jette la saisie anticipée. — 10b FAIT (en attente de validation) : `search.rs` (texte littéral échappé, casse ignorée sauf majuscule = règle d'alacritty ; toutes les correspondances listées du bas vers le haut, au plus `MAX_MATCHES` = 10 000 ; `RegexSearch` dans un `RefCell` car ses DFA ont un cache modifié même pendant `snapshot(&self)`), `Engine::{search, search_step, search_status, clear_search}` (vue centrée sur la correspondance courante), surlignage recalculé à chaque image pour la zone visible (`Palette::{search_match, search_focus, search_focus_text}` = teinte d'alerte / alerte), barre superposée en haut à droite (la grille ne change pas de taille), Entrée = plus ancien, Maj+Entrée = plus récent (modificateurs suivis par `ModifiersChanged` : le champ ne distingue pas), Échap fermé par le champ puis par l'app ; compteur mis à jour aux actions seulement (lister 10 000 lignes ≈ 28 ms en release). Tests : 10 000 lignes en moteur seul et sur Docker (`search_finds_server_output_in_ten_thousand_lines`). — 10a souris (mouse reporting X10/SGR : clic, molette, glisser ; Maj maintenue = sélection locale comme avant), 10b recherche dans l'historique (Ctrl+Maj+F, `RegexSearch` d'alacritty, surlignage, suivant / précédent), 10c liens cliquables (OSC 8 et URL détectées, Ctrl+clic ouvre le navigateur). Fini quand vim (`:set mouse=a`), tmux (`set -g mouse on`) et htop répondent à la souris, qu'une recherche trouve un mot dans 10 000 lignes et que Ctrl+clic ouvre un lien.
- **11 · Tunnels (M), sécurité à relire** : redirection locale (-L : écoute locale + canal `direct-tcpip`) et distante (-R : `tcpip_forward` + `server_channel_open_forwarded_tcpip`), écoute sur 127.0.0.1 par défaut (0.0.0.0 seulement par choix explicite et signalé), tunnels enregistrés par hôte, page Tunnels (cadre 228 de la maquette), état et débit par tunnel. Fini quand un test Docker fait passer du trafic dans un tunnel -L et un tunnel -R.
- **12 · Bastion / ProxyJump (M), sécurité à relire** : connexion à travers un ou plusieurs rebonds (`connect_stream` sur un canal `direct-tcpip`), clé d'hôte vérifiée à CHAQUE saut (mêmes règles : confirmation, blocage si changée), secret propre à chaque saut, champ « Rebond » dans le formulaire (hôtes existants), import de `ProxyJump` depuis `~/.ssh/config`. Fini quand une session et un SFTP passent par un rebond Docker et qu'une clé de rebond modifiée bloque la connexion.
- **13 · Snippets et palette de commandes (M)** : snippets enregistrés (nom, commande), envoyés dans la session active ou dans plusieurs sessions choisies (confirmation avant un envoi multiple) ; palette Ctrl+K (hôtes, onglets, pages, snippets, actions) avec recherche approximative ; cadres 224 et 229 de la maquette. Fini quand un snippet part dans deux sessions et que tout s'ouvre au clavier depuis la palette.
- Puis v0.2.0 : CHANGELOG, PR `dev` → `main`, tag.
- Toujours hors périmètre, ne PAS implémenter sans demande : MFA, synchronisation, équipe, enregistrement de sessions, monitoring, mobile, web.

# Enseignements déjà vérifiés (ne pas les redécouvrir, mais revérifier la version installée)

## russh 0.66 (crate résolue : 0.66.1 ; notes écrites en 0.60.3, revérifiées)
- 0.66 : `check_server_key(&mut self, &PublicKeyOrCertificate)` ; `.public_key()` donne la clé (celle d'un certificat d'hôte le cas échéant). `russh::keys::{check_known_hosts_path, known_host_keys_path, learn_known_hosts_path}` existent.
- `client::connect(Arc<client::Config>, (host, port), handler)`. Le trait `client::Handler` a `type Error = russh::Error` et `async fn check_server_key(&mut self, &PublicKey) -> Result<bool, Error>`. L'empreinte s'obtient avec `key.fingerprint(HashAlg::Sha256).to_string()` (format `SHA256:…`, celui de `ssh-keygen -lf`). Ne renvoyer `Ok(true)` que si elle correspond à l'empreinte attendue ; sinon mémoriser l'empreinte reçue pour construire une erreur claire. Jamais d'acceptation silencieuse.
- Mot de passe : `handle.authenticate_password(user, &str)` renvoie un `Result<AuthResult>` ; tester `.success()`. Russh copie le mot de passe dans un `String` interne non effacé : `Zeroizing` ne protège que notre copie, le noter.
- Clé : `russh::keys::load_secret_key(path, Option<&str>)` (charger la clé AVANT de se connecter, une mauvaise passphrase échoue tout de suite), puis `authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), None))`, qui renvoie `Result<AuthResult>` (vérifié en 0.60.3). `load_secret_key` lit le fichier dans un `String` interne non effacé. Mauvaise passphrase = `keys::Error::SshKey(ssh_key::Error::Crypto)` (échec du `checkint` OpenSSH) ; passphrase absente = `KeyIsEncrypted`.
- `Handler::Error` est un type associé libre (`From<russh::Error>`) : `check_server_key` renvoie directement notre `Error::HostKeyMismatch { expected, actual }`, qui ressort tel quel de `client::connect`. Les erreurs TCP arrivent en `russh::Error::IO`.
- Shell : `channel_open_session()`, `request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])`, `request_shell(false)`, `channel.data(&[u8])`, `channel.window_change(cols, rows, 0, 0)`, `channel.wait()` qui renvoie `Option<ChannelMsg>`.
- PIÈGE : le serveur envoie `Eof` AVANT `ExitStatus`. S'arrêter sur `Eof` fait perdre le code de sortie. Ne terminer que sur `Close`.
- Keepalive : `client::Config { keepalive_interval, keepalive_max }` (SSHRUST : 15 s × 3). Vérifié à l'étape 6 avec `docker pause` : le serveur gelé est détecté (`russh::Error::KeepaliveTimeout` reçu par `Handler::disconnected(DisconnectReason::Error(..))`). Messages erreurs rares de russh encore en anglais (préfixés « erreur SSH : »).
- Factoriser la connexion (transport + vérification d'empreinte) pour la partager entre mot de passe et clé.

## alacritty_terminal 0.26 (headless)
- `Term::new(Config::default(), &dimensions, VoidListener)` ; le trait `Dimensions` n'exige que `total_lines`, `screen_lines`, `columns`. `Processor::new()` puis `parser.advance(&mut term, bytes)` (chemins : `alacritty_terminal::vte::ansi::{Processor, Color, NamedColor}`).
- Lecture : `term.grid().display_iter()` (cellules visibles), `cursor.point`, `term.mode()` avec `TermMode::{APP_CURSOR, SHOW_CURSOR}`, `Flags::{INVERSE, BOLD, UNDERLINE, WIDE_CHAR, WIDE_CHAR_SPACER, HIDDEN}`.
- Défilement : `term.scroll_display(Scroll::Delta(n))` (positif = vers l'historique) et `Scroll::Bottom` ; `history_size()` ; 10 000 lignes par défaut. La ligne du curseur à l'écran vaut `cursor.line + display_offset`, et le curseur est masqué quand il sort de la zone visible.
- Le moteur reçoit une `Palette` (foreground, background, 16 couleurs ANSI) de l'extérieur : aucune couleur en dur. Il fournit des instantanés `Screen` (cellules avec couleurs résolues, curseur, `display_offset`). Un instantané coûte 0,04 ms (100×30) à 0,13 ms (200×50) : copier tout l'écran à chaque image suffit.
- Le moteur seul analyse 65 à 75 Mo/s en release (test headless à écrire tôt).

## iced 0.14
- `iced::application(boot, update, view).subscription(..).title(..).window_size(..).theme(..).run()`.
- Le widget `canvas` n'est pas dans les features par défaut : activer `canvas`. La feature `tokio` est INDISPENSABLE : sans elle l'exécuteur d'iced n'est pas tokio et russh plante.
- `canvas::Program::draw(&self, &State, &Renderer, &Theme, Rectangle, Cursor) -> Vec<Geometry>`, `Frame::new(renderer, size)`, `fill_rectangle`, `fill_text` ; `canvas::Text` implémente `Default`.
- Performance du rendu : dessiner les fonds par séries de cellules contiguës de même couleur, et le texte par séries de même couleur et même graisse (jamais une cellule à la fois). Mesuré : 20 Mo en 0,77 s, images moyenne 10,9 ms, p95 12,8 ms, max 16,5 ms. Le canvas iced est viable.
- Session SSH dans iced : `Subscription::run_with(cible, fn(&Cible) -> impl Stream + use<>)` avec `iced::stream::channel(64, async move |mut sortie| {…})`. Le flux envoie d'abord un `Ready(UnboundedSender<Command>)` à l'interface pour qu'elle puisse envoyer des ordres, puis une boucle `tokio::select!` entre les ordres et `shell.next_event()`. Terminer le flux par `std::future::pending().await` : un abonnement ne doit pas se terminer seul.
- Clavier : `keyboard::listen()` ; redimensionnement : `window::resize_events()` (cols/rows = taille / dimensions de cellule) ; molette : `iced::event::listen_with(fn)` (3 lignes par cran) ; `window::frames()` seulement pendant un flood (sinon redessin permanent).
- Dimensions provisoires de cellule : 8,4 × 18 px, police 14. Une police mono différente fait dériver le texte horizontalement : la police mono doit être embarquée et mesurée à l'étape 3.
- Captures : `window::latest()` puis `window::screenshot(id)` (octets RGBA, pixels physiques) ; `iced::exit()` pour quitter ; `.window(window::Settings { icon: window::icon::from_rgba(..), .. })` pour l'icône.

## Saisie clavier (`crates/terminal/src/input.rs`, module pur et testé)
- `encode_key(key, modifiers, text, mode) -> Option<Vec<u8>>`. Pour les caractères, utiliser le champ `text` de l'événement iced (disposition, Maj, AltGr déjà appliqués) ; la touche brute sert aux touches nommées et aux Ctrl+lettre.
- Conventions xterm : flèches `ESC [ A..D`, ou `ESC O A..D` si le mode curseur applicatif (DECCKM) est actif, que vim et tmux activent (le moteur l'expose : `input_mode()`) ; avec modificateurs `ESC [ 1 ; m x` (m = 1 + Maj + 2·Alt + 4·Ctrl) ; Inser/Suppr/Pages `ESC [ n ~` ; F1–F4 `ESC O P..S` ; F5 à F12 `ESC [ 15,17,18,19,20,21,23,24 ~` ; Maj+Tab `ESC [ Z` ; Retour arrière = 0x7f (Ctrl : 0x08) ; Ctrl+lettre = caractère de contrôle ; Alt préfixe `ESC`.
- AltGr arrive comme Ctrl+Alt sur Windows : si la touche produit un texte imprimable, c'est un caractère à saisir (`@`, `\` sur AZERTY), pas un Ctrl+Alt. Les touches Logo/Commande n'envoient rien.
- Copier/coller (Ctrl+Maj+C / Ctrl+Maj+V, Maj+Inser) sont interceptés par l'application avant l'encodage. Ctrl+Maj+C sans sélection ne fait rien (pas de Ctrl+C surprise).
- PAVÉ NUMÉRIQUE : le `key` d'iced est SANS modificateurs, et sous Linux Verr Num en est un (le « 1 » arrive comme `End`). Pour `Location::Numpad`, utiliser `modified_key` (`key_for_terminal`). Mode pavé applicatif (DECKPAM) non géré.
- Collage : `encode_paste` convertit les fins de ligne en `\r`, retire tous les contrôles sauf `\t`/`\r` (donc `ESC` et les C1 comme `0x9B`), encadre par `ESC[200~ … ESC[201~` si `bracketed_paste`.

## Sélection, presse-papiers, défilement (vérifié en 2c)
- Presse-papiers : `iced::clipboard::{read, write}` (aucune dépendance ; `read_primary`/`write_primary` existent si besoin).
- Sélection : celle d'alacritty (`term.selection = Some(Selection::new(SelectionType::{Simple, Semantic, Lines}, point, side))`, `selection_to_string()`, `content.selection` → `SelectionRange::contains`). Point de la vue → grille : `Line(row - display_offset)`. Le `/` ne coupe pas un mot (chemins entiers).
- `iced::mouse` ne réexporte pas `Click` (feature `advanced`) : double/triple clic détectés à la main (même cellule, < 400 ms).
- Le canvas publie des messages via `Program::update` → `Action::publish(..).and_capture()` ; `cursor.position_from(bounds.position())` pour suivre un glisser hors du widget.
- Écran alternatif (`TermMode::ALT_SCREEN`) : la molette envoie des flèches (pas d'historique).
- Réponses du terminal : un `EventListener` maison met les `Event` en file (`Mutex`), le moteur transforme `PtyWrite` et `ColorRequest` en octets à renvoyer au shell après chaque `feed`.

## Méthode de test qui a bien marché
- Test de bout en bout SANS fenêtre : un exemple qui ouvre une vraie session sur le conteneur, nourrit le moteur, envoie des touches via `encode_key`, ouvre `vim`, tape du texte, quitte, et imprime l'écran en texte. Il prouve la chaîne complète (stty size, TERM, écran alternatif, mode curseur applicatif).
- Pour tout ce qui demande une fenêtre ou un vrai terminal (rendu, souris, mode raw), dire précisément quoi lancer et quoi regarder.
- Pas de chaîne shell fragile dans les exemples : l'empreinte en argument, mot de passe de test en valeur par défaut.

# Reste à faire côté terminal (plus tard, sur demande)

Liens cliquables, mode pavé applicatif (DECKPAM), défilement automatique pendant une sélection au-delà du bord, regroupement du rendu par image en cas de gros flot, canal d'ordres borné pour les gros collages.

# Règles de sécurité (non négociables)

- Ne jamais journaliser (tracing, println, debug) un mot de passe, une passphrase, une clé privée ou un contenu de coffre.
- Les secrets sont dans des types qui s'effacent (`Zeroizing`), jamais clonés inutilement.
- Pas de cryptographie maison : uniquement des crates reconnues.
- Empreintes d'hôtes : première connexion = confirmation ; empreinte modifiée = connexion BLOQUÉE (aucun bouton d'acceptation par défaut). Décision de l'utilisateur (étape 5) : remplacement possible seulement par une action secondaire volontaire (retaper le nom de l'hôte) ; `~/.ssh/known_hosts` n'est jamais modifié. Décision v0.2 (2026-12-09) : le bouton existe aussi quand l'ancienne clé est dans `~/.ssh/known_hosts` ; la nouvelle clé va dans le fichier de SSHRUST, qui fait foi pour l'hôte (une clé approuvée par SSHRUST l'emporte sur une autre clé des fichiers en lecture seule). Pas de `NoCheckServerKey` hors tests.
- Un fichier de coffre ouvert dans un éditeur de texte doit être illisible.
- Tests uniquement sur le serveur Docker local, jamais sur un vrai serveur.
- Les identifiants du conteneur de test sont jetables et ne servent nulle part ailleurs.

# Design (écrans dans FigCraft, décrits par l'utilisateur le moment venu)

**Maquette de référence (étape 9) : `SSHRUST-design.figcraft`** (cadres 222 système, 223 espace de travail, 225 hôtes, 226 nouvel hôte, 227 SFTP, 233 réglages, 234 verrouillage, 235 alerte d'empreinte). Jetons ajoutés : alerte surbrillance `#2A2410`, voiles `#05070C` / `#090D15` / `#141C2B`, tailles 22 (verrouillage) et 40, mise en page 232 / 52 / 40 / 20, thème clair fond `#F3F4F6`, primaire `#0F766E`, ligne `#D1D5DB`.

Jetons centralisés dans `crates/app/src/theme.rs`, sous forme d'une structure (pas de constantes éparpillées, pour pouvoir échanger la palette au thème clair). Jamais de couleur en dur ailleurs.
- Fond `#0B0F17`, surface `#131A28`, surface 2 `#1A2336`, bordure `#222D42`, bordure forte `#2A3750`, barre latérale `#0E1420`, terminal `#070A10`, navigation modale `#0F1522`.
- Texte `#E8ECF4`, atténué `#8F9BB3`, discret `#5D6B85`.
- Primaire `#2DD4BF`, teinte primaire `#12332F`, sur primaire `#06201D`, accent `#38BDF8`, succès `#34D399`, alerte `#FBBF24`, erreur `#F87171`, violet `#A78BFA`, teintes : accent `#12333F`, erreur `#3A1A20`, violet `#271F45`, alerte `#3A2F12`.
- Palette ANSI provisoire (à valider visuellement) : noir `#1A2336`, rouge erreur, vert succès, jaune alerte, bleu accent, magenta violet, cyan primaire, blanc `#8F9BB3` ; vives : noir `#5D6B85`, blanc `#E8ECF4`, les autres identiques aux normales.
- Tailles de texte 11, 12, 13, 14, 15, 16, 18, 20, 24, 28 ; rayons 8 / 10 / 14 / 18 ; grille d'espacement de 8. Polices : Inter (interface) + une police mono embarquée (terminal).
- **Spécification des écrans : `docs/ecrans.md`** (fait foi pour le contenu des écrans ; [v1] d'abord, [final] ensuite). Correspondance : écran 3 (session) et squelette de l'écran 1 → étape 3 ; écrans 1-2 → étape 4 ; écran 4 (invites) → étape 5 ; bandeau de reconnexion → étape 6 ; écran 5 v1 → étape 8.
- Points ouverts : la spécification ne mentionne ni coffre ni verrouillage (l'étape 5 est conservée) ; agent SSH demandé dans le formulaire v1 (hors pile actuelle) ; « police du terminal » réglable → mesure de police au lancement à l'étape 8.
- Ancienne liste d'écrans (FigCraft) : 01 espace de travail, 02 palette de commandes, 03 hôtes, 04 nouvel hôte, 05 SFTP, 06 tunnels, 07 snippets, 08 trousseau, 09 sécurité et journal, 10 équipe et synchro, 11 réglages, 12 verrouillage, 13 alerte d'empreinte (bloquante).

# Format des réponses

1. Rappeler en une ligne l'étape en cours et l'objectif du message.
2. Petits diffs ou fichiers courts, avec le chemin.
3. Expliquer en quelques phrases ce que ça fait et pourquoi.
4. Terminer par la commande de vérification et ce qu'il faut observer.
5. Signaler les risques ou points à relire (sécurité, performance, API instable). Rappeler le critère « terminé quand » avant chaque étape.
