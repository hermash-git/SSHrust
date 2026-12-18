# Serveur SSH de test

Conteneur `lscr.io/linuxserver/openssh-server`, **local uniquement** (`127.0.0.1:2222`).
Les identifiants ci-dessous sont jetables et ne servent nulle part ailleurs.

| Élément              | Valeur                                  |
|----------------------|-----------------------------------------|
| Hôte / port          | `127.0.0.1` / `2222`                    |
| Utilisateur          | `test`                                  |
| Mot de passe         | `sshrust-test`                          |
| Clé de test          | `docker/test_key` (Ed25519)             |
| Passphrase de la clé | `sshrust-key-pass`                      |

`docker/config/` (clés d'hôte, persistantes) et `docker/test_key*` sont ignorés par git.

## Démarrer

```bash
docker compose -f docker/compose.yml up -d --build
```

L'image est construite localement (`docker/Dockerfile`) à partir de l'image fixée : elle ajoute
seulement `cont-init/50-tunnels`, qui autorise les redirections TCP (`AllowTcpForwarding yes`)
pour les tests de tunnels (étape 11). `GatewayPorts` reste à `no`.

vim, htop et tmux sont installés par un mod au démarrage : comptez quelques dizaines de secondes
(`docker logs -f sshrust-test` jusqu'à `[ls.io-init] done.`).

## Générer la clé de test (une seule fois)

La clé publique n'existe pas au premier démarrage : on la génère dans le conteneur,
on la copie dans `docker/`, puis on redémarre pour qu'elle soit autorisée.

```bash
docker exec sshrust-test ssh-keygen -t ed25519 -N sshrust-key-pass -C sshrust-test -f /tmp/test_key
docker cp sshrust-test:/tmp/test_key docker/test_key
docker cp sshrust-test:/tmp/test_key.pub docker/test_key.pub
docker exec sshrust-test rm /tmp/test_key /tmp/test_key.pub
chmod 600 docker/test_key
docker restart sshrust-test
```

## Empreinte de la clé d'hôte

```bash
docker exec sshrust-test sh -c 'ssh-keygen -lf /config/ssh_host_keys/ssh_host_ed25519_key.pub'
```

Les exemples de SSHRUST prennent cette empreinte (`SHA256:…`) en premier argument.

## Se connecter avec `ssh`

Les options évitent de polluer votre `~/.ssh/known_hosts` avec ce serveur jetable.

```bash
ssh -p 2222 -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no test@127.0.0.1
ssh -p 2222 -i docker/test_key -o IdentitiesOnly=yes -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no test@127.0.0.1
```

## Arrêter

```bash
docker compose -f docker/compose.yml down
```

## Serveur Telnet de test (étape 24)

Telnet n'est pas chiffré : ce serveur n'écoute que sur `127.0.0.1` et n'accepte que les
identifiants jetables `test` / `sshrust-test`. Il utilise `telnetd` de busybox, sans root :

```sh
busybox telnetd -F -p 2323 -b 127.0.0.1 -f /dev/null -l "$PWD/docker/telnet/login.sh"
```

Test de bout en bout (vraie tâche de session de l'app, actions à la connexion, taille de
fenêtre, vim, journal, `exit`) :

```sh
cargo test -p sshrust-app --test telnet_local -- --ignored --nocapture
```

`vim` doit être installé (le test lance `vim.basic`, nom du paquet Debian ; ailleurs, un
lien `vim.basic` vers `vim` suffit).

## `sudo` pour les mots de passe à la demande (étape 25)

Le conteneur de référence a un vrai `sudo` (`SUDO_ACCESS=true`, mot de passe jetable
`sshrust-test`). Sur une machine de test sans root ni Docker, `sudo/fake-sudo` l'imite
(invite `[sudo] password for test: ` sans écho, 3 essais, `sudo -k`) puis lance la
commande SANS aucun privilège : le placer sous le nom `sudo` en tête du `PATH` des sessions.

```sh
SSHRUST_TEST_FP=SHA256:… cargo test -p sshrust-app --test passwords_docker -- --ignored --nocapture
```
