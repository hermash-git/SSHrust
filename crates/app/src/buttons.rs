//! Barre de boutons (étape 19) : sous le terminal, un bouton par snippet choisi pour l'hôte ;
//! un clic envoie la commande à la session affichée (jamais ailleurs, sans confirmation).
//! Les boutons sont des identifiants de snippets (`Host::buttons`) : pas de copie, donc un
//! snippet modifié met ses boutons à jour et un snippet supprimé disparaît des barres.

use std::fmt;

use iced::widget::{Space, button, column, container, pick_list, row, text, tooltip};
use iced::{Alignment, Background, Border, Element, Length};
use sshrust_core::{HostStore, MAX_BUTTONS, Snippet};

use crate::theme::Theme;
use crate::{fonts, t, ui};

/// Snippet proposé dans la liste du formulaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnippetChoice {
    pub id: u64,
    pub name: String,
}

impl fmt::Display for SnippetChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// Tous les snippets enregistrés, dans l'ordre de la page Snippets.
pub fn choices(store: &HostStore) -> Vec<SnippetChoice> {
    store
        .snippets()
        .iter()
        .map(|s| SnippetChoice {
            id: s.id,
            name: s.name.clone(),
        })
        .collect()
}

/// Snippets de la barre d'un hôte, dans l'ordre ; un identifiant inconnu est ignoré.
pub fn bar_snippets<'a>(store: &'a HostStore, buttons: &[u64]) -> Vec<&'a Snippet> {
    buttons.iter().filter_map(|&id| store.snippet(id)).collect()
}

/// Modification de la barre dans le formulaire d'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ButtonEdit {
    Add(SnippetChoice),
    Remove(usize),
    /// Remonte le bouton d'un rang (vers la gauche de la barre).
    Raise(usize),
}

impl ButtonEdit {
    /// Applique la modification ; un doublon ou un bouton au-delà de [`MAX_BUTTONS`] est
    /// ignoré.
    pub fn apply(self, buttons: &mut Vec<u64>) {
        match self {
            Self::Add(choice) => {
                if !buttons.contains(&choice.id) && buttons.len() < MAX_BUTTONS {
                    buttons.push(choice.id);
                }
            }
            Self::Remove(i) if i < buttons.len() => {
                buttons.remove(i);
            }
            Self::Raise(i) if i > 0 && i < buttons.len() => buttons.swap(i - 1, i),
            Self::Remove(_) | Self::Raise(_) => {}
        }
    }
}

/// Barre affichée sous le terminal : boutons (désactivés hors connexion), puis « Modifier »
/// qui ouvre la section Boutons de l'hôte. Trop de boutons : ceux qui tiennent ENTIERS,
/// puis « ⋯ » (`on_more`) qui ouvre la fenêtre des snippets sur les boutons de la barre.
pub fn bar<'a, M: Clone + 'a>(
    t: &Theme,
    snippets: &[&'a Snippet],
    connected: bool,
    on_press: impl Fn(u64) -> M,
    on_more: M,
    on_edit: M,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    let mut buttons: Vec<Element<'a, M>> = Vec::with_capacity(snippets.len());
    for snippet in snippets {
        let label = button(
            text(snippet.name.as_str())
                .size(t.text.md)
                .font(ui::SEMIBOLD),
        )
        .padding([t.spacing.x(0.5), t.spacing.x(1.5)])
        .on_press_maybe(connected.then(|| on_press(snippet.id)))
        .style(move |_, status| bar_style(&c, radius, status));
        // Bulle : la commande envoyée (première ligne, sans la révéler en entier).
        let command = snippet.command.lines().next().unwrap_or_default();
        let more = snippet.command.lines().count() > 1;
        let tip = container(
            text(if more {
                format!("{command} …")
            } else {
                command.to_owned()
            })
            .font(fonts::MONO)
            .size(t.text.sm)
            .color(c.text),
        )
        .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
        .style(move |_| ui::surface(c.surface_2, Some(c.border_strong)));
        buttons.push(tooltip(label, tip, tooltip::Position::Top).gap(6).into());
    }
    // « ⋯ » a le cadre des boutons de la barre : on voit que c'est un bouton.
    let more = button(text("⋯").size(t.text.md).font(ui::SEMIBOLD))
        .padding([t.spacing.x(0.5), t.spacing.x(1.25)])
        .on_press(on_more)
        .style(move |_, status| bar_style(&c, radius, status));
    let more = tooltip(
        more,
        container(text(t!("buttons-more")).size(t.text.sm).color(c.text))
            .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
            .style(move |_| ui::surface(c.surface_2, Some(c.border_strong))),
        tooltip::Position::Top,
    )
    .gap(6);
    let list = crate::overflow::Overflow::new(buttons, more, t.spacing.x(0.75));
    container(
        row![list, ui::ghost_button(t, t!("buttons-edit"), Some(on_edit)),]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
    )
    .height(t.layout.button_bar_height)
    .width(Length::Fill)
    .padding([0.0, t.layout.terminal_padding])
    .align_y(Alignment::Center)
    // Rien ne dépasse de la barre, même dans un volet plus étroit que « Modifier ».
    .clip(true)
    .style(move |_| iced::widget::container::Style {
        background: Some(Background::Color(c.terminal)),
        border: Border {
            color: c.border,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..iced::widget::container::Style::default()
    })
    .into()
}

/// Cadre des boutons de la barre (et de « ⋯ »).
fn bar_style(c: &crate::theme::Colors, radius: f32, status: button::Status) -> button::Style {
    let (background, border, text_color) = match status {
        button::Status::Active => (c.surface_2, c.border_strong, c.text),
        button::Status::Hovered | button::Status::Pressed => (c.surface_2, c.primary, c.text),
        button::Status::Disabled => (c.surface, c.border, c.text_subtle),
    };
    button::Style {
        background: Some(Background::Color(background)),
        text_color,
        border: Border {
            color: border,
            width: 1.0,
            radius: radius.into(),
        },
        ..button::Style::default()
    }
}

/// Section « Boutons » du formulaire d'hôte : boutons choisis (ordre, suppression) et liste
/// des snippets pour en ajouter.
pub fn editor<'a, M: Clone + 'a>(
    t: &Theme,
    buttons: &'a [u64],
    choices: &'a [SnippetChoice],
    on: impl Fn(ButtonEdit) -> M + 'a,
) -> Element<'a, M> {
    let c = t.colors;
    let mut list = column![].spacing(t.spacing.x(0.75));
    for (i, id) in buttons.iter().enumerate() {
        let name = choices
            .iter()
            .find(|s| s.id == *id)
            .map_or("?", |s| s.name.as_str());
        list = list.push(
            row![
                text(name)
                    .size(t.text.base)
                    .color(c.text)
                    .width(Length::Fill),
                ui::ghost_button(t, "↑", (i > 0).then(|| on(ButtonEdit::Raise(i)))),
                ui::ghost_button(t, t!("common-delete"), Some(on(ButtonEdit::Remove(i)))),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        );
    }
    if buttons.is_empty() {
        list = list.push(ui::caption(t, t!("buttons-none")));
    }
    let available: Vec<SnippetChoice> = choices
        .iter()
        .filter(|s| !buttons.contains(&s.id))
        .cloned()
        .collect();
    let add: Element<'a, M> = if choices.is_empty() {
        ui::caption(t, t!("buttons-no-snippets"))
    } else if buttons.len() >= MAX_BUTTONS {
        ui::caption(t, t!("buttons-full", max = MAX_BUTTONS))
    } else if available.is_empty() {
        ui::caption(t, t!("buttons-all-used"))
    } else {
        pick_list(available, None::<SnippetChoice>, move |s| {
            on(ButtonEdit::Add(s))
        })
        .placeholder(t!("buttons-add"))
        .text_size(t.text.base)
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
        .width(Length::Fill)
        .style(ui::pick_list_style(t))
        .into()
    };
    column![list, Space::new().height(t.spacing.x(0.5)), add]
        .spacing(t.spacing.x(1.0))
        .into()
}

#[cfg(test)]
mod tests {
    use sshrust_core::{Host, HostAuth};
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::app::{App, Message};
    use crate::session::{Command, SessionEvent};
    use crate::settings::Settings;

    fn host(name: &str, buttons: Vec<u64>) -> Host {
        Host {
            passwords: Vec::new(),
            id: 0,
            name: name.into(),
            address: format!("{name}.example"),
            port: 22,
            user: "admin".into(),
            auth: HostAuth::Agent,
            group: None,
            tags: Vec::new(),
            fingerprint: None,
            last_connected: None,
            tunnels: Vec::new(),
            jump: None,
            import_jump: None,
            highlights: Vec::new(),
            buttons,
            log: false,
            color: None,
            actions: Vec::new(),
            protocol: Default::default(),
            serial: None,
        }
    }

    /// Deux hôtes aux barres différentes (« r1 » : Disque ; « r2 » : Uptime puis Disque),
    /// une session connectée par hôte (onglets 1 et 2) et une session déconnectée de r2 (3).
    fn app() -> (App, Vec<UnboundedReceiver<Command>>) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sshrust-buttons-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut store = HostStore::load(dir.join("hosts.toml")).unwrap();
        let snippet = |id: u64, name: &str, command: &str| Snippet {
            id,
            name: name.into(),
            command: command.into(),
            run: true,
        };
        let disk = store.upsert_snippet(snippet(1, "Disque", "df -h"));
        let up = store.upsert_snippet(snippet(2, "Uptime", "uptime"));
        let mut add = |id, name: &str, buttons| {
            store.upsert(Host {
                id,
                ..host(name, buttons)
            })
        };
        let r1 = add(1, "r1", vec![disk]);
        let r2 = add(2, "r2", vec![up, disk]);
        let mut app = App::with(None, Settings::default(), None);
        app.store = Ok(store);
        let mut receivers = Vec::new();
        for (id, host_id) in [(1, r1), (2, r2), (3, r2)] {
            let mut tab = crate::tab::tests::tab();
            tab.id = id;
            tab.connection.host_id = host_id;
            if id != 3 {
                let (sender, receiver) = unbounded_channel();
                tab.on_session(SessionEvent::Ready(sender, None));
                receivers.push(receiver);
            }
            app.tabs.push(tab);
        }
        app.resize_tabs();
        (app, receivers)
    }

    fn written(receiver: &mut UnboundedReceiver<Command>) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(command) = receiver.try_recv() {
            if let Command::Write(bytes) = command {
                out.push(bytes);
            }
        }
        out
    }

    fn names(app: &App, tab: usize) -> Vec<String> {
        let store = app.store.as_ref().unwrap();
        let host = store.get(app.tabs[tab].connection.host_id).unwrap();
        bar_snippets(store, &host.buttons)
            .iter()
            .map(|s| s.name.clone())
            .collect()
    }

    #[test]
    fn two_hosts_have_their_own_bar() {
        let (app, _) = app();
        assert_eq!(names(&app, 0), ["Disque"]);
        assert_eq!(names(&app, 1), ["Uptime", "Disque"]);
    }

    #[test]
    fn a_button_sends_its_command_to_its_session_only() {
        let (mut app, mut receivers) = app();
        let (disk, up) = (1, 2);
        let _ = app.update(Message::ButtonPressed(2, up));
        assert_eq!(written(&mut receivers[1]), [b"uptime\r".to_vec()]);
        assert!(written(&mut receivers[0]).is_empty(), "autre session");
        // Un snippet qui n'est pas dans la barre de l'hôte de cette session : rien.
        let _ = app.update(Message::ButtonPressed(1, up));
        assert!(written(&mut receivers[0]).is_empty());
        let _ = app.update(Message::ButtonPressed(1, disk));
        assert_eq!(written(&mut receivers[0]), [b"df -h\r".to_vec()]);
        // Session déconnectée : rien ne part (et rien ne plante).
        let _ = app.update(Message::ButtonPressed(3, disk));
        assert!(receivers.iter_mut().all(|r| written(r).is_empty()));
    }

    #[test]
    fn the_bar_takes_room_only_where_it_is_shown_and_can_be_hidden() {
        let (mut app, mut receivers) = app();
        let rows = |app: &App, tab: usize| app.tabs[tab].engine.size().1;
        let with_bar = rows(&app, 0);
        // Un hôte sans bouton : pleine hauteur.
        let mut bare = app.store.as_ref().unwrap().get(1).unwrap().clone();
        bare.buttons.clear();
        app.store.as_mut().unwrap().upsert(bare);
        app.resize_tabs();
        let without = rows(&app, 0);
        assert!(without > with_bar, "{without} > {with_bar}");
        assert_eq!(rows(&app, 1), with_bar, "l'autre hôte garde sa barre");
        // Masquée partout : pleine hauteur, et un clic ne part plus.
        let _ = app.update(Message::ToggleButtonBar);
        assert!(!app.settings.show_button_bar);
        assert_eq!(rows(&app, 1), without);
        let _ = app.update(Message::ButtonPressed(2, 2));
        assert!(written(&mut receivers[1]).is_empty());
        let _ = app.update(Message::ToggleButtonBar);
        assert_eq!(rows(&app, 1), with_bar);
    }

    fn choice(id: u64) -> SnippetChoice {
        SnippetChoice {
            id,
            name: format!("s{id}"),
        }
    }

    #[test]
    fn edits_keep_order_refuse_duplicates_and_stop_at_the_limit() {
        let mut buttons = Vec::new();
        ButtonEdit::Add(choice(3)).apply(&mut buttons);
        ButtonEdit::Add(choice(7)).apply(&mut buttons);
        ButtonEdit::Add(choice(3)).apply(&mut buttons);
        assert_eq!(buttons, [3, 7]);
        ButtonEdit::Raise(1).apply(&mut buttons);
        assert_eq!(buttons, [7, 3]);
        ButtonEdit::Raise(0).apply(&mut buttons);
        ButtonEdit::Raise(9).apply(&mut buttons);
        ButtonEdit::Remove(9).apply(&mut buttons);
        assert_eq!(buttons, [7, 3]);
        ButtonEdit::Remove(0).apply(&mut buttons);
        assert_eq!(buttons, [3]);
        for id in 100..200 {
            ButtonEdit::Add(choice(id)).apply(&mut buttons);
        }
        assert_eq!(buttons.len(), MAX_BUTTONS);
    }
}
