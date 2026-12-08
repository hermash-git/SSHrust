//! Composants réutilisables. Toutes les couleurs et tailles viennent de [`Theme`].

use iced::widget::{Space, button, column, container, row, text, text_input};
use iced::{Alignment, Background, Border, Color, Element, Length, border};

use crate::theme::{Colors, Theme};

/// État affiché par une pastille (les couleurs de statut sont réservées aux états).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Connexion en cours : orange.
    Pending,
    /// Connecté : vert.
    Ok,
    /// Erreur ou session terminée : rouge.
    Error,
    /// Neutre (hors ligne, inconnu) : gris.
    Idle,
}

impl Status {
    pub fn color(self, c: &Colors) -> Color {
        match self {
            Self::Pending => c.warning,
            Self::Ok => c.success,
            Self::Error => c.error,
            Self::Idle => c.text_subtle,
        }
    }
}

/// Fond uni (et éventuellement bordure) pour un `container`.
pub fn surface(background: Color, border_color: Option<Color>) -> container::Style {
    container::Style {
        background: Some(Background::Color(background)),
        border: Border {
            color: border_color.unwrap_or(Color::TRANSPARENT),
            width: if border_color.is_some() { 1.0 } else { 0.0 },
            radius: 0.0.into(),
        },
        ..container::Style::default()
    }
}

/// Pastille ronde de 8 px.
pub fn status_dot<'a, M: 'a>(t: &Theme, status: Status) -> Element<'a, M> {
    let color = status.color(&t.colors);
    container(Space::new())
        .width(8)
        .height(8)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: 4.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Bouton principal (fond sarcelle). `on_press = None` : désactivé.
pub fn primary_button<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    button(text(label).size(t.text.md))
        .padding([t.spacing.x(1.0), t.spacing.x(2.0)])
        .on_press_maybe(on_press)
        .style(move |_, status| {
            let (background, text_color) = match status {
                button::Status::Active => (c.primary, c.on_primary),
                button::Status::Hovered | button::Status::Pressed => (c.accent, c.on_primary),
                button::Status::Disabled => (c.surface_2, c.text_subtle),
            };
            button::Style {
                background: Some(Background::Color(background)),
                text_color,
                border: Border {
                    radius: radius.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// Bouton d'action destructrice (suppression).
pub fn danger_button<'a, M: Clone + 'a>(
    t: &Theme,
    label: &'a str,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    button(text(label).size(t.text.md))
        .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
        .on_press_maybe(on_press)
        .style(move |_, status| {
            let (background, text_color) = match status {
                button::Status::Active => (c.error_tint, c.error),
                button::Status::Hovered | button::Status::Pressed => (c.error, c.background),
                button::Status::Disabled => (c.surface_2, c.text_subtle),
            };
            button::Style {
                background: Some(Background::Color(background)),
                text_color,
                border: Border {
                    radius: radius.into(),
                    ..Border::default()
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// Bouton discret (texte seul, fond au survol).
pub fn ghost_button<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    button(text(label).size(t.text.md))
        .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
        .on_press_maybe(on_press)
        .style(move |_, status| ghost_style(&c, radius, status))
        .into()
}

fn ghost_style(c: &Colors, radius: f32, status: button::Status) -> button::Style {
    let (background, text_color) = match status {
        button::Status::Active => (None, c.text_muted),
        button::Status::Hovered | button::Status::Pressed => {
            (Some(Background::Color(c.surface_2)), c.text)
        }
        button::Status::Disabled => (None, c.text_subtle),
    };
    button::Style {
        background,
        text_color,
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

/// Onglet de la barre d'onglets : pastille facultative, libellé, bouton de fermeture facultatif.
pub fn tab<'a, M: Clone + 'a>(
    t: &Theme,
    label: String,
    status: Option<Status>,
    active: bool,
    on_select: M,
    on_close: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let mut content = row![].spacing(t.spacing.x(1.0)).align_y(Alignment::Center);
    if let Some(status) = status {
        content = content.push(status_dot(t, status));
    }
    let label_color = if active { c.text } else { c.text_muted };
    content = content.push(text(label).size(t.text.md).color(label_color));

    // Contenu centré verticalement (sinon le libellé se colle en haut de l'onglet).
    let content = container(content)
        .height(Length::Fill)
        .align_y(Alignment::Center);
    let select = button(content)
        .padding([0.0, t.spacing.x(1.5)])
        .height(Length::Fill)
        .on_press(on_select)
        .style(move |_, _| button::Style {
            background: None,
            text_color: label_color,
            ..button::Style::default()
        });

    let mut inner = row![select].align_y(Alignment::Center).height(Length::Fill);
    if let Some(close) = on_close {
        let radius = t.radius.sm;
        inner = inner.push(
            button(text("×").size(t.text.lg))
                .padding([0.0, t.spacing.x(0.75)])
                .on_press(close)
                .style(move |_, status| ghost_style(&c, radius, status)),
        );
    }

    let radius = t.radius.md;
    container(inner)
        .height(Length::Fill)
        .padding([0.0, t.spacing.x(0.5)])
        .style(move |_| container::Style {
            background: active.then_some(Background::Color(c.terminal)),
            border: Border {
                color: if active { c.border } else { Color::TRANSPARENT },
                width: 1.0,
                radius: border::top(radius),
            },
            ..container::Style::default()
        })
        .into()
}

/// Champ de recherche.
pub fn search_input<'a, M: Clone + 'a>(
    t: &Theme,
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> M + 'a,
) -> Element<'a, M> {
    styled_input(t, text_input(placeholder, value).on_input(on_input), false).into()
}

/// Champ de formulaire ; `invalid` colore la bordure en rouge.
pub fn text_field<'a, M: Clone + 'a>(
    t: &Theme,
    placeholder: &str,
    value: &str,
    invalid: bool,
    on_input: impl Fn(String) -> M + 'a,
) -> Element<'a, M> {
    styled_input(
        t,
        text_input(placeholder, value).on_input(on_input),
        invalid,
    )
    .into()
}

/// Champ masqué (mot de passe, passphrase) ; Entrée déclenche `on_submit`.
pub fn secret_field<'a, M: Clone + 'a>(
    t: &Theme,
    placeholder: &str,
    value: &str,
    id: &'static str,
    on_input: impl Fn(String) -> M + 'a,
    on_submit: M,
) -> Element<'a, M> {
    let input = text_input(placeholder, value)
        .id(id)
        .secure(true)
        .on_input(on_input)
        .on_submit(on_submit);
    styled_input(t, input, false).into()
}

fn styled_input<'a, M: Clone + 'a>(
    t: &Theme,
    input: text_input::TextInput<'a, M>,
    invalid: bool,
) -> text_input::TextInput<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    input
        .size(t.text.md)
        .padding([t.spacing.x(1.0), t.spacing.x(1.5)])
        .style(move |_, status| {
            let border_color = match status {
                _ if invalid => c.error,
                text_input::Status::Focused { .. } => c.primary,
                text_input::Status::Hovered => c.border_strong,
                _ => c.border,
            };
            text_input::Style {
                background: Background::Color(c.surface),
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                icon: c.text_muted,
                placeholder: c.text_subtle,
                value: c.text,
                selection: c.primary_tint,
            }
        })
}

/// État vide : titre, explication courte et action.
pub fn empty_state<'a, M: 'a>(
    t: &Theme,
    title: &'a str,
    body: &'a str,
    action: Element<'a, M>,
) -> Element<'a, M> {
    let c = t.colors;
    container(
        column![
            text(title).size(t.text.h3).color(c.text),
            text(body).size(t.text.base).color(c.text_muted),
            action,
        ]
        .spacing(t.spacing.x(2.0))
        .align_x(Alignment::Center)
        .max_width(420),
    )
    .center(Length::Fill)
    .into()
}

/// Barre de statut en bas de la fenêtre : éléments à gauche et à droite.
pub fn status_bar<'a, M: 'a>(
    t: &Theme,
    left: Element<'a, M>,
    right: Element<'a, M>,
) -> Element<'a, M> {
    let c = t.colors;
    container(
        row![left, Space::new().width(Length::Fill), right]
            .spacing(t.spacing.x(2.0))
            .align_y(Alignment::Center),
    )
    .height(t.layout.status_bar_height)
    .width(Length::Fill)
    .padding([0.0, t.spacing.x(2.0)])
    .align_y(Alignment::Center)
    .style(move |_| container::Style {
        background: Some(Background::Color(c.sidebar)),
        border: Border {
            color: c.border,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

/// Texte secondaire de petite taille (barre de statut, légendes).
pub fn caption<'a, M: 'a>(t: &Theme, content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    text(content)
        .size(t.text.sm)
        .color(t.colors.text_muted)
        .into()
}
