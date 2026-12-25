//! Rangée qui ne coupe jamais un élément (étape 26) : elle place les éléments qui tiennent
//! ENTIERS, puis l'élément « plus » (le dernier enfant) s'il en reste qui ne tiennent pas.
//! Les éléments masqués ne sont ni dessinés ni joignables (clic, survol, bulles).
//!
//! Pourquoi un widget : iced ne dit pas à la vue quelle largeur a un texte, et un
//! `scrollable` horizontal coupait le dernier bouton sans montrer qu'il défile (la molette
//! verticale n'y fait rien sous Linux).

use iced::advanced::layout::{Layout, Limits, Node};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell, mouse, overlay, renderer};
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector};

/// Nombre d'éléments affichés entiers et présence de « plus », pour des éléments de
/// largeurs `widths`, un « plus » de largeur `more` et une place `max`.
pub fn fit(widths: &[f32], more: f32, spacing: f32, max: f32) -> (usize, bool) {
    let gaps = spacing * widths.len().saturating_sub(1) as f32;
    if !max.is_finite() || widths.iter().sum::<f32>() + gaps <= max {
        return (widths.len(), false);
    }
    // Même « plus » ne tient pas : rien (il déborderait sur « Modifier »).
    if more > max {
        return (0, false);
    }
    // Place laissée aux éléments devant « plus ».
    let room = max - more - spacing;
    let mut end = 0.0;
    let mut count = 0;
    for width in widths {
        let next = if count == 0 {
            *width
        } else {
            end + spacing + width
        };
        if next > room {
            break;
        }
        end = next;
        count += 1;
    }
    (count, true)
}

pub struct Overflow<'a, Message, Theme = iced::Theme, Renderer = iced::Renderer> {
    /// Éléments, puis « plus » en dernier.
    children: Vec<Element<'a, Message, Theme, Renderer>>,
    spacing: f32,
}

impl<'a, Message, Theme, Renderer> Overflow<'a, Message, Theme, Renderer> {
    pub fn new(
        items: impl IntoIterator<Item = Element<'a, Message, Theme, Renderer>>,
        more: impl Into<Element<'a, Message, Theme, Renderer>>,
        spacing: f32,
    ) -> Self {
        let mut children: Vec<_> = items.into_iter().collect();
        children.push(more.into());
        Self { children, spacing }
    }
}

/// Un enfant est affiché s'il finit dans la rangée (les masqués sont placés après elle).
fn shown(child: Rectangle, bounds: Rectangle) -> bool {
    child.x + child.width <= bounds.x + bounds.width + 0.5
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Overflow<'_, Message, Theme, Renderer>
where
    Renderer: iced::advanced::Renderer,
{
    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        let limits = limits.width(Length::Fill).height(Length::Shrink);
        let max = limits.max();
        // Largeur naturelle de chaque enfant (jamais réduite : un texte ne se replie pas).
        let natural = Limits::new(Size::ZERO, Size::new(f32::INFINITY, max.height));
        let mut nodes: Vec<Node> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .map(|(child, tree)| child.as_widget_mut().layout(tree, renderer, &natural))
            .collect();
        let Some((more, items)) = nodes.split_last() else {
            return Node::new(Size::ZERO);
        };
        let widths: Vec<f32> = items.iter().map(|n| n.size().width).collect();
        let (count, show_more) = fit(&widths, more.size().width, self.spacing, max.width);
        let height = nodes.iter().map(|n| n.size().height).fold(0.0, f32::max);
        let width = if max.width.is_finite() {
            max.width
        } else {
            widths.iter().sum::<f32>() + self.spacing * widths.len() as f32
        };
        let last = nodes.len() - 1;
        let mut x = 0.0;
        for (i, node) in nodes.iter_mut().enumerate() {
            let size = node.size();
            let y = (height - size.height) / 2.0;
            if (i < last && i < count) || (i == last && show_more) {
                node.move_to_mut(Point::new(x, y));
                x += size.width + self.spacing;
            } else {
                node.move_to_mut(Point::new(width + 1.0, y));
            }
        }
        Node::with_children(Size::new(width, height), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let bounds = layout.bounds();
        operation.container(None, bounds);
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
                .filter(|(_, l)| shown(l.bounds(), bounds))
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter(|(_, l)| shown(l.bounds(), bounds))
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let bounds = layout.bounds();
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .filter(|(_, l)| shown(l.bounds(), bounds))
            .map(|((child, state), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .filter(|(_, l)| shown(l.bounds(), bounds))
        {
            child
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let bounds = layout.bounds();
        let overlays: Vec<_> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
            .filter(|(_, l)| shown(l.bounds(), bounds))
            .filter_map(|((child, state), layout)| {
                child
                    .as_widget_mut()
                    .overlay(state, layout, renderer, viewport, translation)
            })
            .collect();
        (!overlays.is_empty()).then(|| overlay::Group::with_children(overlays).overlay())
    }
}

impl<'a, Message, Theme, Renderer> From<Overflow<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: iced::advanced::Renderer + 'a,
{
    fn from(row: Overflow<'a, Message, Theme, Renderer>) -> Self {
        Element::new(row)
    }
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn everything_fits_without_more() {
        assert_eq!(fit(&[100.0, 100.0], 30.0, 10.0, 210.0), (2, false));
        assert_eq!(fit(&[], 30.0, 10.0, 0.0), (0, false));
    }

    #[test]
    fn only_whole_items_are_kept_before_more() {
        // 3 × 100 + 2 × 10 = 320 > 300 : « plus » (30) prend sa place, 2 tiennent entiers.
        assert_eq!(fit(&[100.0, 100.0, 100.0], 30.0, 10.0, 300.0), (2, true));
        // Place devant « plus » : 250 - 30 - 10 = 210, le 2e finit pile à 210.
        assert_eq!(fit(&[100.0, 100.0, 100.0], 30.0, 10.0, 250.0), (2, true));
        assert_eq!(fit(&[100.0, 100.0, 100.0], 30.0, 10.0, 240.0), (1, true));
    }

    #[test]
    fn a_very_narrow_row_shows_only_more() {
        assert_eq!(fit(&[100.0, 100.0], 30.0, 10.0, 60.0), (0, true));
    }

    #[test]
    fn nothing_is_drawn_past_a_row_too_narrow_for_more() {
        assert_eq!(fit(&[100.0, 100.0], 30.0, 10.0, 20.0), (0, false));
        assert_eq!(fit(&[100.0, 100.0], 30.0, 10.0, 0.0), (0, false));
    }
}
