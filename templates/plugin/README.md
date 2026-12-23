**English** · [Français](README.fr.md)

# SSHRUST plugin template

A minimal [SSHRUST](https://github.com/hermash-git/SSHrust) plugin (a counter kept between
launches) and a GitHub workflow that tests, builds, signs and publishes it. The plugin API is
**unstable** during SSHRUST v0.4. Full guide:
[docs/plugins.md](https://github.com/hermash-git/SSHrust/blob/main/docs/plugins.md).

## Steps

1. **Use this template** ("Use this template" on GitHub) to create your repository.
2. Edit `plugin.toml`: `id` (3 to 40 characters, `a-z 0-9 -`), `name`, `author`,
   `description`, `permissions` (only what you need), section titles. Edit `name` in
   `Cargo.toml`.
3. Make a minisign key **without password** (`-E` gives the classic Ed25519 key SSHRUST reads):
   ```
   minisign -G -W -E -p minisign.pub -s minisign.key
   ```
   - put the second line of `minisign.pub` in `public_key` in `plugin.toml`;
   - put the whole content of `minisign.key` in the repository secret `MINISIGN_SECRET_KEY`
     (Settings › Secrets and variables › Actions), then keep the file somewhere safe, **outside**
     the repository. If you lose it, users must reinstall your plugin.
4. Write your plugin in `src/lib.rs`. Test it: `cargo test`. Build it:
   ```
   rustup target add wasm32-unknown-unknown
   cargo build --release --target wasm32-unknown-unknown
   ```
5. Publish: set the same version in `plugin.toml` and `Cargo.toml`, commit, then push a tag
   `vX.Y.Z` with that version. The workflow publishes `<id>-X.Y.Z.wasm`, `<id>-X.Y.Z.toml` and
   their `.minisig`.
6. In SSHRUST: Plugins › Install from GitHub › `owner/repository`.

## Try it without publishing

Copy `plugin.toml` and the built `.wasm` (renamed `plugin.wasm`) into
`<data>/sshrust/plugins/<id>/` (Linux: `~/.local/share/sshrust/plugins/<id>/`), then Plugins ›
Refresh. It shows as "installed by hand" and needs your approval.

## Rules SSHRUST enforces

- The module has **no import**: no file, network or clock of its own. It only answers events
  with a page (drawn by SSHRUST) and requests checked against the granted permissions.
- 64 MiB of memory, about 1 s of computing per event, 4 MiB per message, 5,000 page elements.
- A release signed by another key than the one kept at the first installation is refused.
- Official plugins are signed by the SSHRUST "plugins" key and listed by SSHRUST; a community
  plugin always shows "Unofficial plugin".
