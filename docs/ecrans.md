[English](screens.md) · **Français**

# SSHRUST : spécification des écrans

Stack : Rust + iced, 100 % Rust, sans web ni Tauri.
Thème : sombre par défaut, palette sarcelle en accent, couleurs de statut (vert, orange, rouge) réservées aux états.
Inspiration de design : Termius (simple, moderne, épuré).
Périmètre : tout ce qui est marqué **[v1]** est à faire en premier. Le reste est **[final]**.

> Spécification d'origine, écrite avant le développement. L'application va maintenant plus loin : voir le [README](../README.fr.md).

---

## 1. Accueil : liste des hôtes [v1]

Objectif : voir et lancer ses connexions.

- Barre latérale gauche : groupes d'hôtes repliables (dossiers imbriqués depuis la v0.3 : `Client/Site`, lien « Réglages du dossier » sur chaque dossier, pastille de couleur), champ de recherche en haut, bouton « + Nouvel hôte » en bas.
- Zone principale : liste d'hôtes avec nom, `utilisateur@adresse:port`, pastille de statut (vert / gris) et dernière connexion.
- Clic simple : sélectionne l'hôte.
- Double-clic ou Entrée : ouvre une session.
- Clic droit : menu contextuel (Modifier, Dupliquer, Supprimer).
- État vide : message court et bouton « Ajouter votre premier hôte ».
- La recherche filtre en temps réel sur le nom et l'adresse.

## 2. Formulaire d'hôte (ajout / édition) [v1]

- Champs : nom, adresse, port (défaut 22), utilisateur.
- Authentification : choix entre mot de passe, clé privée (sélecteur de fichier) ou agent SSH.
- Dossier et tags : champs simples ; le dossier est un chemin (`Client/Site`).
- Réglages du dossier [v0.3] : le même formulaire ouvert depuis un dossier (sans nom, adresse ni port) fixe les valeurs par défaut de ses hôtes et sous-dossiers : utilisateur, méthode d’authentification, rebond, couleur, boutons, surlignage, journal. Un champ vide hérite du dossier parent ; une valeur fixée sur l’hôte l’emporte. Les valeurs héritées sont indiquées sous chaque champ.
- Couleur [v0.3] : une couleur du thème pour la carte de l’hôte et son onglet (par exemple la production en rouge), propre ou héritée.
- Actions [v0.3] : actions à la connexion, dans l’ordre : attendre un texte (mot ou regex, délai de 1 à 120 s), puis envoyer une commande ou un secret du trousseau (16 au plus). Un hôte sans action prend celles de son dossier. L’en-tête de session affiche « Actions 1/2 » avec un lien « Arrêter » pendant leur exécution ; un texte jamais vu à temps les arrête avec un message dans le terminal.
- Protocole [v0.3] : SSH, Telnet ou Série. Série remplace adresse et port par « Port série » (tapé, ou choisi dans « Ports détectés » avec « Actualiser »), ajoute le débit (liste), les bits de données 5–8, les bits d’arrêt 1–2, la parité (aucune, impaire, paire) et le contrôle de flux (aucun, XON/XOFF, RTS/CTS), et masque les mêmes sections que Telnet, sans l’encadré rouge. Telnet met le port 23, masque Authentification, Clé du serveur, l’utilisateur et le rebond, retire « Tester la connexion » et affiche un encadré rouge : non chiffré, tout (mots de passe compris) passe en clair sur le réseau.
- Surlignage [v0.3] : règles de surlignage propres à l’hôte (mot ou expression, couleur du thème), avant les règles personnelles et les préréglages.
- Boutons [v0.3] : snippets affichés en boutons sous le terminal de cet hôte (ordre, suppression, 20 au plus), enregistrés avec l’hôte.
- Journal [v0.3] : interrupteur pour journaliser les sessions terminal de cet hôte, avec l’avertissement sur les secrets écrits en clair.
- Mots de passe [v0.3] : mots de passe tapés dans la session (sudo, su, enable…) : nom, texte d’invite facultatif (vide = invites habituelles), « Appuyer sur Entrée après », champ masqué (enregistré dans le trousseau ; vide = demandé au premier envoi), ordre et suppression, 8 au plus. Un hôte sans mot de passe prend ceux de son dossier. Telnet : encadré rouge, demandé à chaque fois.
- Boutons : « Tester la connexion », « Enregistrer », « Annuler ».
- Validation : erreurs affichées sous le champ concerné, bouton « Enregistrer » désactivé tant que le formulaire est invalide.
- Le test de connexion affiche un état en cours, puis un succès ou un échec lisible.

## 3. Session terminal [v1]

Objectif : écran principal, utilisé le plus souvent.

- Barre d'onglets en haut : un onglet par session, avec pastille de statut et bouton de fermeture.
- Zone terminal : fond sombre, police monospace, curseur visible, défilement fluide.
- Barre de statut en bas : hôte connecté, durée de session, raccourcis utiles.
- Raccourcis : nouvel onglet, fermer l'onglet, passer d'un onglet à l'autre.
- Si la connexion est perdue : bandeau en haut de la zone avec « Reconnecter » et « Fermer ».
- Barre de boutons [v0.3] : sous le terminal, seulement pour les hôtes qui ont des boutons ; un clic envoie le snippet dans la session affichée (sans confirmation), boutons grisés hors connexion, commande affichée au survol, « Modifier » ouvre la section Boutons de l’hôte. Un bouton n’est jamais coupé [v0.4] : dans un volet étroit, les boutons qui tiennent entiers, puis « ⋯ » (fenêtre des snippets sur les boutons de la barre). Masquée partout par Ctrl+Maj+B, la palette ou Réglages › Terminal ; le terminal reprend la place.
- Journal [v0.3] : pastille « Journal » dans l’en-tête de session quand la session est journalisée (chemin du fichier au survol) ; si le fichier ne peut pas être écrit, une ligne du terminal le dit et la session continue sans journal.
- Telnet [v0.3] : pastille rouge « Telnet · non chiffré » dans l’en-tête de session et dans la barre d’état (aussi sur la carte de l’hôte), impossible à masquer ; pas de lien SFTP, pas de reconnexion automatique. Le secret d’une action à la connexion est demandé à chaque fois, avec un avertissement rouge et sans option « Mémoriser » ni trousseau.
- Série [v0.3] : pastille neutre « Série · 9600 8N1 » (réglages de la ligne) dans l’en-tête de session, la barre d’état et sur la carte de l’hôte ; pas de lien SFTP, pas de reconnexion automatique (câble débranché : le rebrancher puis « Reconnecter »).
- Terminal local [v0.4] : « + Terminal local » dans la barre d’onglets (aussi sur la page Terminal vide), Ctrl+Maj+N ou la palette ; onglet au nom du shell, pastille violette « Local · cette machine » dans l’en-tête de session et la barre d’état à la place de l’hôte et des algorithmes ; ni lien SFTP, ni barre de boutons, ni bouton de mot de passe. Après `exit` : bandeau neutre « Session terminée · Le shell local s’est arrêté (code N) » avec « Relancer » / « Fermer ». Shell choisi dans Réglages › Terminal › « Shell local » (vide = shell du système).
- Fenêtre des snippets [v0.4] : Ctrl+Maj+S, la palette de commandes réduite aux snippets (sans filtres) : titre « Snippets · vers <session> », recherche, ↑↓, Entrée envoie dans la session affichée seulement, Échap ferme, lien « Gérer les snippets » vers la page Snippets.
- Mots de passe de serveur [v0.3] : lien « Mot de passe » dans l’en-tête de session quand l’hôte en a ; quand une invite de mot de passe est sur la ligne du curseur, une barre en haut à droite du terminal propose « Taper « sudo » (Ctrl+Maj+P) », « Autre… » (plusieurs mots de passe : palette) et « Ignorer » ; la grille ne change pas de taille et rien ne part sans clic.
- Volets côte à côte [v0.3] : 2 à 4 volets (Ctrl+Maj+D, Ctrl+Maj+E ; « Diviser » et « Fermer le volet » dans la barre d’onglets), chacun avec son en-tête de session, son terminal et sa barre de boutons ; le volet actif a un cadre de couleur primaire, un volet vide indique « Cliquez sur un onglet ou glissez-le ici ». Glisser un onglet met en valeur le volet sous le pointeur. Saisie partagée (Ctrl+Maj+I, bouton « Saisie partagée ») : bandeau rouge à droite de la barre d’onglets (« Saisie envoyée aux N volets », « Arrêter ») et cadres rouges sur tous les volets tant qu’elle est active.

## 4. Invites modales [v1]

- Mot de passe ou passphrase : champ masqué, case « Mémoriser pour cette session », boutons Valider / Annuler.
- Empreinte d'hôte inconnue : affiche l'empreinte complète, propose « Accepter et continuer » ou « Annuler ».
- Empreinte modifiée : avertissement rouge explicite, sans bouton « Accepter » par défaut.

## 5. Paramètres

- [v1] : thème sombre / clair, taille et police du terminal.
- [v0.3] Surlignage : préréglages réseau (désactivés par défaut, chacun avec un exemple dans sa couleur) et règles personnelles pour toutes les sessions (mot ou expression, couleur du thème, ordre = priorité).
- [v0.3] Terminal : afficher ou masquer la barre de boutons.
- [v0.3] Journaux : avertissement, interrupteur « Journaliser toutes les sessions », dossier (Choisir…, Par défaut), modèle de nom avec un exemple, horodatage, nouveau fichier après 10 / 50 / 100 / 500 Mo.
- [v0.4] Plugins : avertissement (un plugin est le programme de quelqu’un d’autre, isolé, qui ne voit aucun secret), dossier des plugins avec « Actualiser », une carte par plugin (nom, version, auteur, description, pastille « Plugin non officiel », statut : à autoriser, modifié, demande de nouvelles permissions, désactivé, arrêté, actif), accord en ligne avec un encadré rouge « non officiel » et un interrupteur par permission, interrupteur « Activé », révocation par permission, « Retirer l’autorisation » ; dossiers refusés listés avec leur raison.
- [final] : couleur d'accent, raccourcis personnalisables, comportement à la fermeture, sauvegarde et restauration.
- Présentation : page avec sections à gauche.

## 6. Gestionnaire de clés SSH [final]

- Liste : nom, type (Ed25519, RSA), empreinte, date.
- Actions : générer, importer, supprimer, copier la clé publique.

## 7. Explorateur SFTP [final]

- Deux volets : local à gauche, distant à droite, chacun avec une barre de chemin.
- Glisser-déposer pour transférer.
- Barre de progression en bas, annulable.

## 8. Tunnels et redirections de ports [final]

- Liste des tunnels (local, distant, dynamique), bouton on/off par tunnel.
- Création : port source, hôte cible, port cible.

## 9. Snippets de commandes [final]

- Liste : nom, commande, bouton « Exécuter dans la session active ».

## 10. Page de plugin [v0.4]

- Barre latérale : un groupe « PLUGINS » sous « SÉCURITÉ », toujours en tête une entrée « Plugins » (nombre de plugins, ou « N ↑ » quand des mises à jour sont disponibles), puis jusqu’à deux sections par plugin (titre pris dans son manifeste, dans la langue de l’interface) ; aussi dans la palette de commandes.
- Une section s’ouvre en page (tout l’écran) ou en fenêtre au-dessus de la page en cours (760 × 600 au plus, Échap ou « Fermer ») ; le plugin choisit la valeur par défaut, l’utilisateur choisit par section sur la page Plugins.
- En-tête dessiné par SSHRUST, impossible à masquer par le plugin : nom · version · pastille verte « Plugin officiel » ou orange « Plugin non officiel » · section · auteur · « SSHRUST n’en est pas responsable » · lien vers ses réglages.
- Dessous : la page décrite par le plugin (colonnes, rangées, cartes, textes, boutons, champs, interrupteurs, listes, tableaux, journal, pastilles), dessinée avec le thème de SSHRUST. Pas de champ de mot de passe.
- Plugin arrêté : la raison (trop long, trop de mémoire, plantage, réponse invalide) et « Redémarrer ». Demande refusée : message sur la page.
- Barre d’état : « Plugin … · officiel » ou « · non officiel », « · ne voit aucun secret ».

## 11. Page Plugins [v0.4]

- Avertissement (un plugin est le programme de quelqu’un d’autre, isolé), dossier des plugins et « Actualiser ».
- « Plugins officiels » [0.4.1] : une carte par plugin de la liste officielle signée, même sans rien d’installé : nom et description (catalogue signé, dans la langue de l’app), pastille verte, dépôt, puis « Installer » (ouvre la carte de confirmation ci-dessous), « Installé » ou « Mettre à jour ». Sans liste vérifiée : « cliquez sur Vérifier maintenant ».
- « Installer depuis GitHub » : champ `auteur/dépôt` → carte de confirmation **avant toute écriture** : nom, version, origine, clé de signature, permissions avec un interrupteur chacune, encadré vert « officiel » ou rouge « non officiel, SSHRUST n’en est pas responsable ».
- État de la dernière vérification (« Liste officielle n° N vérifiée », erreur) et « Vérifier maintenant ».
- Une carte par plugin : statut, pastille, origine et clé, « Activé », un interrupteur par permission, Page / Fenêtre par section, « Retirer l’autorisation », « Mise à jour disponible : X » + « Mettre à jour », « Rechercher une mise à jour », « Revenir à la version … », « Désinstaller » (confirmé). Une version retirée affiche un encadré rouge et ne se lance pas.

## 12. Plugin Docker [v0.4]

- Plugin officiel développé dans son propre dépôt, [`sshrust-docker`](https://github.com/hermash-git/sshrust-docker). Une section « Docker » ; il demande `docker`, `docker.files`, `hosts.read` et `storage`.
- En haut : choix de l’hôte (les hôtes où vous avez coché Docker ; le dernier est retenu), pastille du moteur « Docker 27.3.1 · API 1.47 », bouton d’actualisation. Onglets Conteneurs / Images / Volumes / Réseaux / Stacks. Rien n’est demandé à Docker avant que la page soit affichée.
- Conteneurs (v0.5) : regroupés par projet compose (puis « Sans projet »), chaque groupe se replie et dit combien tournent et combien ont un problème. Recherche (nom, image, port, projet) et filtres Tous / En marche / Arrêtés / Problèmes (défaillant, redémarre, mort, terminé en erreur) avec leurs nombres. Colonnes : nom et image, état avec santé et durée, courbe et valeur du processeur, jauge de mémoire, ports, boutons (Shell, Journal, Redémarrer, Arrêter ; ou Démarrer, Journal, Supprimer). « Direct » relit la liste et les relevés toutes les 5 secondes environ, seulement quand la page est affichée. Cases à cocher : une barre propose Démarrer, Redémarrer, Arrêter, Supprimer, chacun avec le nombre de conteneurs concernés ; tout sauf Démarrer demande confirmation. 150 conteneurs dessinés au plus.
- Une ligne ouvre une fiche à la place de la liste (« Retour à la liste ») : nom, pastille d’état, id court, « Démarrer » ou « Arrêter », « Redémarrer », « Statistiques » (une ligne comme `docker stats`), « Supprimer » en deux clics (encadré rouge). Journal en direct dessous (200 dernières lignes, puis suivi ; 500 lignes gardées), « Arrêter le suivi ».
- Fiche d’un conteneur en marche : « Shell » en premier. SSHRUST demande « Ouvrir un shell dans « web » sur docker ? » (nom du plugin ; avec sudo, un encadré dit que sudo demandera son mot de passe dans le terminal), puis ouvre un onglet terminal « docker · web ».
- Onglet Stacks (v0.5) : tableau stack · état · fichiers, avec Démarrer ou Redémarrer sur chaque ligne. Une ligne ouvre la stack : état, « Vérifier », « Enregistrer », « Enregistrer et déployer », puis « Redémarrer », « Télécharger les images », « Arrêter et supprimer… » (confirmé ; volumes et fichiers gardés). Un onglet par fichier compose et un pour le `.env` (valeurs masquées jusqu’à « Afficher et modifier » ; « Créer » s’il n’existe pas), chacun avec un éditeur et, à côté, les problèmes trouvés (ligne, correction quand elle est sûre), les variables du fichier et les options de déploiement. « Services » liste les conteneurs de la stack ; « Déploiement » montre la commande et sa sortie en direct, les commandes lancées depuis SSHRUST sur cette stack, et la date de création de chaque conteneur (Docker ne garde pas d’autre historique). Une stack créée par un outil en conteneur montre où est vraiment son fichier. Un fichier changé sur le serveur depuis son ouverture n’est jamais écrasé : les différences sont montrées et vous choisissez. Quitter ou changer d’hôte avec des modifications non enregistrées demande d’abord.
- Onglet Images (v0.5) : recherche, filtres Toutes / Inutilisées / Mises à jour avec leurs nombres, une ligne par image (étiquettes, état de mise à jour, conteneurs qui l’utilisent, taille, date). « Vérifier les mises à jour » compare chaque étiquette avec son registre, seulement à la demande (60 étiquettes au plus). « Télécharger… » montre l’avancement par couche avec un bouton Annuler, une image à la fois ; la page nomme ensuite les conteneurs restés sur l’ancienne image. Une ligne ouvre la fiche : empreinte, système, commande, noms des variables (jamais leurs valeurs), historique des couches, étiquettes à ajouter ou retirer. La suppression est éteinte, avec la raison, tant qu’un conteneur utilise l’image.
- Onglet Volumes (v0.5) : taille (calculée par Docker, parfois longue), stack, conteneurs qui l’utilisent, « Créer… ». « Parcourir » lit un volume par un conteneur temporaire (voir `securite.md`) : dossiers, tailles, dates, début d’un fichier texte.
- Onglet Réseaux (v0.5) : driver, sous-réseau, conteneurs avec leur adresse, « Créer… » (bridge, macvlan, ipvlan, sous-réseau, passerelle, interne). Les réseaux fournis par Docker ne se suppriment pas.
- « Nettoyer… » dans ces trois onglets : chaque ligne donne le nombre et la taille estimée AVANT, la confirmation liste les noms exacts, puis la page dit combien de place a été libérée. Les volumes sont en rouge : leurs données sont perdues.
- Aucun hôte coché : la page dit où en cocher un (la carte du plugin sur la page Plugins).

## 13. Plugin Tailscale [v0.4]

- Plugin officiel développé dans `plugins/tailscale/` (son propre dépôt à la v0.4.0), en lecture seule. Une section « Tailscale » ; il demande `tailscale.read`, `hosts.propose` et `hosts.read`. Sa pastille dans la barre latérale dit « 3 en ligne » (vert), « arrêté » (orange), « erreur » ou « absent » (rouge).
- En haut : « Tailscale », pastille « N en ligne » ou l’état, suffixe MagicDNS, « Actualiser ».
- Champ de filtre (nom, adresse, OS, tag), interrupteur « Hors ligne aussi » (machines hors ligne masquées par défaut), « Ajouter à SSHRUST (N) » (machines affichées, sauf cet ordinateur et celles déjà dans SSHRUST).
- Tableau nom · état · système · adresse (MagicDNS) · IP · tags · vue le · SSHRUST (« oui » quand l’adresse est déjà un hôte). Une ligne propose cette machine seule.
- Fenêtre de SSHRUST « Tailscale propose N hôtes » : dossier, liste avec noms, adresses et tags, « N machines sont déjà dans vos hôtes », Annuler / « Ajouter N hôtes ». Ensuite une ligne « N ajouté(s), M déjà présent(s). »
- Tailscale absent, démon qui ne répond pas ou arrêté : un encadré dit quoi faire (« installez-le », « le service est-il lancé ? », « tailscale up »), et « Actualiser ».

## Transverse

- Notifications : messages en bas à droite, disparition automatique ; les erreurs de connexion restent jusqu'à fermeture.
- Accessibilité clavier : tous les écrans sont utilisables sans souris.
- États à prévoir pour chaque écran : vide, chargement, erreur, nominal.
