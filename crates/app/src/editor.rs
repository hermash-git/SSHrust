//! Éditeur de texte des pages de plugin (`View::Editor`, étape 33) : `text_editor` d'iced avec
//! numéros de ligne, coloration YAML et `.env`, retour à la ligne indenté et annulation.
//!
//! `text_editor` ne dit pas où il a défilé, donc rien ne peut s'aligner sur lui : il prend ici
//! toute la hauteur du texte, à côté des numéros, dans un `scrollable` que SSHRUST fait suivre
//! au curseur ([`Reveal`]).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use iced::advanced::text::Highlighter;
use iced::advanced::text::highlighter::Format;
use iced::advanced::widget::Operation;
use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::keyboard::{Key, key::Named};
use iced::widget::text_editor::{
    self, Action, Binding, Content, Cursor, Edit as TextEdit, KeyPress, Motion, Position,
};
use iced::widget::{Id, column, container, responsive, row, scrollable, text};
use iced::{Background, Border, Color, Element, Font, Length, Rectangle, Task, Vector};
use sshrust_core::stack_file::MAX_STACK_FILE;
use sshrust_plugin::api::{EditorMark, Language, View};

use crate::app::Message;
use crate::plugins::PluginMsg;
use crate::theme::{Colors, Theme};
use crate::{fonts, t, ui};

/// Hauteur visible.
const HEIGHT: f32 = 440.0;
/// Hauteur d'une ligne (texte et numéro).
const LINE: f32 = 20.0;
const PADDING: f32 = 10.0;
/// Largeur d'un caractère de JetBrains Mono par rapport à sa taille.
const ADVANCE: f32 = 0.6;
/// États d'annulation gardés.
const MAX_UNDO: usize = 100;
/// Éditeurs gardés par plugin (texte et annulation d'un onglet caché).
const MAX_EDITORS: usize = 8;
/// Lignes par page (Page préc. / suiv.).
const PAGE: usize = 18;

/// Geste dans un éditeur.
#[derive(Debug, Clone)]
pub enum Edit {
    Action(Action),
    /// Entrée : garde l'indentation de la ligne.
    NewLine,
    Undo,
    Redo,
    /// Ctrl+S.
    Save,
}

struct Snapshot {
    text: String,
    at: Position,
}

/// Éditeur affiché, gardé par SSHRUST.
pub struct Editor {
    pub content: Content,
    revision: u32,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// La dernière modification était une lettre : la suivante s'annule avec elle.
    typing: bool,
    /// Largeur de la plus longue ligne, en caractères.
    widest: usize,
    /// Une modification vient d'être refusée : texte trop long.
    full: bool,
}

/// Largeur affichée d'une ligne, en caractères (majorée).
fn columns(line: &str) -> usize {
    line.chars()
        .map(|c| match c {
            '\t' => 8,
            c if c.is_ascii() => 1,
            _ => 2,
        })
        .sum()
}

fn widest(text: &str) -> usize {
    text.lines().map(columns).max().unwrap_or(0)
}

impl Editor {
    fn new(text: &str, revision: u32) -> Self {
        Self {
            content: Content::with_text(text),
            revision,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            widest: widest(text),
            full: false,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.content.text(),
            at: self.content.cursor().position,
        }
    }

    fn restore(&mut self, snapshot: &Snapshot) {
        self.content = Content::with_text(&snapshot.text);
        self.go_to(snapshot.at);
        self.widest = widest(&snapshot.text);
        self.typing = false;
    }

    /// Curseur à cette position, ramenée dans le texte.
    fn go_to(&mut self, at: Position) {
        let line = at.line.min(self.content.line_count().saturating_sub(1));
        let mut column = self
            .content
            .line(line)
            .map_or(0, |l| at.column.min(l.text.len()));
        while self
            .content
            .line(line)
            .is_some_and(|l| !l.text.is_char_boundary(column))
        {
            column -= 1;
        }
        self.content.move_to(Cursor {
            position: Position { line, column },
            selection: None,
        });
    }

    fn remember(&mut self, before: Snapshot) {
        self.undo.push(before);
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Applique un geste ; `Some(texte)` si le texte a changé.
    fn apply(&mut self, edit: Edit) -> Option<String> {
        let edits: Vec<TextEdit> = match edit {
            Edit::Save => return None,
            Edit::Undo | Edit::Redo => {
                let undo = matches!(edit, Edit::Undo);
                let from = if undo { &mut self.undo } else { &mut self.redo };
                let target = from.pop()?;
                let current = self.snapshot();
                self.restore(&target);
                if undo {
                    self.redo.push(current);
                } else {
                    self.undo.push(current);
                }
                return Some(target.text);
            }
            Edit::NewLine => {
                let at = self.content.cursor().position;
                let indent: String = self.content.line(at.line).map_or(String::new(), |l| {
                    let before = l.text.get(..at.column).unwrap_or_default();
                    before.chars().take_while(|c| *c == ' ').collect()
                });
                let mut edits = vec![TextEdit::Enter];
                if !indent.is_empty() {
                    edits.push(TextEdit::Paste(Arc::new(indent)));
                }
                edits
            }
            Edit::Action(Action::Edit(edit)) => vec![edit],
            Edit::Action(action) => {
                self.typing = false;
                self.content.perform(action);
                return None;
            }
        };
        let letter = matches!(edits.as_slice(), [TextEdit::Insert(c)] if !c.is_whitespace());
        let before = self.snapshot();
        for edit in edits {
            self.content.perform(Action::Edit(edit));
        }
        let text = self.content.text();
        if text == before.text {
            return None;
        }
        // Un texte plus long ne pourrait ni être enregistré, ni revenir dans une page.
        self.full = text.len() > MAX_STACK_FILE;
        if self.full {
            self.restore(&before);
            return None;
        }
        self.widest = widest(&text);
        if !(letter && self.typing) {
            self.remember(before);
        }
        self.typing = letter;
        Some(text)
    }
}

/// Éditeurs d'un plugin lancé.
#[derive(Default)]
pub struct Editors(HashMap<String, Editor>);

impl Editors {
    pub fn get(&self, id: &str) -> Option<&Editor> {
        self.0.get(id)
    }

    /// Nouvelle page du plugin : charge les éditeurs nouveaux ou dont la révision a changé.
    /// Donne ceux dont le curseur a été placé (à faire voir).
    pub fn sync(&mut self, view: &View) -> Vec<String> {
        let mut shown = Vec::new();
        let mut placed = Vec::new();
        self.load(view, &mut shown, &mut placed);
        if self.0.len() > MAX_EDITORS {
            self.0.retain(|id, _| shown.contains(id));
        }
        placed
    }

    fn load(&mut self, view: &View, shown: &mut Vec<String>, placed: &mut Vec<String>) {
        if let View::Editor {
            id,
            value,
            revision,
            line,
            ..
        } = view
        {
            shown.push(id.clone());
            let old = self.0.get(id);
            if old.is_none_or(|e| e.revision != *revision) {
                let mut editor = Editor::new(value, *revision);
                if let Some(old) = self.0.remove(id) {
                    // Une correction du plugin s'annule comme une frappe.
                    let before = old.snapshot();
                    editor.undo = old.undo;
                    if before.text != *value {
                        editor.remember(before);
                    } else {
                        editor.redo = old.redo;
                    }
                }
                if let Some(line) = line {
                    // Fin de la ligne : prêt à compléter ce qui vient d'être corrigé.
                    editor.go_to(Position {
                        line: (*line as usize).saturating_sub(1),
                        column: usize::MAX,
                    });
                    placed.push(id.clone());
                }
                self.0.insert(id.clone(), editor);
            }
        }
        for child in view.children() {
            self.load(child, shown, placed);
        }
    }

    /// Applique un geste : texte s'il a changé, et suite à donner (défilement).
    pub fn apply(&mut self, index: usize, id: &str, edit: Edit) -> (Option<String>, Task<Message>) {
        let Some(editor) = self.0.get_mut(id) else {
            return (None, Task::none());
        };
        // Le `scrollable` autour défile, pas l'éditeur.
        if let Edit::Action(Action::Scroll { lines }) = edit {
            let offset = AbsoluteOffset {
                x: 0.0,
                y: lines as f32 * LINE,
            };
            let task = iced::widget::operation::scroll_by(scroll_id(index, id), offset);
            return (None, task);
        }
        let follow = !matches!(
            edit,
            Edit::Save | Edit::Action(Action::Click(_) | Action::Drag(_) | Action::SelectAll)
        );
        let text = editor.apply(edit);
        let task = if follow {
            self.reveal(index, id)
        } else {
            Task::none()
        };
        (text, task)
    }

    /// Curseur placé par le plugin : le montre, et y met la saisie si `focus`. L'appelant ne
    /// donne `focus` que si aucune fenêtre de SSHRUST n'est ouverte : un plugin ne doit pas
    /// pouvoir détourner vers son éditeur un mot de passe en train d'être tapé.
    pub fn place(&self, index: usize, id: &str, focus: bool) -> Task<Message> {
        let reveal = self.reveal(index, id);
        if focus {
            Task::batch([iced::widget::operation::focus(focus_id(index, id)), reveal])
        } else {
            reveal
        }
    }

    /// Fait défiler jusqu'au curseur.
    pub fn reveal(&self, index: usize, id: &str) -> Task<Message> {
        let Some(editor) = self.0.get(id) else {
            return Task::none();
        };
        let at = editor.content.cursor().position;
        let column = editor
            .content
            .line(at.line)
            .map_or(0, |l| columns(l.text.get(..at.column).unwrap_or_default()));
        iced::advanced::widget::operate(Reveal {
            target: scroll_id(index, id),
            line: at.line,
            column,
        })
        .discard()
    }
}

fn focus_id(index: usize, id: &str) -> Id {
    Id::from(format!("plugin-editor-text-{index}-{id}"))
}

fn scroll_id(index: usize, id: &str) -> Id {
    Id::from(format!("plugin-editor-{index}-{id}"))
}

/// Fait défiler juste assez pour voir le curseur.
struct Reveal {
    target: Id,
    line: usize,
    column: usize,
}

impl Operation for Reveal {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&self.target) {
            return;
        }
        let y = PADDING + self.line as f32 * LINE;
        // Largeur d'un caractère à la plus grande taille de texte utilisée ici.
        let x = self.column as f32 * 13.0 * ADVANCE;
        state.scroll_to(AbsoluteOffset {
            x: axis(translation.x, bounds.width - 90.0, x, 40.0),
            y: axis(translation.y, bounds.height, y - LINE, LINE * 3.0),
        });
    }
}

/// Nouvelle position d'un axe pour voir `size` pixels à partir de `at` ; `None` = déjà visible.
fn axis(now: f32, window: f32, at: f32, size: f32) -> Option<f32> {
    if at < now {
        Some(at.max(0.0))
    } else if at + size > now + window {
        Some((at + size - window).max(0.0))
    } else {
        None
    }
}

/// Nature d'un morceau de texte coloré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    Key,
    Text,
    Number,
    Comment,
    Variable,
}

/// Morceaux colorés d'une ligne, dans l'ordre et sans recouvrement. Chaque ligne est lue
/// seule : un bloc de texte sur plusieurs lignes est coloré comme du YAML ordinaire.
pub fn tokens(language: Language, line: &str) -> Vec<(Range<usize>, Token)> {
    let mut found = Vec::new();
    match language {
        Language::Plain => return found,
        Language::Env => {
            let start = line.len() - line.trim_start().len();
            if line[start..].starts_with('#') {
                found.push((start..line.len(), Token::Comment));
                return found;
            }
            let Some(equal) = line.find('=') else {
                return found;
            };
            found.push((start..equal, Token::Key));
            variables(line, equal + 1..line.len(), None, &mut found);
        }
        Language::Yaml => {
            let bytes = line.as_bytes();
            let mut at = 0;
            // Indentation et tirets de liste.
            while at < bytes.len()
                && (bytes[at] == b' '
                    || bytes[at] == b'\t'
                    || (bytes[at] == b'-' && matches!(bytes.get(at + 1), None | Some(b' '))))
            {
                at += 1;
            }
            // Fin utile (avant un commentaire) et fin de la clé, hors guillemets.
            let (mut end, mut key, mut quote) = (bytes.len(), None, None);
            for i in at..bytes.len() {
                match (quote, bytes[i]) {
                    (Some(q), b) if b == q => quote = None,
                    (Some(_), _) => {}
                    (None, b'"' | b'\'') if i == at || !bytes[i - 1].is_ascii_alphanumeric() => {
                        quote = Some(bytes[i]);
                    }
                    (None, b'#') if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                        end = i;
                        break;
                    }
                    (None, b':')
                        if key.is_none() && matches!(bytes.get(i + 1), None | Some(b' ')) =>
                    {
                        key = Some(i);
                    }
                    _ => {}
                }
            }
            let mut value = at;
            if let Some(colon) = key {
                found.push((at..colon, Token::Key));
                value = colon + 1;
            }
            let inside = line[value..end].trim();
            let start = value + (line[value..end].len() - line[value..end].trim_start().len());
            let whole = start..start + inside.len();
            let kind = if inside.starts_with(['"', '\'']) {
                Some(Token::Text)
            } else if matches!(inside, "true" | "false" | "null" | "yes" | "no")
                || (inside.starts_with(|c: char| c.is_ascii_digit())
                    && inside
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '.' | ':')))
            {
                Some(Token::Number)
            } else {
                None
            };
            variables(line, whole, kind, &mut found);
            if end < bytes.len() {
                found.push((end..bytes.len(), Token::Comment));
            }
        }
    }
    found.retain(|(range, _)| !range.is_empty());
    found
}

/// Découpe une valeur autour de ses `${VARIABLE}` ; le reste prend la couleur `kind`.
fn variables(
    line: &str,
    range: Range<usize>,
    kind: Option<Token>,
    found: &mut Vec<(Range<usize>, Token)>,
) {
    let mut at = range.start;
    while let Some(open) = line[at..range.end].find("${").map(|i| at + i) {
        let Some(close) = line[open..range.end].find('}').map(|i| open + i + 1) else {
            break;
        };
        found.extend(kind.map(|kind| (at..open, kind)));
        found.push((open..close, Token::Variable));
        at = close;
    }
    found.extend(kind.map(|kind| (at..range.end, kind)));
}

/// Coloration branchée sur `text_editor`.
struct Colored {
    settings: Settings,
    line: usize,
}

#[derive(Clone, PartialEq)]
struct Settings {
    language: Language,
    colors: Colors,
}

impl Highlighter for Colored {
    type Settings = Settings;
    type Highlight = Color;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Color)>;

    fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            line: 0,
        }
    }

    fn update(&mut self, settings: &Settings) {
        self.settings = settings.clone();
        self.line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.line = self.line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        self.line += 1;
        let c = self.settings.colors;
        let color = |token| match token {
            Token::Key => c.accent,
            Token::Text => c.success,
            Token::Number => c.warning,
            Token::Comment => c.text_subtle,
            Token::Variable => c.violet,
        };
        tokens(self.settings.language, line)
            .into_iter()
            .map(|(range, token)| (range, color(token)))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn current_line(&self) -> usize {
        self.line
    }
}

fn format(color: &Color, _theme: &iced::Theme) -> Format<Font> {
    Format {
        color: Some(*color),
        font: None,
    }
}

/// Touche → geste ; le reste suit les raccourcis habituels d'iced (copier, coller, tout
/// sélectionner, mots…).
fn binding(press: KeyPress, message: &impl Fn(Edit) -> Message) -> Option<Binding<Message>> {
    if !matches!(press.status, text_editor::Status::Focused { .. }) {
        return None;
    }
    let modifiers = press.modifiers;
    if modifiers.command() && !modifiers.alt() {
        let edit = match press.key.to_latin(press.physical_key) {
            Some('s') if !modifiers.shift() => Some(Edit::Save),
            Some('z') if modifiers.shift() => Some(Edit::Redo),
            Some('z') => Some(Edit::Undo),
            Some('y') if !modifiers.shift() => Some(Edit::Redo),
            _ => None,
        };
        if let Some(edit) = edit {
            return Some(Binding::Custom(message(edit)));
        }
    }
    let page = |motion: Motion| {
        let step = if modifiers.shift() {
            Binding::Select(motion)
        } else {
            Binding::Move(motion)
        };
        Some(Binding::Sequence(vec![step; PAGE]))
    };
    match press.key.as_ref() {
        Key::Named(Named::Enter) => Some(Binding::Custom(message(Edit::NewLine))),
        Key::Named(Named::Tab) if modifiers.is_empty() => Some(Binding::Sequence(vec![
            Binding::Insert(' '),
            Binding::Insert(' '),
        ])),
        Key::Named(Named::PageUp) if press.text.is_none() => page(Motion::Up),
        Key::Named(Named::PageDown) if press.text.is_none() => page(Motion::Down),
        _ => Binding::from_key_press(press),
    }
}

/// Dessine un éditeur de la page.
pub(crate) fn view<'a>(
    t: &Theme,
    index: usize,
    id: &'a str,
    editor: &'a Editor,
    language: Language,
    marks: &'a [EditorMark],
) -> Element<'a, Message> {
    let c = t.colors;
    let size = t.text.md;
    let radius = t.radius.md;
    let lines = editor.content.line_count().max(1);
    let gutter = lines.to_string().len().max(2) as f32 * size * ADVANCE + 26.0;
    let needed = editor.widest as f32 * size * ADVANCE + PADDING * 2.0 + size;
    let theme = t.clone();
    let body = responsive(move |space| {
        let message = move |edit| Message::Plugin(PluginMsg::Edit(index, id.to_owned(), edit));
        let height = (lines as f32 * LINE + PADDING * 2.0).max(space.height);
        let area = text_editor::TextEditor::new(&editor.content)
            .id(focus_id(index, id))
            .on_action(move |action| message(Edit::Action(action)))
            .key_binding(move |press| binding(press, &message))
            .font(fonts::MONO)
            .size(size)
            .line_height(iced::Pixels(LINE))
            .wrapping(text::Wrapping::None)
            .width((space.width - gutter).max(needed))
            .height(height)
            .padding(PADDING)
            .highlight_with::<Colored>(
                Settings {
                    language,
                    colors: c,
                },
                format,
            )
            .style(move |_, _| text_editor::Style {
                background: Background::Color(c.terminal),
                border: Border::default(),
                placeholder: c.text_subtle,
                value: c.text,
                selection: c.primary_tint,
            });
        scrollable(row![numbers(&theme, lines, marks, gutter, height), area])
            .id(scroll_id(index, id))
            .direction(scrollable::Direction::Both {
                vertical: scrollable::Scrollbar::default(),
                horizontal: scrollable::Scrollbar::default(),
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    });
    let at = editor.content.cursor().position;
    let column_number = editor.content.line(at.line).map_or(1, |l| {
        l.text.get(..at.column).unwrap_or_default().chars().count() + 1
    });
    let state = if editor.full {
        text(t!("plugin-editor-full")).color(c.warning)
    } else {
        text(t!(
            "plugin-editor-position",
            line = at.line + 1,
            column = column_number,
            lines = lines
        ))
        .color(c.text_muted)
    };
    column![
        container(container(body).height(HEIGHT).padding(1).clip(true)).style(move |_| {
            container::Style {
                background: Some(Background::Color(c.terminal)),
                border: Border {
                    color: c.border,
                    width: 1.0,
                    radius: radius.into(),
                },
                ..container::Style::default()
            }
        }),
        state.size(t.text.sm),
    ]
    .spacing(t.spacing.x(0.75))
    .into()
}

/// Numéros de ligne ; une ligne signalée prend la couleur de son problème.
fn numbers<'a>(
    t: &Theme,
    lines: usize,
    marks: &[EditorMark],
    width: f32,
    height: f32,
) -> Element<'a, Message> {
    let c = t.colors;
    let mut marked: Vec<(usize, Color)> = Vec::new();
    for mark in marks {
        let line = mark.line as usize;
        if (1..=lines).contains(&line) && !marked.iter().any(|(l, _)| *l == line) {
            marked.push((line, crate::plugin_render::tone_colors(t, mark.tone).0));
        }
    }
    marked.sort_by_key(|(line, _)| *line);
    let block = |range: Range<usize>, color: Color, mark: bool| {
        let dot = if mark { "● " } else { "" };
        let content = range
            .map(|n| format!("{dot}{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        text(content)
            .font(fonts::MONO)
            .size(t.text.md)
            .line_height(iced::Pixels(LINE))
            .color(color)
            .wrapping(text::Wrapping::None)
            .align_x(iced::alignment::Horizontal::Right)
            .width(Length::Fill)
    };
    let mut numbers = column![];
    let mut next = 1;
    for (line, color) in marked {
        if line > next {
            numbers = numbers.push(block(next..line, c.text_subtle, false));
        }
        numbers = numbers.push(block(line..line + 1, color, true));
        next = line + 1;
    }
    if next <= lines {
        numbers = numbers.push(block(next..lines + 1, c.text_subtle, false));
    }
    container(numbers)
        .width(width)
        .height(height)
        .padding(iced::Padding {
            top: PADDING,
            right: 8.0,
            bottom: PADDING,
            left: 0.0,
        })
        .style(move |_| ui::surface(c.surface, None))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(editor: &mut Editor, text: &str) {
        for c in text.chars() {
            editor.apply(Edit::Action(Action::Edit(TextEdit::Insert(c))));
        }
    }

    fn page(value: &str, revision: u32, line: Option<u32>) -> View {
        View::Column {
            children: vec![View::Editor {
                id: "e".into(),
                value: value.into(),
                revision,
                line,
                language: Language::Yaml,
                marks: Vec::new(),
            }],
        }
    }

    #[test]
    fn a_file_keeps_its_bytes_through_the_editor() {
        for text in [
            "",
            "a",
            "a\n",
            "a\n\n",
            "\n",
            "a: 1\r\nb: é\r\n",
            "  x\n\ty",
        ] {
            assert_eq!(Content::<iced::Renderer>::with_text(text).text(), text);
        }
    }

    #[test]
    fn the_typed_text_stays_until_the_plugin_changes_the_revision() {
        let mut editors = Editors::default();
        assert!(editors.sync(&page("a: 1\n", 1, None)).is_empty());
        let paste = |s: &str| Edit::Action(Action::Edit(TextEdit::Paste(Arc::new(s.into()))));
        let (text, _) = editors.apply(0, "e", paste("# x\n"));
        assert_eq!(text.as_deref(), Some("# x\na: 1\n"));
        // Page redessinée avec l'ancien texte : la frappe reste.
        editors.sync(&page("a: 1\n", 1, None));
        assert_eq!(editors.get("e").unwrap().content.text(), "# x\na: 1\n");
        // Correction : nouveau texte, curseur sur la ligne, et annulable.
        assert_eq!(editors.sync(&page("# x\na: 2\n", 2, Some(2))), ["e"]);
        let editor = editors.get("e").unwrap();
        assert_eq!(editor.content.text(), "# x\na: 2\n");
        assert_eq!(editor.content.cursor().position.line, 1);
        let (text, _) = editors.apply(0, "e", Edit::Undo);
        assert_eq!(text.as_deref(), Some("# x\na: 1\n"));
        let (text, _) = editors.apply(0, "e", Edit::Redo);
        assert_eq!(text.as_deref(), Some("# x\na: 2\n"));
        // Ligne hors du texte : ramenée à la fin.
        editors.sync(&page("é", 3, Some(99)));
        assert_eq!(
            editors.get("e").unwrap().content.cursor().position,
            Position {
                line: 0,
                column: "é".len()
            }
        );
    }

    #[test]
    fn enter_keeps_the_indentation_and_words_are_undone_whole() {
        let mut editor = Editor::new("", 0);
        insert(&mut editor, "  web:");
        editor.apply(Edit::NewLine);
        insert(&mut editor, "x");
        assert_eq!(editor.content.text(), "  web:\n  x");
        editor.apply(Edit::Undo);
        assert_eq!(editor.content.text(), "  web:\n  ");
        editor.apply(Edit::Undo);
        assert_eq!(editor.content.text(), "  web:");
        editor.apply(Edit::Undo);
        assert_eq!(editor.content.text(), "  ");
        // Une nouvelle frappe oublie ce qui était rétabli.
        insert(&mut editor, "y");
        assert!(editor.apply(Edit::Redo).is_none());
    }

    #[test]
    fn a_text_too_long_to_be_saved_is_refused_whole() {
        let mut editor = Editor::new("a", 0);
        let paste = |n| Edit::Action(Action::Edit(TextEdit::Paste(Arc::new("x".repeat(n)))));
        assert!(editor.apply(paste(MAX_STACK_FILE)).is_none());
        assert_eq!(editor.content.text(), "a");
        assert!(editor.full);
        assert!(editor.apply(paste(MAX_STACK_FILE - 1)).is_some());
        assert!(!editor.full);
    }

    #[test]
    fn yaml_and_env_lines_are_colored() {
        let kinds = |language, line: &str| {
            tokens(language, line)
                .into_iter()
                .map(|(range, token)| (line[range].to_owned(), token))
                .collect::<Vec<_>>()
        };
        let one = |s: &str, t| (s.to_owned(), t);
        assert_eq!(
            kinds(Language::Yaml, "  - image: 'nginx:1' # é"),
            [
                one("image", Token::Key),
                one("'nginx:1'", Token::Text),
                one("# é", Token::Comment)
            ]
        );
        assert_eq!(
            kinds(Language::Yaml, "    URL: http://${HOST}:80#x"),
            [one("URL", Token::Key), one("${HOST}", Token::Variable)]
        );
        assert_eq!(
            kinds(Language::Yaml, "- \"${A}:80\""),
            [
                one("\"", Token::Text),
                one("${A}", Token::Variable),
                one(":80\"", Token::Text)
            ]
        );
        assert_eq!(
            kinds(Language::Yaml, "retries: 5"),
            [one("retries", Token::Key), one("5", Token::Number)]
        );
        assert_eq!(
            kinds(Language::Yaml, "\"a: b\": c"),
            [one("\"a: b\"", Token::Key)]
        );
        assert_eq!(kinds(Language::Yaml, "é ${"), []);
        assert_eq!(
            kinds(Language::Env, "A=${B}x"),
            [one("A", Token::Key), one("${B}", Token::Variable)]
        );
        assert_eq!(
            kinds(Language::Env, " # A=1"),
            [one("# A=1", Token::Comment)]
        );
    }

    #[test]
    fn scrolling_follows_the_cursor_only_when_it_leaves_the_view() {
        assert_eq!(axis(100.0, 400.0, 200.0, 20.0), None);
        assert_eq!(axis(100.0, 400.0, 40.0, 20.0), Some(40.0));
        assert_eq!(axis(100.0, 400.0, 490.0, 20.0), Some(110.0));
    }
}
