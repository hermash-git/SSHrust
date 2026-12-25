**English** · [Français](README.fr.md)

# SSHRUST Docker plugin

Official SSHRUST plugin: manage the Docker engine of a server **through its SSH connection**.
Nothing is installed on the server; SSHRUST reaches `/var/run/docker.sock` over SSH
(`direct-streamlocal`) and the plugin never sees a secret.

- Containers: grouped by compose project, search, filters (running, stopped, problems), health, live CPU and memory, start, stop, restart, delete on one or several containers (confirmed), live log.
- Images, volumes, networks: list, delete (two clicks).
- Compose projects: list, `up -d`, restart, pull, `down` (two clicks), with the command output.
- "Shell" in a running container: SSHRUST asks you, then opens a terminal tab with `docker exec -it`.
- Without the forwarded socket, the same through `docker system dial-stdio`, and `sudo` after a SSHRUST window.
- Host chosen among the hosts where you ticked Docker in the plugin card; the last one is remembered.

Permissions: `docker` (given host by host; Docker access is root access on that server),
`hosts.read` (host names, never a secret), `storage` (the remembered host).

Build: `cargo build -p sshrust-plugin-docker --release --target wasm32-unknown-unknown`.
Tests: `cargo test -p sshrust-plugin-docker` (logic), and
`cargo test -p sshrust-plugin --test example -- --ignored` (built module loaded in the sandbox).

Developed in the SSHRUST repository, published in its own repository at SSHRUST v0.4.0.
