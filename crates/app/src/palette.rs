//! Palette de commandes (cadre 224 de la maquette) : Ctrl+K hors terminal, Ctrl+Maj+K
//! partout (Ctrl+K efface la fin de ligne dans bash et emacs). Hôtes, actions (onglets,
//! pages, créations) et snippets, avec recherche approximative ; tout se fait au clavier :
//! ↑ ↓ pour choisir, Entrée pour ouvrir, Tab pour changer de filtre, Échap pour fermer.
//!
//! Fenêtre des snippets (étape 26, Ctrl+Maj+S ou « ⋯ » de la barre de boutons) : la même
//! palette réduite aux snippets, sans filtres, avec un lien vers la page Snippets.

use iced::widget::{
    Space, column, container, mouse_area, opaque, row, scrollable, stack, text, text_input,
};
use iced::{Alignment, Background, Border, Color, Element, Length, Task};

use crate::app::{App, Message, Page, TabKind};
use crate::session::TabId;
use crate::ui::{self, Status};
use crate::{fuzzy, t};

pub(crate) const PALETTE_INPUT: &str = "palette-input";
const PALETTE_LIST: &str = "palette-list";
/// Résultats par groupe avec le filtre « Tout » (les autres filtres montrent tout).
const PER_GROUP: usize = 5;

/// Filtre (et groupe) de la palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Hosts,
    Actions,
    Snippets,
    /// Étape 25 : mots de passe de l'hôte de la session affichée.
    Passwords,
}

impl Filter {
    const ORDER: [Filter; 5] = [
        Self::All,
        Self::Hosts,
        Self::Actions,
        Self::Snippets,
        Self::Passwords,
    ];

    fn label(self) -> String {
        match self {
            Self::All => t!("palette-filter-all"),
            Self::Hosts => t!("page-hosts"),
            Self::Actions => t!("palette-filter-actions"),
            Self::Snippets => t!("page-snippets"),
            Self::Passwords => t!("palette-filter-passwords"),
        }
    }

    fn cycle(self, forward: bool) -> Self {
        let i = Self::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        let n = Self::ORDER.len();
        Self::ORDER[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }
}

#[derive(Debug, Clone)]
pub enum PaletteMsg {
    Query(String),
    Filter(Filter),
    /// Clic sur un résultat (rang dans la liste affichée).
    Pick(usize),
    /// Entrée dans le champ : ouvre le résultat choisi.
    Submit,
    /// Fenêtre des snippets : « Gérer les snippets » (page Snippets).
    Manage,
}

/// Ce que fait un résultat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Connect(u64),
    Sftp(u64),
    Tab(TabId),
    Page(Page),
    Snippet(u64),
    /// Taper le mot de passe `u64` dans la session affichée à l'ouverture.
    Password(TabId, u64),
    NewHost,
    NewSnippet,
    NewTunnel,
    Import,
    Lock,
    ToggleButtonBar,
    SplitPane(iced::widget::pane_grid::Axis),
    ClosePane,
    ToggleBroadcast,
    /// Page Plugins, champ « auteur/dépôt » prêt à la saisie.
    InstallPlugin,
    /// Terminal local (étape 30).
    OpenLocal,
}

/// Un résultat affiché.
#[derive(Debug, Clone)]
pub struct Item {
    pub group: Filter,
    pub title: String,
    pub detail: String,
    /// Texte à droite : raccourci ou effet d'Entrée.
    pub hint: String,
    pub status: Option<Status>,
    pub action: Action,
}

/// Palette complète ou fenêtre des snippets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Full,
    /// Snippets seulement ; `Some` = ceux d'une barre de boutons, dans son ordre.
    Snippets(Option<Vec<u64>>),
}

pub struct PaletteState {
    pub query: String,
    pub filter: Filter,
    pub selected: usize,
    /// Session de terminal affichée à l'ouverture (cible d'un snippet).
    pub origin: Option<TabId>,
    pub mode: Mode,
}

impl App {
    /// Ouvre la palette (champ focalisé) ; la session affichée devient la cible des snippets.
    pub(crate) fn open_palette(&mut self) -> Task<Message> {
        self.open_palette_with(Filter::All)
    }

    /// Ouvre la palette sur un filtre (« Mots de passe » pour Ctrl+Maj+P avec plusieurs choix).
    pub(crate) fn open_palette_with(&mut self, filter: Filter) -> Task<Message> {
        let origin = self
            .active
            .filter(|id| matches!(self.kind_of(*id), Some(TabKind::Terminal)));
        self.palette = Some(PaletteState {
            query: String::new(),
            filter,
            selected: 0,
            origin,
            mode: Mode::Full,
        });
        iced::widget::operation::focus(PALETTE_INPUT)
    }

    /// Fenêtre des snippets : envoi vers `origin` (une session de terminal), restreinte à
    /// `only` (les boutons d'une barre) si donné.
    pub(crate) fn open_snippets(
        &mut self,
        origin: Option<TabId>,
        only: Option<Vec<u64>>,
    ) -> Task<Message> {
        let origin = origin.filter(|id| matches!(self.kind_of(*id), Some(TabKind::Terminal)));
        self.palette = Some(PaletteState {
            query: String::new(),
            filter: Filter::Snippets,
            selected: 0,
            origin,
            mode: Mode::Snippets(only),
        });
        iced::widget::operation::focus(PALETTE_INPUT)
    }

    /// Tous les résultats possibles, dans l'ordre naturel (avant recherche).
    pub(crate) fn palette_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        if let Some(PaletteState {
            mode: Mode::Snippets(only),
            ..
        }) = &self.palette
        {
            self.snippet_items(only.as_deref(), &mut items);
            return items;
        }
        let hosts = self.store.as_ref().map(|s| s.hosts()).unwrap_or(&[]);
        for host in hosts {
            let mut detail = format!("{}@{}", host.user, host.address);
            if host.port != 22 {
                detail.push_str(&format!(":{}", host.port));
            }
            if let Some(group) = &host.group {
                let folder = crate::form::folder_label(group);
                detail.push_str(&format!(
                    " · {}",
                    t!("palette-group", group = folder.as_str())
                ));
            }
            if let Some(jump) = host.jump.and_then(|id| self.host(id)) {
                detail.push_str(&format!(
                    " · {}",
                    t!("palette-via", jump = jump.name.as_str())
                ));
            }
            items.push(Item {
                group: Filter::Hosts,
                title: host.name.clone(),
                detail,
                hint: format!("{}  ↵", t!("palette-connect")),
                status: Some(if self.host_online(host.id) {
                    Status::Ok
                } else {
                    Status::Idle
                }),
                action: Action::Connect(host.id),
            });
        }

        let open_tab = t!("palette-open-tab");
        let action = |title: String, detail: &str, hint: &str, action| Item {
            group: Filter::Actions,
            title,
            detail: detail.into(),
            hint: hint.into(),
            status: None,
            action,
        };
        for tab in &self.tabs {
            items.push(action(
                t!("palette-go-terminal", title = tab.title.as_str()),
                &open_tab,
                "",
                Action::Tab(tab.id),
            ));
        }
        for tab in &self.sftp_tabs {
            items.push(action(
                t!("palette-go-tab", title = tab.title.as_str()),
                &open_tab,
                "",
                Action::Tab(tab.id),
            ));
        }
        items.push(action(t!("palette-new-host"), "", "", Action::NewHost));
        items.push(action(
            t!("palette-open-local"),
            "",
            &format!("Ctrl {} N", t!("key-shift")),
            Action::OpenLocal,
        ));
        items.push(action(
            t!("palette-new-snippet"),
            "",
            "",
            Action::NewSnippet,
        ));
        items.push(action(t!("palette-new-tunnel"), "", "", Action::NewTunnel));
        items.push(action(t!("home-import-ssh-config"), "", "", Action::Import));
        items.push(action(
            t!("shortcut-button-bar"),
            "",
            &format!("Ctrl {} B", t!("key-shift")),
            Action::ToggleButtonBar,
        ));
        if !self.tabs.is_empty() {
            use iced::widget::pane_grid::Axis;
            let shift = t!("key-shift");
            items.push(action(
                t!("shortcut-split-right"),
                "",
                &format!("Ctrl {shift} D"),
                Action::SplitPane(Axis::Vertical),
            ));
            items.push(action(
                t!("shortcut-split-down"),
                "",
                &format!("Ctrl {shift} E"),
                Action::SplitPane(Axis::Horizontal),
            ));
            if self.panes.is_some() {
                items.push(action(
                    t!("shortcut-close-pane"),
                    "",
                    &format!("Ctrl {shift} X"),
                    Action::ClosePane,
                ));
                items.push(action(
                    t!("shortcut-broadcast"),
                    "",
                    &format!("Ctrl {shift} I"),
                    Action::ToggleBroadcast,
                ));
            }
        }
        if self.can_lock() {
            items.push(action(
                t!("shortcut-lock"),
                "",
                &format!("Ctrl {} L", t!("key-shift")),
                Action::Lock,
            ));
        }
        for (page, name) in [
            (Page::Hosts, t!("page-hosts")),
            (Page::Terminal, t!("page-terminal")),
            (Page::Sftp, t!("page-sftp")),
            (Page::Tunnels, t!("page-tunnels")),
            (Page::Snippets, t!("page-snippets")),
            (Page::Keychain, t!("page-keychain")),
            (Page::Plugins, t!("page-plugins")),
            (Page::Settings, t!("page-settings")),
        ] {
            items.push(action(
                t!("palette-page", name = name),
                "",
                "",
                Action::Page(page),
            ));
        }
        items.push(action(
            t!("palette-install-plugin"),
            "",
            "",
            Action::InstallPlugin,
        ));
        // Sections des plugins, présentées comme telles (nom du plugin dans le détail).
        for (section, title) in self.plugins.sections() {
            let plugin = self
                .plugins
                .page(section)
                .map(|(entry, _)| entry.found.manifest.name.clone())
                .unwrap_or_default();
            items.push(action(
                t!("palette-plugin-section", name = title.as_str()),
                &t!("palette-plugin-detail", plugin = plugin.as_str()),
                "",
                Action::Page(Page::Plugin(section)),
            ));
        }
        // SFTP : hôtes SSH seulement.
        for host in hosts.iter().filter(|h| h.protocol.is_ssh()) {
            items.push(action(
                t!("palette-open-sftp", host = host.name.as_str()),
                "",
                "",
                Action::Sftp(host.id),
            ));
        }

        self.snippet_items(None, &mut items);
        // Mots de passe : seulement ceux de l'hôte de la session affichée (et connectée).
        if let Some(tab) = self.palette_target() {
            for password in self.tab_passwords(tab.id) {
                items.push(Item {
                    group: Filter::Passwords,
                    title: t!("palette-type-password", name = password.name.as_str()),
                    detail: tab.title.clone(),
                    hint: format!("{}  ↵", t!("palette-run-in", title = tab.title.as_str())),
                    status: None,
                    action: Action::Password(tab.id, password.id),
                });
            }
        }
        items
    }

    /// Session connectée visée par les snippets et les mots de passe.
    fn palette_target(&self) -> Option<&crate::tab::Tab> {
        self.palette
            .as_ref()
            .and_then(|p| p.origin)
            .and_then(|id| self.tabs.iter().find(|t| t.id == id && t.is_connected()))
    }

    /// Snippets, tous ou seulement `only` (dans cet ordre).
    fn snippet_items(&self, only: Option<&[u64]>, items: &mut Vec<Item>) {
        let target = self.palette_target();
        let all = self.store.as_ref().map(|s| s.snippets()).unwrap_or(&[]);
        let snippets: Vec<&sshrust_core::Snippet> = match only {
            Some(ids) => ids
                .iter()
                .filter_map(|id| all.iter().find(|s| s.id == *id))
                .collect(),
            None => all.iter().collect(),
        };
        for snippet in snippets {
            items.push(Item {
                group: Filter::Snippets,
                title: snippet.name.clone(),
                detail: snippet
                    .command
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                hint: match target {
                    Some(tab) => format!("{}  ↵", t!("palette-run-in", title = tab.title.as_str())),
                    None => format!("{}  ↵", t!("palette-open")),
                },
                status: None,
                action: Action::Snippet(snippet.id),
            });
        }
    }

    /// Résultats affichés : filtrés, triés par pertinence dans chaque groupe.
    pub(crate) fn palette_results(&self) -> Vec<Item> {
        let Some(state) = &self.palette else {
            return Vec::new();
        };
        let mut scored: Vec<(u32, usize, Item)> = self
            .palette_items()
            .into_iter()
            .enumerate()
            .filter(|(_, item)| state.filter == Filter::All || item.group == state.filter)
            .filter_map(|(i, item)| {
                let title = fuzzy::score(&state.query, &item.title);
                let detail = fuzzy::score_exact(&state.query, &item.detail).map(|s| s / 2);
                let best = title.max(detail)?;
                Some((best, i, item))
            })
            .collect();
        // Groupes dans l'ordre des filtres, puis meilleur score, puis ordre naturel.
        let rank = |g: Filter| Filter::ORDER.iter().position(|f| *f == g).unwrap_or(0);
        scored.sort_by(|a, b| {
            rank(a.2.group)
                .cmp(&rank(b.2.group))
                .then(b.0.cmp(&a.0))
                .then(a.1.cmp(&b.1))
        });
        let mut shown: Vec<Item> = Vec::new();
        for (_, _, item) in scored {
            let in_group = shown.iter().filter(|i| i.group == item.group).count();
            if state.filter != Filter::All || in_group < PER_GROUP {
                shown.push(item);
            }
        }
        shown
    }

    pub(crate) fn palette_update(&mut self, message: PaletteMsg) -> Task<Message> {
        let Some(state) = &mut self.palette else {
            return Task::none();
        };
        match message {
            PaletteMsg::Query(query) => {
                state.query = query;
                state.selected = 0;
            }
            PaletteMsg::Filter(filter) => {
                state.filter = filter;
                state.selected = 0;
            }
            PaletteMsg::Pick(index) => {
                if let Some(item) = self.palette_results().into_iter().nth(index) {
                    return self.run_palette(item.action);
                }
            }
            PaletteMsg::Submit => {
                let index = state.selected;
                if let Some(item) = self.palette_results().into_iter().nth(index) {
                    return self.run_palette(item.action);
                }
            }
            PaletteMsg::Manage => return self.run_palette(Action::Page(Page::Snippets)),
        }
        Task::none()
    }

    /// Touches de navigation quand la palette est ouverte (le champ garde le texte).
    pub(crate) fn palette_key(&mut self, key: &iced::keyboard::Key, shift: bool) -> Task<Message> {
        use iced::keyboard::{Key, key::Named};
        let count = self.palette_results().len();
        let Some(state) = &mut self.palette else {
            return Task::none();
        };
        match key {
            Key::Named(Named::Escape) => {
                self.palette = None;
                return Task::none();
            }
            Key::Named(Named::ArrowDown) if count > 0 => {
                state.selected = (state.selected + 1) % count;
            }
            Key::Named(Named::ArrowUp) if count > 0 => {
                state.selected = (state.selected + count - 1) % count;
            }
            // Fenêtre des snippets : pas d'autre filtre.
            Key::Named(Named::Tab) if state.mode != Mode::Full => return Task::none(),
            Key::Named(Named::Tab) => {
                state.filter = state.filter.cycle(!shift);
                state.selected = 0;
                return iced::widget::operation::focus(PALETTE_INPUT);
            }
            _ => return Task::none(),
        }
        // Le choix reste visible dans la liste (proportionnellement à sa place).
        let y = if count > 1 {
            state.selected as f32 / (count - 1) as f32
        } else {
            0.0
        };
        iced::widget::operation::snap_to(PALETTE_LIST, scrollable::RelativeOffset { x: 0.0, y })
    }

    fn run_palette(&mut self, action: Action) -> Task<Message> {
        let origin = self.palette.take().and_then(|p| p.origin);
        match action {
            Action::Connect(id) => self.update(Message::OpenHost(id)),
            Action::Sftp(id) => self.update(Message::OpenSftp(id)),
            Action::Tab(id) => self.update(Message::Select(id)),
            Action::Page(page) => self.update(Message::ShowPage(page)),
            Action::InstallPlugin => Task::batch([
                self.update(Message::ShowPage(Page::Plugins)),
                iced::widget::operation::focus(crate::plugin_view::PLUGIN_REPO_INPUT),
            ]),
            Action::NewHost => self.update(Message::NewHost),
            Action::Import => self.update(Message::ImportSshConfig),
            Action::Lock => self.lock(),
            Action::Password(tab, id) => {
                self.set_active(Some(tab));
                self.type_password(tab, id)
            }
            Action::ToggleButtonBar => {
                self.toggle_button_bar();
                Task::none()
            }
            Action::SplitPane(axis) => {
                let _ = self.update(Message::ShowPage(Page::Terminal));
                self.update(Message::SplitPane(axis))
            }
            Action::ClosePane => self.update(Message::ClosePane),
            Action::ToggleBroadcast => self.update(Message::ToggleBroadcast),
            Action::OpenLocal => self.open_local(),
            Action::NewSnippet => {
                let _ = self.update(Message::ShowPage(Page::Snippets));
                self.update(Message::Snippets(crate::snippets::SnippetMsg::New))
            }
            Action::NewTunnel => {
                let _ = self.update(Message::ShowPage(Page::Tunnels));
                self.update(Message::Tunnels(crate::tunnels::TunnelMsg::New))
            }
            Action::Snippet(id) => {
                let snippet = self
                    .store
                    .as_ref()
                    .ok()
                    .and_then(|s| s.snippet(id))
                    .cloned();
                let target = origin.and_then(|id| {
                    self.tabs
                        .iter_mut()
                        .find(|t| t.id == id && t.is_connected())
                });
                match (snippet, target) {
                    // UNE session, celle qui était affichée : envoi direct, on y reste.
                    (Some(snippet), Some(tab)) => {
                        tab.send_snippet(&snippet.command, snippet.run);
                        let id = tab.id;
                        self.set_active(Some(id));
                        Task::none()
                    }
                    // Pas de session : le snippet s'ouvre dans sa page.
                    _ => {
                        let _ = self.update(Message::ShowPage(Page::Snippets));
                        self.update(Message::Snippets(crate::snippets::SnippetMsg::Select(id)))
                    }
                }
            }
        }
    }

    /// Palette par-dessus l'application.
    pub(crate) fn palette_overlay<'a>(
        &'a self,
        base: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let Some(state) = &self.palette else {
            return base;
        };
        let t = &self.theme;
        let c = t.colors;
        let f = Message::Palette;
        let results = self.palette_results();

        let snippets_only = state.mode != Mode::Full;
        let placeholder = if snippets_only {
            t!("palette-snippets-search")
        } else {
            t!("palette-search")
        };
        let input = text_input(&placeholder, &state.query)
            .id(PALETTE_INPUT)
            .on_input(|q| Message::Palette(PaletteMsg::Query(q)))
            .on_submit(f(PaletteMsg::Submit))
            .size(t.text.xl)
            .padding(0)
            .style(move |_, _| text_input::Style {
                background: Background::Color(Color::TRANSPARENT),
                border: Border::default(),
                icon: c.text_muted,
                placeholder: c.text_subtle,
                value: c.text,
                selection: c.primary_tint,
            });
        let escape = ui::pill(
            t,
            text(t!("key-escape")).size(t.text.xs).color(c.text_muted),
            c.surface_2,
        );
        let top = row![input, escape]
            .spacing(t.spacing.x(2.0))
            .align_y(Alignment::Center)
            .padding([t.spacing.x(2.5), t.spacing.x(4.0)]);

        let mut filters = row![].spacing(t.spacing.x(1.0));
        if snippets_only {
            let to = match self.palette_target() {
                Some(tab) => t!("palette-snippets-to", title = tab.title.as_str()),
                None => t!("palette-snippets-no-session"),
            };
            filters = filters.push(
                row![
                    text(t!("page-snippets"))
                        .size(t.text.md)
                        .font(ui::SEMIBOLD)
                        .color(c.text),
                    text(to).size(t.text.md).color(c.text_muted),
                ]
                .spacing(t.spacing.x(1.5))
                .padding([t.spacing.x(0.75), t.spacing.x(1.0)]),
            );
        }
        for filter in Filter::ORDER.into_iter().filter(|_| !snippets_only) {
            let on = state.filter == filter;
            filters = filters.push(
                mouse_area(
                    container(text(filter.label()).size(t.text.md).color(if on {
                        c.primary
                    } else {
                        c.text_muted
                    }))
                    .padding([t.spacing.x(0.75), t.spacing.x(2.0)])
                    .style(move |_| {
                        ui::surface(
                            if on {
                                c.primary_tint
                            } else {
                                Color::TRANSPARENT
                            },
                            None,
                        )
                    }),
                )
                .on_press(f(PaletteMsg::Filter(filter)))
                .interaction(iced::mouse::Interaction::Pointer),
            );
        }

        let mut list = column![].spacing(t.spacing.x(0.25));
        let mut group = None;
        for (i, item) in results.iter().enumerate() {
            // Fenêtre des snippets : un seul groupe, déjà nommé dans le titre.
            if group != Some(item.group) && !snippets_only {
                group = Some(item.group);
                list = list.push(
                    container(
                        text(item.group.label().to_uppercase())
                            .size(t.text.xs)
                            .color(c.text_subtle),
                    )
                    .padding([t.spacing.x(1.5), t.spacing.x(2.5)]),
                );
            }
            list = list.push(self.palette_row(i, item, i == state.selected));
        }
        let body: Element<'_, Message> = if results.is_empty() {
            container(
                text(t!("home-no-result"))
                    .size(t.text.base)
                    .color(c.text_muted),
            )
            .center_x(Length::Fill)
            .padding(t.spacing.x(4.0))
            .into()
        } else {
            scrollable(list.padding([t.spacing.x(1.0), t.spacing.x(1.5)]))
                .id(PALETTE_LIST)
                .height(Length::Fill)
                .into()
        };
        let line = || {
            container(Space::new())
                .height(1)
                .width(Length::Fill)
                .style(move |_| ui::surface(c.border, None))
        };
        let help: Element<'_, Message> = if snippets_only {
            row![
                text(t!("palette-snippets-help"))
                    .size(t.text.sm)
                    .color(c.text_subtle)
                    .width(Length::Fill),
                ui::link_button(
                    t,
                    t!("palette-snippets-manage"),
                    Some(f(PaletteMsg::Manage))
                ),
            ]
            .align_y(Alignment::Center)
            .into()
        } else {
            text(t!("palette-help"))
                .size(t.text.sm)
                .color(c.text_subtle)
                .into()
        };
        let card = container(
            column![
                top,
                line(),
                container(filters).padding([t.spacing.x(1.75), t.spacing.x(3.0)]),
                body,
                line(),
                container(help).padding([t.spacing.x(2.0), t.spacing.x(4.0)]),
            ]
            .height(Length::Fill),
        )
        .width(680)
        .height(600)
        .style(move |_| ui::modal(t));
        let backdrop = Color { a: 0.85, ..c.veil };
        stack![
            base,
            opaque(
                mouse_area(
                    container(opaque(card))
                        .center_x(Length::Fill)
                        .padding(iced::Padding {
                            top: 120.0,
                            ..iced::Padding::ZERO
                        })
                        .height(Length::Fill)
                        .style(move |_| ui::surface(backdrop, None))
                )
                .on_press(Message::ClosePalette)
            ),
        ]
        .into()
    }

    fn palette_row<'a>(
        &'a self,
        index: usize,
        item: &Item,
        selected: bool,
    ) -> Element<'a, Message> {
        let t = &self.theme;
        let c = t.colors;
        let mut left = row![].spacing(t.spacing.x(2.0)).align_y(Alignment::Center);
        left = left.push(match item.status {
            Some(status) => ui::status_dot(t, status),
            None => Space::new().width(8).into(),
        });
        let mut texts = column![text(item.title.clone()).size(t.text.base).color(c.text)]
            .spacing(t.spacing.x(0.25));
        if !item.detail.is_empty() {
            let detail = text(item.detail.clone())
                .size(t.text.sm)
                .color(c.text_muted);
            texts = texts.push(if item.group == Filter::Snippets {
                detail.font(crate::fonts::MONO)
            } else {
                detail
            });
        }
        let hint = text(item.hint.clone()).size(t.text.md).color(if selected {
            c.primary
        } else {
            c.text_subtle
        });
        let radius = t.radius.md;
        mouse_area(
            container(
                row![left.push(texts).width(Length::Fill), hint]
                    .align_y(Alignment::Center)
                    .spacing(t.spacing.x(2.0)),
            )
            .padding([t.spacing.x(1.25), t.spacing.x(2.5)])
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: selected.then_some(Background::Color(c.primary_tint)),
                border: Border {
                    radius: radius.into(),
                    ..Border::default()
                },
                ..container::Style::default()
            }),
        )
        .on_press(Message::Palette(PaletteMsg::Pick(index)))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use iced::keyboard::{Key, Location, Modifiers, key::Named};
    use sshrust_core::{Host, HostAuth, HostStore, Snippet};
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;
    use crate::session::{Command, SessionEvent};
    use crate::settings::Settings;

    fn app() -> App {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-palette-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut store = HostStore::load(dir.join("hosts.toml")).unwrap();
        for (id, name) in [(1, "prod-api"), (2, "prod-db"), (3, "staging")] {
            store.upsert(Host {
                passwords: Vec::new(),
                id,
                name: name.into(),
                address: format!("{name}.example"),
                port: 22,
                user: "deploy".into(),
                auth: HostAuth::Agent,
                group: Some("Production".into()),
                tags: Vec::new(),
                fingerprint: None,
                last_connected: None,
                tunnels: Vec::new(),
                jump: None,
                import_jump: None,
                highlights: Vec::new(),
                buttons: Vec::new(),
                log: false,
                color: None,
                actions: Vec::new(),
                protocol: Default::default(),
                serial: None,
            });
        }
        store.upsert_snippet(Snippet {
            id: 1,
            name: "Espace disque".into(),
            command: "df -h".into(),
            run: true,
        });
        let mut app = App::with(None, Settings::default(), None);
        app.store = Ok(store);
        app
    }

    fn press(app: &mut App, key: Key, modifiers: Modifiers) {
        let _ = app.key(&key, &key, Location::Standard, modifiers, None);
    }

    fn ctrl_k(app: &mut App, shift: bool) {
        let mut modifiers = Modifiers::CTRL;
        if shift {
            modifiers |= Modifiers::SHIFT;
        }
        press(app, Key::Character("k".into()), modifiers);
    }

    fn query(app: &mut App, text: &str) {
        let _ = app.update(Message::Palette(PaletteMsg::Query(text.into())));
    }

    fn titles(app: &App) -> Vec<String> {
        app.palette_results().into_iter().map(|i| i.title).collect()
    }

    /// Ajoute une session de terminal connectée (id 7) et l'affiche.
    fn with_session(app: &mut App) -> tokio::sync::mpsc::UnboundedReceiver<Command> {
        let mut tab = crate::tab::tests::tab();
        tab.id = 7;
        tab.title = "prod-api".into();
        let (sender, receiver) = unbounded_channel();
        tab.on_session(SessionEvent::Ready(sender, None));
        app.tabs.push(tab);
        app.set_active(Some(7));
        receiver
    }

    #[test]
    fn ctrl_k_is_left_to_the_shell_in_a_terminal() {
        let mut app = app();
        ctrl_k(&mut app, false);
        assert!(app.palette.is_some(), "hors terminal : Ctrl+K");
        let _ = app.update(Message::ClosePalette);
        let _ = with_session(&mut app);
        ctrl_k(&mut app, false);
        assert!(
            app.palette.is_none(),
            "dans un terminal, Ctrl+K reste au shell"
        );
        ctrl_k(&mut app, true);
        assert!(app.palette.is_some(), "Ctrl+Maj+K partout");
        press(&mut app, Key::Named(Named::Escape), Modifiers::empty());
        assert!(app.palette.is_none());
    }

    #[test]
    fn search_is_approximate_and_grouped() {
        let mut app = app();
        ctrl_k(&mut app, false);
        query(&mut app, "prd");
        let found = titles(&app);
        assert_eq!(
            &found[..2],
            ["prod-api", "prod-db"],
            "hôtes d'abord : {found:?}"
        );
        assert!(found.iter().any(|t| t == "Ouvrir le SFTP sur prod-api"));
        query(&mut app, "reglages");
        assert_eq!(titles(&app), ["Page Réglages"]);
        query(&mut app, "zzz");
        assert!(titles(&app).is_empty());
    }

    #[test]
    fn tab_changes_the_filter() {
        let mut app = app();
        ctrl_k(&mut app, false);
        press(&mut app, Key::Named(Named::Tab), Modifiers::empty());
        assert_eq!(app.palette.as_ref().unwrap().filter, Filter::Hosts);
        assert!(
            app.palette_results()
                .iter()
                .all(|i| i.group == Filter::Hosts)
        );
        press(&mut app, Key::Named(Named::Tab), Modifiers::SHIFT);
        assert_eq!(app.palette.as_ref().unwrap().filter, Filter::All);
    }

    #[test]
    fn everything_opens_from_the_keyboard() {
        let mut app = app();
        ctrl_k(&mut app, false);
        query(&mut app, "page");
        // Pages : Hôtes, Terminal, SFTP, Tunnels… : on descend jusqu'à Tunnels.
        for _ in 0..3 {
            press(&mut app, Key::Named(Named::ArrowDown), Modifiers::empty());
        }
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        assert!(app.palette.is_none());
        assert_eq!(app.current_page(), Page::Tunnels);

        ctrl_k(&mut app, false);
        query(&mut app, "nouveau snippet");
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        assert_eq!(app.current_page(), Page::Snippets);
        assert!(app.snippets.draft.as_ref().is_some_and(|d| d.id == 0));
    }

    #[test]
    fn a_snippet_goes_to_the_session_that_was_shown() {
        let mut app = app();
        let mut session = with_session(&mut app);
        ctrl_k(&mut app, true);
        query(&mut app, "disque");
        let item = app.palette_results().into_iter().next().unwrap();
        assert_eq!(item.hint, "Exécuter dans prod-api  ↵");
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        let mut sent = Vec::new();
        while let Ok(command) = session.try_recv() {
            if let Command::Write(bytes) = command {
                sent.push(bytes);
            }
        }
        assert_eq!(sent, [b"df -h\r".to_vec()]);
        assert_eq!(app.active, Some(7), "on reste dans la session");
    }

    #[test]
    fn without_a_session_a_snippet_opens_in_its_page() {
        let mut app = app();
        ctrl_k(&mut app, false);
        query(&mut app, "disque");
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        assert_eq!(app.current_page(), Page::Snippets);
        assert_eq!(app.snippets.draft.as_ref().map(|d| d.id), Some(1));
    }
    #[test]
    fn ctrl_shift_s_opens_the_snippets_window_without_typing_in_the_shell() {
        let mut app = app();
        let mut session = with_session(&mut app);
        press(
            &mut app,
            Key::Character("s".into()),
            Modifiers::CTRL | Modifiers::SHIFT,
        );
        let state = app.palette.as_ref().expect("fenêtre ouverte");
        assert_eq!(state.mode, Mode::Snippets(None));
        assert_eq!(titles(&app), ["Espace disque"], "snippets seulement");
        press(&mut app, Key::Named(Named::Tab), Modifiers::empty());
        assert_eq!(app.palette.as_ref().unwrap().filter, Filter::Snippets);
        press(&mut app, Key::Named(Named::Escape), Modifiers::empty());
        assert!(app.palette.is_none());
        // (L'ouverture de la session envoie sa taille : seuls les envois comptent.)
        assert!(
            std::iter::from_fn(|| session.try_recv().ok())
                .all(|c| !matches!(c, Command::Write(_) | Command::WriteSecret(_))),
            "rien n'est parti vers le shell"
        );
    }

    #[test]
    fn more_lists_the_bar_in_its_order_and_sends_to_that_session() {
        let mut app = app();
        let mut session = with_session(&mut app);
        let store = app.store.as_mut().unwrap();
        for (id, name, command) in [(2, "Journaux", "journalctl -f"), (3, "Charge", "uptime")] {
            store.upsert_snippet(Snippet {
                id,
                name: name.into(),
                command: command.into(),
                run: true,
            });
        }
        let mut host = store.hosts()[0].clone();
        assert_eq!(host.id, 1, "hôte de la session de test");
        host.buttons = vec![3, 1];
        store.upsert(host);
        let _ = app.update(Message::ButtonsMore(7));
        assert_eq!(
            titles(&app),
            ["Charge", "Espace disque"],
            "ordre de la barre"
        );
        query(&mut app, "journ");
        assert!(
            titles(&app).is_empty(),
            "un snippet hors de la barre n'est pas proposé"
        );
        query(&mut app, "");
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        let mut sent = Vec::new();
        while let Ok(command) = session.try_recv() {
            if let Command::Write(bytes) = command {
                sent.push(bytes);
            }
        }
        assert_eq!(sent, [b"uptime\r".to_vec()]);
    }

    #[test]
    fn manage_opens_the_snippets_page() {
        let mut app = app();
        let _ = app.open_snippets(None, None);
        let _ = app.update(Message::Palette(PaletteMsg::Manage));
        assert!(app.palette.is_none());
        assert_eq!(app.current_page(), Page::Snippets);
    }

    #[test]
    fn the_plugins_page_opens_from_the_palette_and_hides_the_host_list_keys() {
        let mut app = app();
        ctrl_k(&mut app, true);
        query(&mut app, "installer un plugin");
        assert_eq!(titles(&app)[0], "Installer un plugin depuis GitHub");
        let _ = app.update(Message::Palette(PaletteMsg::Submit));
        assert_eq!(app.current_page(), Page::Plugins);
        let _ = app.view();

        // Un hôte sélectionné dans la liste cachée : Suppr ne propose pas de le supprimer,
        // Entrée ne le connecte pas.
        app.selected = app.store.as_ref().unwrap().hosts().first().map(|h| h.id);
        press(&mut app, Key::Named(Named::Delete), Modifiers::empty());
        press(&mut app, Key::Named(Named::Enter), Modifiers::empty());
        assert!(app.modal.is_none());
        assert!(app.tabs.is_empty());
        let _ = app.update(Message::ShowPage(Page::Hosts));
        press(&mut app, Key::Named(Named::Delete), Modifiers::empty());
        assert!(app.modal.is_some());
    }
}
