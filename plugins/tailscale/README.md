**English** · [Français](README.fr.md)

# SSHRUST Tailscale plugin

Official SSHRUST plugin, **read only**: the machines of your tailnet as SSHRUST hosts.
Tailscale runs on this computer; SSHRUST itself runs `tailscale status --json` and gives the
plugin only names, MagicDNS names, addresses, OS, online state, ACL tags and last seen, never a key.

- Table of the machines with their status, OS, address, IP, tags and last seen; filter; offline machines on demand.
- "Add to SSHRUST": the machines shown (not this computer, not those already in your hosts), or one machine by clicking its row. SSHRUST asks you in its own window, then adds them to the "Tailscale" folder (ACL tags become tags, port 22, host key confirmed at the first connection).
- Sidebar badge: "N online", "stopped", "error" or "missing".
- Nothing changes on the tailnet (no `tailscale up`, exit node or Taildrop in this version).

Permissions: `tailscale.read`, `hosts.propose`, `hosts.read` (to mark the machines already added; never a secret).

Build: `cargo build -p sshrust-plugin-tailscale --release --target wasm32-unknown-unknown`.
Tests: `cargo test -p sshrust-plugin-tailscale` (logic), and
`cargo test -p sshrust-plugin --test example -- --ignored` (built module loaded in the sandbox).

Developed in the SSHRUST repository, published in its own repository at SSHRUST v0.4.0.
