[English](README.md) · **Français**

# Plugin Docker de SSHRUST

Plugin officiel de SSHRUST : gérer le moteur Docker d’un serveur **par sa connexion SSH**.
Rien n’est installé sur le serveur ; SSHRUST joint `/var/run/docker.sock` par SSH
(`direct-streamlocal`) et le plugin ne voit jamais un secret.

- Conteneurs : en marche ou tous, démarrer, arrêter, redémarrer, statistiques, supprimer (deux clics), journal en direct.
- Images, volumes, réseaux : liste, suppression (deux clics).
- Projets compose : liste, `up -d`, redémarrage, mise à jour des images, `down` (deux clics), avec la sortie de la commande.
- « Shell » dans un conteneur en marche : SSHRUST vous demande confirmation, puis ouvre un onglet terminal avec `docker exec -it`.
- Sans le socket transféré, la même chose par `docker system dial-stdio`, et `sudo` après une fenêtre de SSHRUST.
- Hôte choisi parmi ceux où vous avez coché Docker dans la carte du plugin ; le dernier est retenu.

Permissions : `docker` (donnée hôte par hôte ; l’accès à Docker est un accès root sur ce serveur),
`hosts.read` (noms des hôtes, jamais un secret), `storage` (l’hôte retenu).

Compilation : `cargo build -p sshrust-plugin-docker --release --target wasm32-unknown-unknown`.
Tests : `cargo test -p sshrust-plugin-docker` (logique), et
`cargo test -p sshrust-plugin --test example -- --ignored` (module compilé chargé dans le bac à sable).

Développé dans le dépôt SSHRUST, publié dans son propre dépôt à la v0.4.0 de SSHRUST.
