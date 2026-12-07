# SSHRUST

Client SSH desktop 100 % Rust, inspiré de Termius : simple, moderne, thème sombre (puis clair).
Interface en [iced](https://iced.rs), terminal basé sur `alacritty_terminal`, SSH via `russh`. Pas de webview, pas de JavaScript, pas de libssh2.

> Statut : étape 0 (préparation) terminée ; étape 1 (cœur SSH) en cours. Rien d'utilisable pour l'instant.

## Structure

| Dossier           | Rôle                                                        |
|-------------------|-------------------------------------------------------------|
| `crates/core`     | SSH, sessions, known_hosts, SFTP (sans dépendance à iced)   |
| `crates/vault`    | Coffre chiffré, secrets, verrouillage                       |
| `crates/terminal` | Moteur de terminal + saisie clavier + widget iced           |
| `crates/app`      | Application iced (écrans, navigation, thème)                |
| `docker/`         | Serveur SSH de test local                                   |

## Prérequis

- Rust ≥ 1.88 (edition 2024)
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
