//! Composants réutilisables. Toutes les couleurs et tailles viennent de [`Theme`].

use iced::widget::{Space, button, column, container, pick_list, row, text, text_input, toggler};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, font};

use crate::fonts;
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
    status_dot_color(t, status.color(&t.colors))
}

/// Pastille ronde d'une couleur donnée (repère de dossier ou d'hôte).
pub fn status_dot_color<'a, M: 'a>(_t: &Theme, color: Color) -> Element<'a, M> {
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

/// Trait vertical de couleur (repère d'un hôte sur sa carte).
pub fn color_bar<'a, M: 'a>(color: Color) -> Element<'a, M> {
    container(Space::new())
        .width(4)
        .height(18)
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                radius: 2.0.into(),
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
    let radius = t.radius.md;
    button(text(label).size(t.text.md).font(SEMIBOLD))
        .padding([t.spacing.x(1.25), t.spacing.x(2.0)])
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
    label: impl text::IntoFragment<'a>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    button(text(label).size(t.text.md).font(SEMIBOLD))
        .padding([t.spacing.x(1.25), t.spacing.x(2.0)])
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

/// Onglet en pilule : pastille facultative, libellé, bouton de fermeture facultatif.
/// Arguments séparés plutôt qu'une structure : un seul appelant, la barre d'onglets.
#[allow(clippy::too_many_arguments)]
pub fn tab<'a, M: Clone + 'a>(
    t: &Theme,
    label: String,
    status: Option<Status>,
    active: bool,
    on_select: M,
    on_close: Option<M>,
    on_press: Option<M>,
    // Couleur de repère de l'hôte (production en rouge…) : cadre de l'onglet.
    mark: Option<Color>,
) -> Element<'a, M> {
    let c = t.colors;
    let mut content = row![].spacing(t.spacing.x(1.0)).align_y(Alignment::Center);
    if let Some(status) = status {
        content = content.push(status_dot(t, status));
    }
    let label_color = if active { c.text } else { c.text_muted };
    content = content.push(text(label).size(t.text.md).color(label_color));

    // `on_press` : bouton enfoncé (début d'un glisser), la sélection se fait au relâché.
    let select: Element<'a, M> = match on_press {
        Some(press) => {
            iced::widget::mouse_area(container(content).padding([t.spacing.x(0.875), 0.0]))
                .on_press(press)
                .on_release(on_select)
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        }
        None => button(content)
            .padding([t.spacing.x(0.875), 0.0])
            .on_press(on_select)
            .style(move |_, _| button::Style {
                background: None,
                text_color: label_color,
                ..button::Style::default()
            })
            .into(),
    };

    let mut inner = row![select]
        .spacing(t.spacing.x(0.75))
        .align_y(Alignment::Center);
    if let Some(close) = on_close {
        let radius = t.radius.sm;
        inner = inner.push(
            button(text("×").size(t.text.base))
                .padding([0.0, t.spacing.x(0.5)])
                .on_press(close)
                .style(move |_, status| ghost_style(&c, radius, status)),
        );
    }

    let radius = t.radius.md;
    container(inner)
        .padding([0.0, t.spacing.x(1.5)])
        .style(move |_| container::Style {
            background: active.then_some(Background::Color(c.surface_2)),
            border: Border {
                color: mark.unwrap_or(if active { c.border_strong } else { c.border }),
                width: if mark.is_some() { 2.0 } else { 1.0 },
                radius: radius.into(),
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
/// Champ masqué (secret) sans identifiant de focus.
pub fn masked_field<'a, M: Clone + 'a>(
    t: &Theme,
    placeholder: &str,
    value: &str,
    on_input: impl Fn(String) -> M + 'a,
) -> Element<'a, M> {
    styled_input(
        t,
        text_input(placeholder, value)
            .on_input(on_input)
            .secure(true),
        false,
    )
    .into()
}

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

/// Style des listes déroulantes (même cadre que les champs de saisie).
pub fn pick_list_style(
    t: &Theme,
) -> impl Fn(&iced::Theme, pick_list::Status) -> pick_list::Style + 'static {
    let (c, radius) = (t.colors, t.radius.md);
    move |_, status| pick_list::Style {
        text_color: c.text,
        placeholder_color: c.text_subtle,
        handle_color: c.text_muted,
        background: Background::Color(c.background),
        border: Border {
            color: match status {
                pick_list::Status::Opened { .. } => c.primary,
                pick_list::Status::Hovered => c.border_strong,
                pick_list::Status::Active => c.border,
            },
            width: 1.0,
            radius: radius.into(),
        },
    }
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

/// Champ visible avec identifiant (pour lui donner le focus) ; Entrée déclenche `on_submit`.
pub fn submit_field<'a, M: Clone + 'a>(
    t: &Theme,
    placeholder: &str,
    value: &str,
    id: &'static str,
    on_input: impl Fn(String) -> M + 'a,
    on_submit: M,
) -> Element<'a, M> {
    let input = text_input(placeholder, value)
        .id(id)
        .on_input(on_input)
        .on_submit(on_submit);
    styled_input(t, input, false).into()
}

pub(crate) fn styled_input<'a, M: Clone + 'a>(
    t: &Theme,
    input: text_input::TextInput<'a, M>,
    invalid: bool,
) -> text_input::TextInput<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    input
        .size(t.text.base)
        .padding([t.spacing.x(1.25), t.spacing.x(1.5)])
        .style(move |_, status| {
            let border_color = match status {
                _ if invalid => c.error,
                text_input::Status::Focused { .. } => c.primary,
                text_input::Status::Hovered => c.border_strong,
                _ => c.border,
            };
            text_input::Style {
                background: Background::Color(c.background),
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
    title: impl text::IntoFragment<'a>,
    body: impl text::IntoFragment<'a>,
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
        // La partie droite (état) garde sa largeur ; la gauche (aide) prend le reste et
        // se coupe dans une fenêtre étroite au lieu de pousser l'état sur trois lignes.
        row![container(left).width(Length::Fill).clip(true), right]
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

/// Inter semi-gras (boutons, titres de cartes).
pub const SEMIBOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..fonts::UI
};

/// Bouton secondaire (fond surface 2, bordure).
pub fn secondary_button<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    button(text(label).size(t.text.md).font(SEMIBOLD))
        .padding([t.spacing.x(1.25), t.spacing.x(2.0)])
        .on_press_maybe(on_press)
        .style(move |_, status| {
            let (background, border_color, text_color) = match status {
                button::Status::Active => (c.surface_2, c.border_strong, c.text),
                button::Status::Hovered | button::Status::Pressed => {
                    (c.surface_2, c.text_subtle, c.text)
                }
                button::Status::Disabled => (c.surface, c.border, c.text_subtle),
            };
            button::Style {
                background: Some(Background::Color(background)),
                text_color,
                border: Border {
                    color: border_color,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..button::Style::default()
            }
        })
        .into()
}

/// Lien (texte sarcelle, souligné au survol par un changement de teinte).
pub fn link_button<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    on_press: Option<M>,
) -> Element<'a, M> {
    let c = t.colors;
    button(text(label).size(t.text.md).font(SEMIBOLD))
        .padding(0)
        .on_press_maybe(on_press)
        .style(move |_, status| button::Style {
            background: None,
            text_color: match status {
                button::Status::Active => c.primary,
                button::Status::Hovered | button::Status::Pressed => c.accent,
                button::Status::Disabled => c.text_subtle,
            },
            ..button::Style::default()
        })
        .into()
}

/// Couleur d'une étiquette d'hôte, choisie d'après son nom (comme dans le design :
/// production en rouge, développement en bleu, le reste en violet).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagTone {
    Error,
    Accent,
    Warning,
    Violet,
}

pub fn tag_tone(tag: &str) -> TagTone {
    let tag = tag.trim().to_lowercase();
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| tag.starts_with(p));
    if starts(&["prod", "prd", "live"]) {
        TagTone::Error
    } else if starts(&["dev", "test", "qa", "lab"]) {
        TagTone::Accent
    } else if starts(&["stag", "preprod", "recette"]) {
        TagTone::Warning
    } else {
        TagTone::Violet
    }
}

impl TagTone {
    /// (texte, fond) de l'étiquette.
    pub fn colors(self, c: &Colors) -> (Color, Color) {
        match self {
            Self::Error => (c.error, c.error_tint),
            Self::Accent => (c.accent, c.accent_tint),
            Self::Warning => (c.warning, c.warning_tint),
            Self::Violet => (c.violet, c.violet_tint),
        }
    }
}

/// Étiquette colorée (« prod », « dev »…).
pub fn tag_chip<'a, M: 'a>(t: &Theme, label: &str) -> Element<'a, M> {
    let (fg, bg) = tag_tone(label).colors(&t.colors);
    pill(t, text(label.to_string()).size(t.text.xs).color(fg), bg)
}

/// Pastille de texte arrondie sur un fond donné.
pub fn pill<'a, M: 'a>(t: &Theme, content: impl Into<Element<'a, M>>, bg: Color) -> Element<'a, M> {
    container(content)
        .padding([2.0, t.spacing.x(1.0)])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: 6.0.into(),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Interrupteur avec libellé à gauche (style du design : piste sarcelle quand actif).
pub fn switch<'a, M: Clone + 'a>(
    t: &Theme,
    value: bool,
    on_toggle: impl Fn(bool) -> M + 'a,
) -> Element<'a, M> {
    let c = t.colors;
    toggler(value)
        .size(20)
        .on_toggle(on_toggle)
        .style(move |_, status| {
            let (on, hovered) = match status {
                toggler::Status::Active { is_toggled } => (is_toggled, false),
                toggler::Status::Hovered { is_toggled } => (is_toggled, true),
                toggler::Status::Disabled { is_toggled } => (is_toggled, false),
            };
            toggler::Style {
                background: Background::Color(if on { c.primary } else { c.surface_2 }),
                background_border_width: 1.0,
                background_border_color: match (on, hovered) {
                    (true, _) => c.primary,
                    (false, true) => c.text_subtle,
                    (false, false) => c.border_strong,
                },
                foreground: Background::Color(if on { c.on_primary } else { c.text_muted }),
                foreground_border_width: 0.0,
                foreground_border_color: Color::TRANSPARENT,
                text_color: Some(c.text),
                border_radius: None,
                padding_ratio: 0.15,
            }
        })
        .into()
}

/// Sélecteur segmenté : une rangée d'options, celle qui est choisie sur fond surface 2.
pub fn segmented<'a, T: Copy + PartialEq + 'a, M: Clone + 'a>(
    t: &Theme,
    options: &[(T, impl AsRef<str>)],
    selected: T,
    on_select: impl Fn(T) -> M,
) -> Element<'a, M> {
    let c = t.colors;
    let (radius, outer) = (t.radius.sm, t.radius.md);
    let mut items = row![].spacing(2);
    for (value, label) in options {
        let (value, label) = (*value, label.as_ref().to_owned());
        let active = value == selected;
        items = items.push(
            button(container(text(label).size(t.text.md).font(SEMIBOLD)).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([t.spacing.x(0.75), t.spacing.x(1.5)])
                .on_press(on_select(value))
                .style(move |_, status| button::Style {
                    background: active.then_some(Background::Color(c.surface_2)),
                    text_color: match (active, status) {
                        (true, _) => c.text,
                        (false, button::Status::Hovered | button::Status::Pressed) => c.text,
                        _ => c.text_muted,
                    },
                    border: Border {
                        color: if active {
                            c.border_strong
                        } else {
                            Color::TRANSPARENT
                        },
                        width: 1.0,
                        radius: radius.into(),
                    },
                    ..button::Style::default()
                }),
        );
    }
    container(items)
        .padding(3)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.background)),
            border: Border {
                color: c.border,
                width: 1.0,
                radius: outer.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Entrée de navigation (barre latérale, sections d'une modale) : libellé, compteur
/// facultatif.
pub fn nav_item<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    badge: Option<String>,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    let subtle = t.colors.text_subtle;
    nav_item_with(t, label, badge.map(|b| (b, subtle)), active, on_press)
}

/// Entrée de navigation dont la pastille a sa propre couleur (sections de plugin).
pub fn nav_item_with<'a, M: Clone + 'a>(
    t: &Theme,
    label: impl text::IntoFragment<'a>,
    badge: Option<(String, Color)>,
    active: bool,
    on_press: M,
) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.sm;
    let fg = if active { c.primary } else { c.text_muted };
    let mut content = row![
        text(label)
            .size(t.text.base)
            .color(if active { c.primary } else { c.text }),
        Space::new().width(Length::Fill),
    ]
    .spacing(t.spacing.x(1.25))
    .align_y(Alignment::Center);
    if let Some((badge, color)) = badge {
        content = content.push(text(badge).size(t.text.xs).color(color));
    }
    button(content)
        .width(Length::Fill)
        .padding([t.spacing.x(1.0), t.spacing.x(1.25)])
        .on_press(on_press)
        .style(move |_, status| button::Style {
            background: match (active, status) {
                (true, _) => Some(Background::Color(c.primary_tint)),
                (false, button::Status::Hovered | button::Status::Pressed) => {
                    Some(Background::Color(c.surface))
                }
                _ => None,
            },
            text_color: fg,
            border: Border {
                radius: radius.into(),
                ..Border::default()
            },
            ..button::Style::default()
        })
        .into()
}

/// Libellé de section en capitales (« ESPACE », « SÉCURITÉ »).
pub fn section_label<'a, M: 'a>(t: &Theme, label: &str) -> Element<'a, M> {
    text(label.to_uppercase())
        .size(t.text.xs)
        .font(SEMIBOLD)
        .color(t.colors.text_subtle)
        .into()
}

/// Style de carte : surface, bordure fine, rayon 14.
pub fn card(t: &Theme) -> container::Style {
    panel(t, t.radius.lg)
}

/// Style de modale : surface, bordure forte, rayon 18.
pub fn modal(t: &Theme) -> container::Style {
    let mut style = panel(t, t.radius.xl);
    style.border.color = t.colors.border_strong;
    style
}

fn panel(t: &Theme, radius: f32) -> container::Style {
    container::Style {
        background: Some(Background::Color(t.colors.surface)),
        border: Border {
            color: t.colors.border,
            width: 1.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

/// Logo : carré sarcelle arrondi avec l'invite `>_`, puis « SSHRUST » si `with_name`.
pub fn logo<'a, M: 'a>(t: &Theme, size: f32, with_name: bool) -> Element<'a, M> {
    let c = t.colors;
    let mark = container(
        text(">_")
            .size(size * 0.45)
            .font(Font {
                weight: font::Weight::Bold,
                ..fonts::MONO
            })
            .color(c.on_primary),
    )
    .width(size)
    .height(size)
    .center(size)
    .style(move |_| container::Style {
        background: Some(Background::Color(c.primary)),
        border: Border {
            radius: (size * 0.28).into(),
            ..Border::default()
        },
        ..container::Style::default()
    });
    if !with_name {
        return mark.into();
    }
    row![
        mark,
        text("SSHRUST")
            .size(t.text.xl)
            .font(Font {
                weight: font::Weight::Bold,
                ..fonts::UI
            })
            .color(c.text),
    ]
    .spacing(t.spacing.x(1.25))
    .align_y(Alignment::Center)
    .into()
}

/// Encadré d'avertissement (fond teinte d'alerte, bordure d'alerte).
pub fn warning_box<'a, M: 'a>(t: &Theme, content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    container(text(content).size(t.text.md).color(c.text))
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.warning_tint)),
            border: Border {
                color: c.warning,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Encadré vert : provenance vérifiée (plugin officiel).
pub fn success_box<'a, M: 'a>(t: &Theme, content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    container(text(content).size(t.text.md).color(c.text))
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.primary_tint)),
            border: Border {
                color: c.success,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Encadré rouge : risque à ne pas masquer (connexion non chiffrée).
pub fn danger_box<'a, M: 'a>(t: &Theme, content: impl text::IntoFragment<'a>) -> Element<'a, M> {
    let c = t.colors;
    let radius = t.radius.md;
    container(text(content).size(t.text.md).color(c.text))
        .padding([t.spacing.x(1.5), t.spacing.x(2.0)])
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c.error_tint)),
            border: Border {
                color: c.error,
                width: 1.0,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Pastille neutre d'une session série : « Série · 9600 8N1 ».
pub fn serial_pill<'a, M: 'a>(
    t: &Theme,
    line: &sshrust_core::serial::SerialSettings,
) -> Element<'a, M> {
    let c = t.colors;
    pill(
        t,
        text(crate::t!("serial-pill", line = line.summary()))
            .size(t.text.xs)
            .color(c.accent),
        c.accent_tint,
    )
}

/// Pastille « Local » d'un terminal sur cette machine (étape 30) : ni réseau ni serveur.
pub fn local_pill<'a, M: 'a>(t: &Theme) -> Element<'a, M> {
    let c = t.colors;
    pill(
        t,
        text(crate::t!("local-pill"))
            .size(t.text.xs)
            .color(c.violet),
        c.violet_tint,
    )
}

/// Pastille rouge « Telnet · non chiffré », impossible à masquer (en-tête de session,
/// barre d'état, carte d'hôte).
pub fn unencrypted_pill<'a, M: 'a>(t: &Theme) -> Element<'a, M> {
    let c = t.colors;
    pill(
        t,
        text(crate::t!("telnet-unencrypted"))
            .size(t.text.xs)
            .color(c.error),
        c.error_tint,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_tone_follows_environment_names() {
        assert_eq!(tag_tone("prod"), TagTone::Error);
        assert_eq!(tag_tone("Production"), TagTone::Error);
        assert_eq!(tag_tone("dev"), TagTone::Accent);
        assert_eq!(tag_tone("test"), TagTone::Accent);
        assert_eq!(tag_tone("staging"), TagTone::Warning);
        assert_eq!(tag_tone("bastion"), TagTone::Violet);
        assert_eq!(tag_tone("maison"), TagTone::Violet);
        assert_eq!(tag_tone(" PROD "), TagTone::Error);
    }

    #[test]
    fn tag_colors_come_from_theme() {
        let c = Theme::dark().colors;
        assert_eq!(TagTone::Error.colors(&c), (c.error, c.error_tint));
        assert_eq!(TagTone::Violet.colors(&c), (c.violet, c.violet_tint));
    }
}
