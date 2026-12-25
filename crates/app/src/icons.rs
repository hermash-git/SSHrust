//! Icônes et courbes dessinées par SSHRUST (`canvas`), dans les couleurs du thème : aucune
//! image ni police d'icônes. Les plugins ne donnent qu'un nom d'icône (API 0.5).
//!
//! Tracés sur une grille de 24 × 24, dans un petit langage : `M x y` et `L x y` (aller,
//! tracer), `Q cx cy x y` (courbe), `O x y r` (cercle), `A x y r début fin` (arc, en degrés),
//! `Z` (fermer).

use std::cell::Cell;
use std::hash::{DefaultHasher, Hash, Hasher};

use iced::widget::canvas::{self, Canvas, LineCap, LineJoin, Path, Stroke, path};
use iced::{Color, Degrees, Element, Length, Point, Rectangle, Renderer, Theme, mouse};
use sshrust_plugin::api::Icon;

/// Côté de la grille des tracés.
const GRID: f32 = 24.0;
/// Valeurs dessinées au plus par une courbe.
pub const MAX_POINTS: usize = 120;

fn outline(icon: Icon) -> &'static str {
    match icon {
        Icon::Play => "M 7 4 L 20 12 L 7 20 Z",
        Icon::Stop => "M 6 6 L 18 6 L 18 18 L 6 18 Z",
        Icon::Restart => "A 12 12 8 0 290 M 20 4 L 20 9 L 14.5 9",
        Icon::Refresh => {
            "A 12 12 8 200 340 M 19.5 4 L 19.5 9.3 L 14.2 9.3 M 19.5 14.7 A 12 12 8 20 160 M 4.5 20 L 4.5 14.7 L 9.8 14.7"
        }
        Icon::Pause => "M 8 5 L 8 19 M 16 5 L 16 19",
        Icon::Terminal => "M 4 6 L 10 12 L 4 18 M 12 18 L 20 18",
        Icon::Log => "M 5 5 L 19 5 M 5 10 L 19 10 M 5 15 L 14 15 M 5 20 L 11 20",
        Icon::Trash => "M 4 7 L 20 7 M 9 7 L 9 4 L 15 4 L 15 7 M 6 7 L 7 20 L 17 20 L 18 7",
        Icon::Search => "O 11 11 7 M 16 16 L 21 21",
        Icon::Check => "M 5 12 L 10 17 L 19 7",
        Icon::Close => "M 6 6 L 18 18 M 18 6 L 6 18",
        Icon::Plus => "M 12 5 L 12 19 M 5 12 L 19 12",
        Icon::Upload => "M 12 20 L 12 5 M 5 12 L 12 5 L 19 12",
        Icon::Download => "M 12 4 L 12 19 M 5 12 L 12 19 L 19 12",
        Icon::Container => {
            "M 12 3 L 20 7.5 L 20 16.5 L 12 21 L 4 16.5 L 4 7.5 Z M 4 7.5 L 12 12 L 20 7.5 M 12 12 L 12 21"
        }
        Icon::Layers => "M 12 3 L 21 8 L 12 13 L 3 8 Z M 3 13 L 12 18 L 21 13",
        Icon::Disk => {
            "M 4 6 Q 4 3 12 3 Q 20 3 20 6 L 20 18 Q 20 21 12 21 Q 4 21 4 18 Z M 4 6 Q 4 9 12 9 Q 20 9 20 6 M 4 12 Q 4 15 12 15 Q 20 15 20 12"
        }
        Icon::Network => {
            "M 9 3 L 15 3 L 15 8 L 9 8 Z M 3 16 L 9 16 L 9 21 L 3 21 Z M 15 16 L 21 16 L 21 21 L 15 21 Z M 12 8 L 12 12 M 6 16 L 6 12 L 18 12 L 18 16"
        }
        Icon::Folder => "M 3 6 L 9 6 L 11 8 L 21 8 L 21 19 L 3 19 Z",
        Icon::Dashboard => {
            "M 4 4 L 11 4 L 11 11 L 4 11 Z M 14 4 L 20 4 L 20 11 L 14 11 Z M 4 14 L 11 14 L 11 20 L 4 20 Z M 14 14 L 20 14 L 20 20 L 14 20 Z"
        }
        Icon::Activity => "M 3 12 L 7 12 L 10 4 L 14 20 L 17 12 L 21 12",
        Icon::Warning => "M 12 4 L 21 20 L 3 20 Z M 12 10 L 12 14 M 12 17 L 12 17.5",
        Icon::Copy => "M 9 9 L 20 9 L 20 20 L 9 20 Z M 5 15 L 4 15 L 4 4 L 15 4 L 15 5",
        Icon::Key => "O 8 15 4 M 11 12 L 20 3 M 16 7 L 19 10",
        Icon::Back => "M 19 12 L 5 12 M 11 6 L 5 12 L 11 18",
        Icon::More => "M 5 12 L 5.5 12 M 12 12 L 12.5 12 M 19 12 L 19.5 12",
        Icon::ChevronDown => "M 6 9 L 12 15 L 18 9",
        Icon::ChevronRight => "M 9 6 L 15 12 L 9 18",
    }
}

/// Étape d'un tracé.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point),
    Circle(Point, f32),
    Arc(Point, f32, f32, f32),
    Close,
}

/// Lit un tracé ; `None` s'il est mal écrit (vérifié par un test pour chaque icône).
fn steps(outline: &str) -> Option<Vec<Step>> {
    let mut words = outline.split_whitespace();
    let mut steps = Vec::new();
    while let Some(word) = words.next() {
        let mut number = || words.next()?.parse::<f32>().ok();
        steps.push(match word {
            "M" => Step::Move(Point::new(number()?, number()?)),
            "L" => Step::Line(Point::new(number()?, number()?)),
            "Q" => Step::Curve(
                Point::new(number()?, number()?),
                Point::new(number()?, number()?),
            ),
            "O" => Step::Circle(Point::new(number()?, number()?), number()?),
            "A" => Step::Arc(
                Point::new(number()?, number()?),
                number()?,
                number()?,
                number()?,
            ),
            "Z" => Step::Close,
            _ => return None,
        });
    }
    Some(steps)
}

/// Tracé agrandi ou réduit à `size` pixels.
fn shape(icon: Icon, size: f32) -> Path {
    let k = size / GRID;
    let at = |p: Point| Point::new(p.x * k, p.y * k);
    Path::new(|b| {
        for step in steps(outline(icon)).unwrap_or_default() {
            match step {
                Step::Move(p) => b.move_to(at(p)),
                Step::Line(p) => b.line_to(at(p)),
                Step::Curve(control, p) => b.quadratic_curve_to(at(control), at(p)),
                Step::Circle(center, radius) => b.circle(at(center), radius * k),
                Step::Arc(center, radius, start, end) => b.arc(path::Arc {
                    center: at(center),
                    radius: radius * k,
                    start_angle: Degrees(start).into(),
                    end_angle: Degrees(end).into(),
                }),
                Step::Close => b.close(),
            }
        }
    })
}

fn stroke(color: Color, width: f32) -> Stroke<'static> {
    Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
    .with_color(color)
}

/// Dessin gardé d'une image à l'autre, refait seulement si le contenu change.
#[derive(Default)]
struct Kept {
    cache: canvas::Cache,
    key: Cell<u64>,
}

impl Kept {
    fn key(&self, content: impl Hash, color: Color) {
        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        [color.r, color.g, color.b, color.a]
            .map(f32::to_bits)
            .hash(&mut hasher);
        let key = hasher.finish();
        if self.key.replace(key) != key {
            self.cache.clear();
        }
    }
}

struct IconShape {
    icon: Icon,
    color: Color,
}

impl<M> canvas::Program<M> for IconShape {
    type State = Kept;

    fn draw(
        &self,
        state: &Kept,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        state.key(self.icon, self.color);
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            let size = frame.width().min(frame.height());
            frame.stroke(
                &shape(self.icon, size),
                stroke(self.color, (size / GRID * 2.0).max(1.2)),
            );
        })]
    }
}

/// Icône carrée de `size` pixels.
pub fn icon<'a, M: 'a>(icon: Icon, color: Color, size: f32) -> Element<'a, M> {
    Canvas::new(IconShape { icon, color })
        .width(size)
        .height(size)
        .into()
}

struct Curve {
    values: Vec<u32>,
    max: u32,
    color: Color,
}

/// Points d'une courbe : la valeur la plus récente touche le bord droit ; peu de valeurs
/// n'occupent que la droite (la courbe se remplit au lieu de s'étirer).
fn points(values: &[u32], max: u32, width: f32, height: f32, slots: usize) -> Vec<Point> {
    let top = values.iter().copied().max().unwrap_or(0).max(max).max(1) as f32;
    let step = width / (slots.max(values.len()).max(2) - 1) as f32;
    let start = width - step * values.len().saturating_sub(1) as f32;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let y = height - 1.5 - *v as f32 / top * (height - 3.0);
            Point::new(start + step * i as f32, y)
        })
        .collect()
}

/// Places d'une courbe tant qu'elle a moins de valeurs que ça.
const SLOTS: usize = 20;

impl<M> canvas::Program<M> for Curve {
    type State = Kept;

    fn draw(
        &self,
        state: &Kept,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        state.key((&self.values, self.max), self.color);
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            let points = points(&self.values, self.max, frame.width(), frame.height(), SLOTS);
            let Some((first, rest)) = points.split_first() else {
                return;
            };
            let line = Path::new(|b| {
                b.move_to(*first);
                rest.iter().for_each(|p| b.line_to(*p));
            });
            frame.stroke(&line, stroke(self.color, 1.6));
        })]
    }
}

/// Petite courbe des dernières valeurs.
pub fn sparkline<'a, M: 'a>(
    values: &[u32],
    max: u32,
    color: Color,
    width: impl Into<Length>,
    height: f32,
) -> Element<'a, M> {
    let values = values[values.len().saturating_sub(MAX_POINTS)..].to_vec();
    Canvas::new(Curve { values, max, color })
        .width(width)
        .height(height)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_well_written_and_stays_in_its_square() {
        for icon in Icon::ALL {
            let steps = steps(outline(icon)).unwrap_or_else(|| panic!("{icon:?}"));
            let inside = |p: Point| (0.0..=GRID).contains(&p.x) && (0.0..=GRID).contains(&p.y);
            assert!(steps.len() >= 2, "{icon:?}");
            for step in steps {
                assert!(
                    match step {
                        Step::Move(p) | Step::Line(p) => inside(p),
                        Step::Curve(a, b) => inside(a) && inside(b),
                        Step::Circle(c, r) | Step::Arc(c, r, ..) =>
                            inside(Point::new(c.x - r, c.y - r))
                                && inside(Point::new(c.x + r, c.y + r)),
                        Step::Close => true,
                    },
                    "{icon:?}: {step:?}"
                );
            }
        }
        assert!(steps("M 1").is_none() && steps("X 1 2").is_none());
    }

    #[test]
    fn a_curve_ends_at_the_right_edge_and_never_leaves_its_box() {
        let all = points(&[0, 50, 100], 0, 80.0, 20.0, 20);
        assert_eq!(all.last().unwrap().x, 80.0);
        assert!(all[0].x > 60.0, "peu de valeurs = à droite");
        assert!(all.iter().all(|p| (0.0..=20.0).contains(&p.y)));
        assert!(all[2].y < all[0].y, "plus grand = plus haut");
        assert!(points(&[], 0, 80.0, 20.0, 20).is_empty());
        // Une valeur nulle partout reste en bas (pas de division par zéro).
        assert!(points(&[0, 0], 0, 80.0, 20.0, 20)[0].y > 18.0);
    }
}
