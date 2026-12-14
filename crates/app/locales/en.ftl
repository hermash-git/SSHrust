# English translation of SSHRUST (Fluent format: https://projectfluent.org).
# Every key must also exist in fr.ftl, with the same variables ($name):
# the `i18n::tests` test checks it. English is the fallback language.

## Shared words

key-shift = Shift

## Pages (sidebar, palette, titles)

page-terminal = Terminal
page-hosts = Hosts
page-sftp = SFTP files
page-tunnels = Tunnels
page-snippets = Snippets
page-keychain = Keychain
page-settings = Settings

## Sidebar

nav-workspace = Workspace
nav-tools = Tools
nav-security = Security
vault-card-absent = No keychain
vault-card-absent-detail = Secrets are not saved
vault-card-locked = Keychain locked
vault-card-locked-detail = Master password required
vault-card-unlocked = Keychain unlocked
vault-card-secrets =
    { $count ->
        [0] No secrets
        [one] { $count } secret
       *[other] { $count } secrets
    } · Ctrl+{ key-shift }+L

## Settings

settings-subtitle = Changes apply immediately and are saved.
settings-section-appearance = Appearance
settings-section-terminal = Terminal
settings-section-security = Security
settings-section-updates = Updates
settings-language = Language
settings-language-hint = Interface language. "System" follows your computer's language.
settings-language-system = System ({ $lang })
settings-theme = Theme
settings-theme-hint = Applies immediately, open terminals included.
settings-theme-dark = Dark
settings-theme-light = Light
settings-terminal-hint = Font, size and cursor of every terminal.
settings-font = Font and size
settings-font-size = { $size } pt
settings-font-searching = Looking for installed fonts…
settings-font-measured = Measured cell: { $width } × { $height } px. An unreadable font falls back to { $default }.
settings-font-unreadable = Font "{ $family }" is unreadable: falling back to { $default }.
settings-cursor = Cursor shape
settings-cursor-block = Block
settings-cursor-beam = Bar
settings-cursor-underline = Underline
settings-cursor-hint = vim or tmux may change it while they run.
settings-preview = Live preview
settings-preview-warn = [WARN] disk at 80%
settings-preview-error = [ERR] timed out
settings-palette = Terminal palette
settings-shortcuts = Keyboard shortcuts
shortcut-new-tab = New tab
shortcut-close-tab = Close tab
shortcut-next-tab = Next tab
shortcut-copy = Copy selection
shortcut-paste = Paste
shortcut-lock = Lock the keychain
settings-lock-never = Never
settings-auto-lock = Automatic lock
settings-auto-lock-hint = After this long without keyboard, click or scroll, the keychain locks itself.
settings-master = Master password
settings-master-hint = The keychain is re-encrypted with the new password.
settings-master-no-vault = No keychain: create one from the sidebar (Keychain).
settings-master-locked = Unlock the keychain to change its master password.
settings-master-current = Current master password
settings-master-new = New master password (at least 10 characters)
settings-master-confirm = Confirm
settings-master-change = Change master password
settings-master-wrong = Wrong current master password.
settings-master-changed = Master password changed (keychain re-encrypted).
settings-not-saved = Settings not saved: { $error }
