[English](README.md) · **Français**

# Plugin Tailscale de SSHRUST

Plugin officiel de SSHRUST, **en lecture seule** : les machines de votre tailnet en hôtes SSHRUST.
Tailscale tourne sur cet ordinateur ; SSHRUST lance lui-même `tailscale status --json` et ne donne
au plugin que les noms, noms MagicDNS, adresses, OS, état en ligne, tags ACL et dernière connexion,
jamais de clé.

- Tableau des machines avec leur état, OS, adresse, IP, tags et dernière connexion ; filtre ; machines hors ligne sur demande.
- « Ajouter à SSHRUST » : les machines affichées (sauf cet ordinateur et celles déjà dans vos hôtes), ou une seule machine en cliquant sur sa ligne. SSHRUST vous demande dans sa propre fenêtre, puis les ajoute au dossier « Tailscale » (tags ACL en tags, port 22, clé d’hôte confirmée à la première connexion).
- Pastille dans la barre latérale : « N en ligne », « arrêté », « erreur » ou « absent ».
- Rien ne change sur le tailnet (ni `tailscale up`, ni exit node, ni Taildrop dans cette version).

Permissions : `tailscale.read`, `hosts.propose`, `hosts.read` (pour marquer les machines déjà ajoutées ; jamais de secret).

Compilation : `cargo build -p sshrust-plugin-tailscale --release --target wasm32-unknown-unknown`.
Tests : `cargo test -p sshrust-plugin-tailscale` (logique), et
`cargo test -p sshrust-plugin --test example -- --ignored` (module compilé chargé dans le bac à sable).

Développé dans le dépôt SSHRUST, publié dans son propre dépôt à la v0.4.0 de SSHRUST.
