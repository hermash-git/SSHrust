# Journal des versions

Format inspiré de [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/), versions selon [SemVer](https://semver.org/lang/fr/).

## [0.1.0] — 2026-12-08

Première version publique : client SSH desktop 100 % Rust (iced, alacritty_terminal, russh), pour Linux, Windows et macOS.

### Ajouté

- **Hôtes** : cartes groupées avec étiquettes colorées, recherche, filtre « En ligne », formulaire en modale (général, authentification, clé du serveur), menu contextuel (se connecter, SFTP, modifier, dupliquer, supprimer), import de `~/.ssh/config`.
- **Authentification** : mot de passe, clé privée avec passphrase, agent SSH (`SSH_AUTH_SOCK` ; sous Windows aussi le service « OpenSSH Authentication Agent » et Pageant).
- **Terminal** : onglets multiples, vim / htop / tmux, 256 couleurs et vraies couleurs, historique, sélection à la souris, copier-coller sûr (*bracketed paste* nettoyé), forme du curseur réglable, barre d'état (algorithmes négociés, taille).
- **Sécurité** : clé du serveur vérifiée à chaque connexion (confirmation la première fois, connexion **bloquée** si elle change, empreintes enregistrée et reçue affichées, remplacement seulement en retapant le nom de l'hôte) ; `~/.ssh/known_hosts` lu sans jamais être modifié ; trousseau chiffré facultatif (age + scrypt) derrière un mot de passe maître, verrouillage automatique et Ctrl+Maj+L. Détails : [docs/securite.md](docs/securite.md).
- **Fiabilité** : coupure détectée en ~45 s (keepalive), bandeau « Reconnecter », reconnexion automatique (3 essais) quand aucun secret n'est à redemander.
- **SFTP** : deux volets (taille, date, droits), envoi et téléchargement avec progression, débit, temps restant, annulation et historique des transferts.
- **Réglages** : thème sombre / clair, police du terminal (embarquée ou installée), taille, curseur, aperçu en direct, délai de verrouillage, changement du mot de passe maître.
- **Paquets** : AppImage, `.deb` et PKGBUILD (Linux), installeur NSIS (Windows), DMG (macOS Apple Silicon), construits par GitHub Actions.

### Limites connues

- Le DMG macOS n'est pas signé : clic droit › Ouvrir au premier lancement. Pas de paquet pour les Mac Intel.
- L'installeur macOS et l'agent SSH sous Windows n'ont pas encore été essayés sur une vraie machine (le code est compilé et testé par la CI sur les trois systèmes).
- Hors v1 : tunnels, snippets, bastion en chaîne, palette de commandes, souris dans vim/tmux, recherche dans le terminal.

[0.1.0]: https://github.com/hermash-git/SSHrust/releases/tag/v0.1.0
