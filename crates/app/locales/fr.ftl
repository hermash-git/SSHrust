# Traduction française de SSHRUST (format Fluent : https://projectfluent.org).
# Chaque clé doit exister aussi dans en.ftl, avec les mêmes variables ($nom) :
# le test `i18n::tests` le vérifie.

## Mots partagés

key-shift = Maj

## Pages (barre latérale, palette, titres)

page-terminal = Terminal
page-hosts = Hôtes
page-sftp = Fichiers SFTP
page-tunnels = Tunnels
page-snippets = Snippets
page-keychain = Trousseau
page-settings = Réglages

## Barre latérale

nav-workspace = Espace
nav-tools = Outils
nav-security = Sécurité
vault-card-absent = Pas de trousseau
vault-card-absent-detail = Secrets non enregistrés
vault-card-locked = Trousseau verrouillé
vault-card-locked-detail = Mot de passe maître requis
vault-card-unlocked = Trousseau déverrouillé
vault-card-secrets =
    { $count ->
        [0] Aucun secret
        [one] { $count } secret
       *[other] { $count } secrets
    } · Ctrl+{ key-shift }+L

## Réglages

settings-subtitle = Les changements s'appliquent immédiatement et sont enregistrés.
settings-section-appearance = Apparence
settings-section-terminal = Terminal
settings-section-security = Sécurité
settings-section-updates = Mises à jour
settings-language = Langue
settings-language-hint = Langue de l'interface. « Système » suit la langue de votre ordinateur.
settings-language-system = Système ({ $lang })
settings-theme = Thème
settings-theme-hint = S'applique immédiatement, terminaux ouverts compris.
settings-theme-dark = Sombre
settings-theme-light = Clair
settings-terminal-hint = Police, taille et curseur de tous les terminaux.
settings-font = Police et taille
settings-font-size = { $size } pt
settings-font-searching = Recherche des polices installées…
settings-font-measured = Cellule mesurée : { $width } × { $height } px. Une police illisible fait revenir à { $default }.
settings-font-unreadable = Police « { $family } » illisible : retour à { $default }.
settings-cursor = Forme du curseur
settings-cursor-block = Bloc
settings-cursor-beam = Barre
settings-cursor-underline = Souligné
settings-cursor-hint = vim ou tmux peuvent la changer le temps de leur exécution.
settings-preview = Aperçu en direct
settings-preview-warn = [WARN] disque à 80 %
settings-preview-error = [ERR] délai dépassé
settings-palette = Palette du terminal
settings-shortcuts = Raccourcis clavier
shortcut-new-tab = Nouvel onglet
shortcut-close-tab = Fermer l'onglet
shortcut-next-tab = Onglet suivant
shortcut-copy = Copier la sélection
shortcut-paste = Coller
shortcut-lock = Verrouiller le trousseau
settings-lock-never = Jamais
settings-auto-lock = Verrouillage automatique
settings-auto-lock-hint = Après cette durée sans clavier, clic ni molette, le trousseau se verrouille.
settings-master = Mot de passe maître
settings-master-hint = Le trousseau est rechiffré avec le nouveau mot de passe.
settings-master-no-vault = Aucun trousseau : créez-en un depuis la barre latérale (Trousseau).
settings-master-locked = Déverrouillez le trousseau pour changer son mot de passe maître.
settings-master-current = Mot de passe maître actuel
settings-master-new = Nouveau mot de passe maître (10 caractères minimum)
settings-master-confirm = Confirmation
settings-master-change = Changer le mot de passe maître
settings-master-wrong = Mot de passe maître actuel incorrect.
settings-master-changed = Mot de passe maître changé (trousseau rechiffré).
settings-not-saved = Réglages non enregistrés : { $error }
