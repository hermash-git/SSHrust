# SSHRUST

Client SSH desktop 100 % Rust, inspiré de Termius : simple, moderne, thème sombre (puis clair).
Interface en [iced](https://iced.rs), terminal basé sur `alacritty_terminal`, SSH via `russh`. Pas de webview, pas de JavaScript, pas de libssh2.

> Statut : étapes 0 à 7 terminées (préparation, cœur SSH, terminal, coque, hôtes et stockage, sécurité, fiabilité, SFTP) ; étape 8 (finitions) à venir. Sécurité : voir [docs/securite.md](docs/securite.md).

## Lancer l'application

```bash
cargo run -p sshrust-app
```

Ajoutez un hôte (« + Nouvel hôte », ou « Importer ~/.ssh/config »), cliquez sur « Tester la connexion » et approuvez l'empreinte du serveur, enregistrez, puis double-cliquez (ou Entrée) pour ouvrir une session : le mot de passe ou la passphrase est demandé à la connexion et n'est jamais écrit sur disque. Les hôtes sont enregistrés dans `~/.config/sshrust/hosts.toml` (Linux) ; `SSHRUST_HOSTS_FILE=/autre/fichier.toml` permet d'en utiliser un autre, et `SSHRUST_SSH_CONFIG=/autre/config` d'importer un autre fichier que `~/.ssh/config`.

Pour le conteneur de test : adresse `127.0.0.1`, port `2222`, utilisateur `test`, mot de passe `sshrust-test` (ou clé `docker/test_key`, passphrase `sshrust-key-pass`).

Sécurité : la clé du serveur est vérifiée à chaque connexion (confirmation la première fois, blocage si elle change) ; un coffre chiffré facultatif (bouton en bas à droite) garde mots de passe et passphrases derrière un mot de passe maître, avec verrouillage automatique après 15 minutes ; l'authentification par agent SSH (`SSH_AUTH_SOCK`) est disponible.

Fiabilité : une coupure réseau est détectée en ~45 s (keepalive) ; un bandeau propose « Reconnecter », et la reconnexion est automatique (3 essais) quand aucun mot de passe n'est à redemander.

SFTP : « Ouvrir SFTP » (menu de l'hôte ou barre du bas d'une session) ouvre deux volets, local et distant ; « Envoyer → » / « ← Télécharger » transfèrent le fichier sélectionné avec progression et annulation.

Raccourcis : Ctrl+Maj+T nouvel onglet (accueil), Ctrl+Maj+W fermer l'onglet, Ctrl+Tab onglet suivant, Ctrl+Maj+L verrouiller ; sur l'accueil, ↑↓ pour choisir, Entrée pour se connecter, Suppr pour supprimer, clic droit pour le menu.

Molette ou Maj+PageHaut/Bas pour l'historique, glisser pour sélectionner (double clic : mot, triple : ligne), Ctrl+Maj+C pour copier, Ctrl+Maj+V ou Maj+Inser pour coller. Mesure de fluidité : `cargo run --release -p sshrust-app --example flood`.

## Essayer le cœur SSH (CLI de test)

Avec le serveur de test démarré (voir plus bas) :

```bash
cargo run -p sshrust-core --example shell -- $(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}')
```

Ajouter `--key docker/test_key` pour une authentification par clé. Tests de bout en bout :

```bash
SSHRUST_TEST_FP=$(docker exec sshrust-test ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub | awk '{print $2}') cargo test --workspace -- --include-ignored
```

## Structure

| Dossier           | Rôle                                                        |
|-------------------|-------------------------------------------------------------|
| `crates/core`     | SSH, sessions, known_hosts, SFTP (sans dépendance à iced)   |
| `crates/vault`    | Coffre chiffré, secrets, verrouillage                       |
| `crates/terminal` | Moteur de terminal + saisie clavier + widget iced           |
| `crates/app`      | Application iced (écrans, navigation, thème, polices)       |
| `docs/ecrans.md`  | Spécification des écrans                                    |
| `docker/`         | Serveur SSH de test local                                   |

## Prérequis

- Rust ≥ 1.92 (edition 2024)
- Docker + Docker Compose (pour le serveur de test)

## Commandes

```bash
cargo build
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo test --workspace
cargo run -p sshrust-app
```

## Serveur SSH de test

Voir [docker/README.md](docker/README.md). Serveur local uniquement (`127.0.0.1:2222`), identifiants jetables.

## Licence

À définir.
