//! Surlignage de mots-clés (étape 18) : préréglages réseau, règles de l'utilisateur
//! (globales dans les réglages, propres à un hôte dans `hosts.toml`) et éditeur partagé
//! entre Réglages et formulaire d'hôte. Le moteur ne fait que colorer l'affichage.

use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Background, Border, Color, Element, Length};
use sshrust_core::{HighlightColor, HighlightRule};
use sshrust_terminal::highlight::{self, PatternError};
use sshrust_terminal::{Highlight, Palette};

use crate::settings::Settings;
use crate::t;
use crate::theme::Theme;
use crate::{fonts, ui};

/// Nombre maximal de règles par liste (globale ou hôte).
pub const MAX_RULES: usize = 100;

/// Préréglages pour les équipements réseau, désactivés par défaut. Leur ordre est celui de
/// la priorité : « administratively down » (avertissement) passe avant « down » (négatif).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Preset {
    Warning,
    Negative,
    Positive,
    Ipv4,
    Ipv6,
    Mac,
    Interface,
}

impl Preset {
    pub const ALL: [Self; 7] = [
        Self::Warning,
        Self::Negative,
        Self::Positive,
        Self::Ipv4,
        Self::Ipv6,
        Self::Mac,
        Self::Interface,
    ];

    pub fn color(self) -> HighlightColor {
        match self {
            Self::Warning => HighlightColor::Yellow,
            Self::Negative => HighlightColor::Red,
            Self::Positive => HighlightColor::Green,
            // Toutes les adresses en violet : dans la palette du thème, cyan et vert sont
            // trop proches pour séparer une adresse d'un état « up » voisin.
            Self::Ipv4 | Self::Ipv6 | Self::Mac => HighlightColor::Magenta,
            Self::Interface => HighlightColor::Blue,
        }
    }

    /// Expression (syntaxe d'alacritty : limites de mot ASCII `(?-u:\b)`). Sans majuscule,
    /// la casse est ignorée (`UP`, `Down`) ; les noms d'interfaces gardent la leur.
    pub fn pattern(self) -> &'static str {
        match self {
            Self::Warning => {
                r"(?-u:\b)(?:administratively down|warn(?:ing)?s?|degraded|flapping|deprecated)(?-u:\b)"
            }
            Self::Negative => concat!(
                r"(?-u:\b)(?:down|err-disabled|disabled|errors?|fail(?:ed|ure|s)?|denied|deny|",
                r"refused|reject(?:ed)?|unreachable|time(?:d out|out)|drops?|dropped|crc|",
                r"collisions?|invalid|critical|fatal|lost)(?-u:\b)"
            ),
            Self::Positive => concat!(
                r"(?-u:\b)(?:up|connected|established|full|ok|success(?:ful)?|enabled|active|",
                r"running|listening|reachable|permit(?:ted)?|accept(?:ed)?)(?-u:\b)"
            ),
            Self::Ipv4 => concat!(
                r"(?-u:\b)(?:(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])\.){3}",
                r"(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])(?:/[0-9]{1,2})?(?-u:\b)"
            ),
            // Forme complète (8 groupes), forme abrégée avec « :: » entre deux groupes,
            // préfixe de route (`2001:db8::/32`) et `::1` / `::/0`. Une heure `12:30:45`
            // n'en est pas une (ni 8 groupes, ni « :: »).
            Self::Ipv6 => concat!(
                r"(?-u:\b)(?:[0-9a-f]{1,4}:){7}[0-9a-f]{1,4}(?:/[0-9]{1,3})?(?-u:\b)",
                r"|(?-u:\b)(?:[0-9a-f]{1,4}:)+(?::[0-9a-f]{1,4})+(?:/[0-9]{1,3})?(?-u:\b)",
                r"|(?-u:\b)(?:[0-9a-f]{1,4}:)+:/[0-9]{1,3}(?-u:\b)",
                r"|::1(?:/128)?(?-u:\b)|::/0(?-u:\b)"
            ),
            Self::Mac => concat!(
                r"(?-u:\b)(?:[0-9a-f]{2}[:-]){5}[0-9a-f]{2}(?-u:\b)",
                r"|(?-u:\b)[0-9a-f]{4}\.[0-9a-f]{4}\.[0-9a-f]{4}(?-u:\b)"
            ),
            // Cisco (noms longs puis abrégés), Junos (`ge-0/0/1.0`, `ae0`, `irb.100`),
            // Linux (`eth0`, `ens3`, `enp0s3`, `wlan0`, `br0`…).
            Self::Interface => concat!(
                r"(?-u:\b)(?:(?:TenGigabitEthernet|FortyGigabitEthernet|GigabitEthernet|",
                r"FastEthernet|TwentyFiveGigE|HundredGigE|Ethernet|Port-channel|Loopback|",
                r"Tunnel|Vlan|Serial|mgmt|Te|Gi|Fa|Tw|Fo|Hu|Eth|Et|Po|Lo|Tu|Vl|Se|Ma)",
                r"[0-9]+(?:/[0-9]+)*(?:\.[0-9]+)?",
                r"|(?:ge|xe|et|fe)-[0-9]+/[0-9]+/[0-9]+(?:\.[0-9]+)?",
                r"|(?:ae|irb|lo|em|fxp|me|vlan)[0-9]*\.[0-9]+|ae[0-9]+",
                r"|(?:eth|ens|enp|eno|enx|wlan|wlp|wlo|bond|br|veth|virbr|docker|tun|tap|wg)",
                r"[0-9][0-9a-z]*)(?-u:\b)"
            ),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Warning => t!("hl-preset-warning"),
            Self::Negative => t!("hl-preset-negative"),
            Self::Positive => t!("hl-preset-positive"),
            Self::Ipv4 => t!("hl-preset-ipv4"),
            Self::Ipv6 => t!("hl-preset-ipv6"),
            Self::Mac => t!("hl-preset-mac"),
            Self::Interface => t!("hl-preset-interface"),
        }
    }

    /// Exemples affichés sous le nom (non traduits : ce sont des sorties d'équipements).
    pub fn sample(self) -> &'static str {
        match self {
            Self::Warning => "administratively down, warning",
            Self::Negative => "down, error, failed, denied, CRC",
            Self::Positive => "up, connected, established, FULL",
            Self::Ipv4 => "10.0.0.1/24",
            Self::Ipv6 => "fe80::1/64, 2001:db8::/32",
            Self::Mac => "aa:bb:cc:dd:ee:ff, aabb.ccdd.eeff",
            Self::Interface => "Gi0/1, Te1/0/1, Po1, xe-0/0/0, eth0",
        }
    }
}

pub fn color_label(color: HighlightColor) -> String {
    match color {
        HighlightColor::Red => t!("hl-color-red"),
        HighlightColor::Green => t!("hl-color-green"),
        HighlightColor::Yellow => t!("hl-color-yellow"),
        HighlightColor::Blue => t!("hl-color-blue"),
        HighlightColor::Magenta => t!("hl-color-magenta"),
        HighlightColor::Cyan => t!("hl-color-cyan"),
    }
}

/// Expression envoyée au moteur pour une règle de l'utilisateur.
pub fn compile(rule: &HighlightRule) -> String {
    if rule.regex {
        highlight::regex_pattern(&rule.pattern)
    } else {
        highlight::word_pattern(&rule.pattern)
    }
}

/// Règle utilisable ? Sinon, message à afficher sous le champ.
pub fn validate(rule: &HighlightRule) -> Result<(), String> {
    if rule.pattern.trim().is_empty() {
        return Err(t!("hl-error-empty"));
    }
    highlight::check(&compile(rule)).map_err(|e| match e {
        PatternError::Empty => t!("hl-error-empty"),
        PatternError::TooLong => t!("hl-error-too-long", max = highlight::MAX_PATTERN_LEN),
        PatternError::Invalid(detail) => t!("hl-error-invalid", detail = detail),
    })
}

fn rgb(palette: &Palette, color: HighlightColor) -> sshrust_terminal::Rgb {
    palette.ansi[color.ansi_index()]
}

/// Couleur de repère d'un hôte ou d'un dossier (onglet, carte), prise dans le thème.
pub fn mark_color(t: &Theme, color: HighlightColor) -> Color {
    iced_color(rgb(&t.terminal_palette(), color))
}

/// Règles d'une session dans l'ordre de priorité : celles de l'hôte, puis les globales,
/// puis les préréglages activés.
pub fn engine_rules(
    host: &[HighlightRule],
    settings: &Settings,
    palette: &Palette,
) -> Vec<Highlight> {
    let user = host
        .iter()
        .chain(&settings.highlights)
        .map(|rule| Highlight {
            pattern: compile(rule),
            color: rgb(palette, rule.color),
        });
    let presets = Preset::ALL
        .into_iter()
        .filter(|p| settings.highlight_presets.contains(p))
        .map(|p| Highlight {
            pattern: p.pattern().to_owned(),
            color: rgb(palette, p.color()),
        });
    user.chain(presets).collect()
}

/// Modification d'une liste de règles depuis l'éditeur.
#[derive(Debug, Clone)]
pub enum RuleEdit {
    Pattern(String),
    Regex(bool),
    Color(HighlightColor),
    Add,
    Remove(usize),
    /// Monte la règle d'un cran (priorité plus haute).
    Raise(usize),
}

/// Règle en cours de saisie et son erreur éventuelle.
#[derive(Debug, Clone, Default)]
pub struct RuleDraft {
    pub pattern: String,
    pub regex: bool,
    pub color: HighlightColor,
    pub error: Option<String>,
}

impl RuleDraft {
    /// Applique une modification ; `true` si la liste `rules` a changé (à enregistrer).
    pub fn apply(&mut self, edit: RuleEdit, rules: &mut Vec<HighlightRule>) -> bool {
        match edit {
            RuleEdit::Pattern(pattern) => {
                self.pattern = pattern;
                self.error = None;
            }
            RuleEdit::Regex(regex) => {
                self.regex = regex;
                self.error = None;
            }
            RuleEdit::Color(color) => self.color = color,
            RuleEdit::Add => {
                let rule = HighlightRule {
                    pattern: self.pattern.trim().to_owned(),
                    regex: self.regex,
                    color: self.color,
                };
                if rules.len() >= MAX_RULES {
                    self.error = Some(t!("hl-error-too-many", max = MAX_RULES));
                    return false;
                }
                if let Err(error) = validate(&rule) {
                    self.error = Some(error);
                    return false;
                }
                rules.push(rule);
                self.pattern.clear();
                self.error = None;
                return true;
            }
            RuleEdit::Remove(index) if index < rules.len() => {
                rules.remove(index);
                return true;
            }
            RuleEdit::Raise(index) if index > 0 && index < rules.len() => {
                rules.swap(index - 1, index);
                return true;
            }
            RuleEdit::Remove(_) | RuleEdit::Raise(_) => {}
        }
        false
    }
}

fn iced_color(color: sshrust_terminal::Rgb) -> Color {
    Color::from_rgb8(color.r, color.g, color.b)
}

/// Pastille de couleur cliquable (choix de la couleur d'une règle).
pub(crate) fn swatch<'a, M: Clone + 'a>(
    t: &Theme,
    palette: &Palette,
    color: HighlightColor,
    selected: bool,
    on_press: M,
) -> Element<'a, M> {
    let c = t.colors;
    let fill = iced_color(rgb(palette, color));
    // Anneau de la couleur du texte : visible sur toutes les pastilles.
    let ring = if selected { c.text } else { Color::TRANSPARENT };
    // Pastille ronde : rayon = moitié du côté.
    let radius = 9.0;
    button(Space::new().width(18).height(18))
        .padding(0)
        .on_press(on_press)
        .style(move |_, _| button::Style {
            background: Some(Background::Color(fill)),
            border: Border {
                color: ring,
                width: 3.0,
                radius: radius.into(),
            },
            ..button::Style::default()
        })
        .into()
}

/// Éditeur d'une liste de règles : règles existantes (aperçu dans leur couleur, sur le fond
/// du terminal), puis ligne d'ajout.
pub fn editor<'a, M: Clone + 'a>(
    t: &Theme,
    rules: &'a [HighlightRule],
    draft: &'a RuleDraft,
    input_id: &'static str,
    on: impl Fn(RuleEdit) -> M + Clone + 'a,
) -> Element<'a, M> {
    let c = t.colors;
    let palette = t.terminal_palette();
    let terminal_bg = iced_color(palette.background);
    let mut list = column![].spacing(t.spacing.x(0.75));
    for (i, rule) in rules.iter().enumerate() {
        let sample = container(
            text(rule.pattern.as_str())
                .font(fonts::MONO)
                .size(t.text.md)
                .color(iced_color(rgb(&palette, rule.color))),
        )
        .padding([t.spacing.x(0.5), t.spacing.x(1.0)])
        .width(Length::Fill)
        .style(move |_| ui::surface(terminal_bg, None));
        let kind = if rule.regex {
            t!("hl-kind-regex")
        } else {
            t!("hl-kind-word")
        };
        list = list.push(
            row![
                sample,
                text(kind).size(t.text.sm).color(c.text_muted).width(90),
                ui::ghost_button(t, "↑", (i > 0).then(|| on(RuleEdit::Raise(i)))),
                ui::ghost_button(t, t!("common-delete"), Some(on(RuleEdit::Remove(i)))),
            ]
            .spacing(t.spacing.x(1.0))
            .align_y(Alignment::Center),
        );
    }
    if rules.is_empty() {
        list = list.push(ui::caption(t, t!("hl-no-rules")));
    }

    let kinds = [(false, t!("hl-kind-word")), (true, t!("hl-kind-regex"))];
    let mut colors = row![].spacing(t.spacing.x(0.75));
    for color in HighlightColor::ALL {
        colors = colors.push(swatch(
            t,
            &palette,
            color,
            draft.color == color,
            on(RuleEdit::Color(color)),
        ));
    }
    let input = ui::submit_field(
        t,
        &t!("hl-pattern-placeholder"),
        &draft.pattern,
        input_id,
        {
            let on = on.clone();
            move |v| on(RuleEdit::Pattern(v))
        },
        on(RuleEdit::Add),
    );
    let mut add = column![
        row![
            container(input).width(Length::Fill),
            container(ui::segmented(t, &kinds, draft.regex, |r| on(
                RuleEdit::Regex(r)
            )))
            .width(200),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
        row![
            text(color_label(draft.color))
                .size(t.text.sm)
                .color(c.text_muted)
                .width(90),
            colors,
            Space::new().width(Length::Fill),
            ui::secondary_button(t, t!("hl-add"), Some(on(RuleEdit::Add))),
        ]
        .spacing(t.spacing.x(1.0))
        .align_y(Alignment::Center),
    ]
    .spacing(t.spacing.x(1.0));
    if let Some(error) = &draft.error {
        add = add.push(text(error.as_str()).size(t.text.sm).color(c.error));
    }
    if draft.regex {
        add = add.push(ui::caption(t, t!("hl-regex-hint")));
    }
    column![list, add].spacing(t.spacing.x(2.0)).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sshrust_terminal::Engine;

    const IP_A: &str = include_str!("../../../docker/samples/ip-a.txt");
    const SHOW_INTERFACES: &str = include_str!("../../../docker/samples/show-interfaces.txt");

    /// Sortie d'équipement telle qu'un terminal la reçoit (`\r\n`).
    fn sample(text: &str) -> Vec<u8> {
        text.replace('\n', "\r\n").into_bytes()
    }

    fn palette() -> Palette {
        crate::theme::Theme::dark().terminal_palette()
    }

    fn all_presets() -> Settings {
        Settings {
            highlight_presets: Preset::ALL.to_vec(),
            ..Settings::default()
        }
    }

    /// Couleur du texte de chaque occurrence de `word` sur l'écran (première cellule).
    fn color_of(engine: &Engine, word: &str) -> Vec<sshrust_terminal::Rgb> {
        let s = engine.snapshot();
        let mut out = Vec::new();
        for r in 0..s.rows {
            let line = s.row_text(r);
            let mut from = 0;
            while let Some(i) = line[from..].find(word) {
                let col = line[..from + i].chars().count();
                out.push(s.row(r)[col].fg);
                from += i + word.len();
            }
        }
        assert!(!out.is_empty(), "« {word} » absent de l'écran");
        out
    }

    fn one(engine: &Engine, word: &str) -> sshrust_terminal::Rgb {
        color_of(engine, word)[0]
    }

    fn hl(color: HighlightColor) -> sshrust_terminal::Rgb {
        rgb(&palette(), color)
    }

    #[test]
    fn every_preset_compiles() {
        for preset in Preset::ALL {
            assert_eq!(highlight::check(preset.pattern()), Ok(()), "{preset:?}");
        }
    }

    #[test]
    fn presets_are_off_by_default() {
        let p = palette();
        assert!(engine_rules(&[], &Settings::default(), &p).is_empty());
    }

    #[test]
    fn presets_color_ip_a_output() {
        let mut e = Engine::new(110, 12, palette());
        e.feed(&sample(IP_A));
        e.set_highlights(&engine_rules(&[], &all_presets(), &palette()));
        let fg = palette().foreground;
        assert_eq!(one(&e, "eth0"), hl(HighlightColor::Blue));
        assert_eq!(one(&e, "UP,"), hl(HighlightColor::Green));
        // `LOWER_UP` : `_` fait partie du mot, ce n'est pas « UP ».
        assert_eq!(one(&e, "LOWER_UP"), fg);
        assert_eq!(one(&e, "DOWN"), hl(HighlightColor::Red));
        assert_eq!(one(&e, "10.0.0.5/24"), hl(HighlightColor::Magenta));
        assert_eq!(one(&e, "fe80::"), hl(HighlightColor::Magenta));
        assert_eq!(one(&e, "::1/128"), hl(HighlightColor::Magenta));
        assert_eq!(one(&e, "02:42:ac:11:00:02"), hl(HighlightColor::Magenta));
        // Mots ordinaires et durées : pas de couleur.
        assert_eq!(one(&e, "forever"), fg);
        assert_eq!(one(&e, "mtu"), fg);
    }

    #[test]
    fn presets_color_cisco_show_interfaces() {
        let mut e = Engine::new(100, 12, palette());
        e.feed(&sample(SHOW_INTERFACES));
        e.set_highlights(&engine_rules(&[], &all_presets(), &palette()));
        let fg = palette().foreground;
        assert_eq!(one(&e, "GigabitEthernet0/1"), hl(HighlightColor::Blue));
        assert_eq!(one(&e, "Gi0/2"), hl(HighlightColor::Blue));
        // « administratively down » passe avant « down ».
        assert_eq!(one(&e, "administratively"), hl(HighlightColor::Yellow));
        assert_eq!(one(&e, "up,"), hl(HighlightColor::Green));
        assert_eq!(one(&e, "CRC"), hl(HighlightColor::Red));
        assert_eq!(one(&e, "aabb.cc00.0110"), hl(HighlightColor::Magenta));
        assert_eq!(one(&e, "192.168.1.1/24"), hl(HighlightColor::Magenta));
        // Une heure n'est pas une adresse IPv6.
        assert_eq!(one(&e, "00:00:09"), fg);
        assert_eq!(one(&e, "Hardware"), fg);
    }

    #[test]
    fn host_rules_come_first_then_global_then_presets() {
        let mut settings = all_presets();
        settings.highlights = vec![HighlightRule {
            pattern: "up".into(),
            regex: false,
            color: HighlightColor::Magenta,
        }];
        let host = [HighlightRule {
            pattern: "eth0".into(),
            regex: false,
            color: HighlightColor::Red,
        }];
        let mut e = Engine::new(110, 12, palette());
        e.feed(&sample(IP_A));
        e.set_highlights(&engine_rules(&host, &settings, &palette()));
        assert_eq!(one(&e, "eth0"), hl(HighlightColor::Red));
        assert_eq!(one(&e, "UP,"), hl(HighlightColor::Magenta));
        assert_eq!(one(&e, "DOWN"), hl(HighlightColor::Red));
    }

    #[test]
    fn the_editor_adds_checks_raises_and_removes_rules() {
        let mut rules = Vec::new();
        let mut draft = RuleDraft::default();
        assert!(!draft.apply(RuleEdit::Pattern("  ".into()), &mut rules));
        assert!(!draft.apply(RuleEdit::Add, &mut rules));
        assert!(draft.error.is_some());
        draft.apply(RuleEdit::Pattern("(oups".into()), &mut rules);
        draft.apply(RuleEdit::Regex(true), &mut rules);
        assert!(!draft.apply(RuleEdit::Add, &mut rules));
        assert!(
            draft.error.as_deref().unwrap().contains("invalide"),
            "{:?}",
            draft.error
        );
        // Le même texte en mot littéral est accepté (parenthèse échappée).
        draft.apply(RuleEdit::Regex(false), &mut rules);
        assert!(draft.error.is_none());
        assert!(draft.apply(RuleEdit::Add, &mut rules));
        assert!(draft.pattern.is_empty());
        draft.apply(RuleEdit::Pattern(r"\bGi\d+".into()), &mut rules);
        draft.apply(RuleEdit::Regex(true), &mut rules);
        draft.apply(RuleEdit::Color(HighlightColor::Cyan), &mut rules);
        assert!(draft.apply(RuleEdit::Add, &mut rules));
        assert_eq!(rules[1].color, HighlightColor::Cyan);
        assert!(draft.apply(RuleEdit::Raise(1), &mut rules));
        assert_eq!(rules[0].pattern, r"\bGi\d+");
        assert!(!draft.apply(RuleEdit::Raise(0), &mut rules));
        assert!(draft.apply(RuleEdit::Remove(0), &mut rules));
        assert_eq!(rules.len(), 1);
        assert!(!draft.apply(RuleEdit::Remove(5), &mut rules));
    }
}
