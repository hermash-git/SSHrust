[English](README.md) · **Français**

# Modèle de plugin SSHRUST

Un plugin [SSHRUST](https://github.com/hermash-git/SSHrust) minimal (un compteur gardé entre deux
lancements) et un workflow GitHub qui le teste, le compile, le signe et le publie. L'API des
plugins est **instable** pendant la v0.4 de SSHRUST. Guide complet :
[docs/plugins.fr.md](https://github.com/hermash-git/SSHrust/blob/main/docs/plugins.fr.md).

## Étapes

1. **Utiliser ce modèle** (« Use this template » sur GitHub) pour créer votre dépôt.
2. Modifier `plugin.toml` : `id` (3 à 40 caractères, `a-z 0-9 -`), `name`, `author`,
   `description`, `permissions` (seulement le nécessaire), titres des sections. Modifier `name`
   dans `Cargo.toml`.
3. Créer une clé minisign **sans mot de passe** (`-E` donne la clé Ed25519 classique que SSHRUST
   lit) :
   ```
   minisign -G -W -E -p minisign.pub -s minisign.key
   ```
   - mettre la deuxième ligne de `minisign.pub` dans `public_key` de `plugin.toml` ;
   - mettre tout le contenu de `minisign.key` dans le secret du dépôt `MINISIGN_SECRET_KEY`
     (Settings › Secrets and variables › Actions), puis garder le fichier en lieu sûr, **hors** du
     dépôt. Si vous la perdez, les utilisateurs devront réinstaller votre plugin.
4. Écrire le plugin dans `src/lib.rs`. Le tester : `cargo test`. Le compiler :
   ```
   rustup target add wasm32-unknown-unknown
   cargo build --release --target wasm32-unknown-unknown
   ```
5. Publier : mettre la même version dans `plugin.toml` et `Cargo.toml`, commiter, puis pousser un
   tag `vX.Y.Z` de cette version. Le workflow publie `<id>-X.Y.Z.wasm`, `<id>-X.Y.Z.toml` et leurs
   `.minisig`.
6. Dans SSHRUST : Plugins › Installer depuis GitHub › `auteur/dépôt`.

## Essayer sans publier

Copier `plugin.toml` et le `.wasm` compilé (renommé `plugin.wasm`) dans
`<données>/sshrust/plugins/<id>/` (Linux : `~/.local/share/sshrust/plugins/<id>/`), puis Plugins ›
Actualiser. Il apparaît « installé à la main » et demande votre accord.

## Règles imposées par SSHRUST

- Le module n'a **aucun import** : ni fichier, ni réseau, ni horloge à lui. Il répond seulement
  aux événements par une page (dessinée par SSHRUST) et des demandes vérifiées contre les
  permissions accordées.
- 64 Mio de mémoire, environ 1 s de calcul par événement, 4 Mio par message, 5 000 éléments de page.
- Une release signée par une autre clé que celle retenue à la première installation est refusée.
- Les plugins officiels sont signés par la clé « plugins » de SSHRUST et listés par SSHRUST ; un
  plugin communautaire affiche toujours « Plugin non officiel ».
