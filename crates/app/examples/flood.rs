//! Étape 2a : grille alacritty_terminal dessinée par le canvas iced, sous un flot de données.
//!
//! `cargo run --release -p sshrust-app --example flood [-- MÉGAOCTETS]` (20 par défaut)
//!
//! Chaque image, on nourrit le moteur pendant au plus 8 ms puis on redessine. À la fin, les
//! statistiques (intervalle entre images, durée de `draw`) sont affichées dans la console et
//! le titre. La fenêtre reste ouverte et redimensionnable ; plus aucun redessin permanent.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use iced::widget::canvas::{self, Canvas, Geometry};
use iced::{Element, Length, Rectangle, Renderer, Size, Subscription, Task, mouse, window};
use sshrust_app::fonts;
use sshrust_app::theme::Theme;
use sshrust_terminal::{CellMetrics, Engine, Screen, TerminalView, testdata};

const WINDOW: Size = Size::new(1100.0, 720.0);
const FEED_BUDGET: Duration = Duration::from_millis(8);
const CHUNK: usize = 16 * 1024;

struct Flood {
    engine: Engine,
    screen: Screen,
    metrics: CellMetrics,
    data: Vec<u8>,
    pos: usize,
    started: Option<Instant>,
    last_frame: Option<Instant>,
    frame_intervals: Vec<Duration>,
    draw_times: RefCell<Vec<Duration>>,
    report: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Frame(Instant),
    Resized(Size),
}

fn boot() -> (Flood, Task<Message>) {
    let megabytes: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(20);
    let metrics = fonts::terminal_metrics(14.0);
    let (cols, rows) = metrics.grid_size(WINDOW);
    let engine = Engine::new(cols, rows, Theme::dark().terminal_palette());
    let screen = engine.snapshot();
    let flood = Flood {
        engine,
        screen,
        metrics,
        data: testdata::flood(megabytes * 1024 * 1024),
        pos: 0,
        started: None,
        last_frame: None,
        frame_intervals: Vec::new(),
        draw_times: RefCell::new(Vec::new()),
        report: None,
    };
    (flood, Task::none())
}

fn update(app: &mut Flood, message: Message) -> Task<Message> {
    match message {
        Message::Frame(now) => {
            if app.report.is_some() {
                return Task::none();
            }
            app.started.get_or_insert(now);
            if let Some(last) = app.last_frame.replace(now) {
                app.frame_intervals.push(now - last);
            }
            let budget = Instant::now();
            while app.pos < app.data.len() && budget.elapsed() < FEED_BUDGET {
                let end = (app.pos + CHUNK).min(app.data.len());
                app.engine.feed(&app.data[app.pos..end]);
                app.pos = end;
            }
            app.screen = app.engine.snapshot();
            if app.pos == app.data.len() {
                let report = app.report(now);
                println!("{report}");
                app.report = Some(report);
            }
        }
        Message::Resized(size) => {
            let (cols, rows) = app.metrics.grid_size(size);
            app.engine.resize(cols, rows);
            app.screen = app.engine.snapshot();
        }
    }
    Task::none()
}

impl Flood {
    fn report(&self, now: Instant) -> String {
        let total = now - self.started.unwrap_or(now);
        let mb = self.data.len() as f64 / 1_048_576.0;
        // Le premier intervalle inclut le démarrage (fenêtre, polices) : mesuré à part.
        let (warmup, steady) = self
            .frame_intervals
            .split_first()
            .unwrap_or((&Duration::ZERO, &[]));
        format!(
            "{mb:.0} Mo en {:.2} s ({:.1} Mo/s), {}x{} cellules, {} images\n  \
             première image          : {:.1} ms\n  \
             intervalle entre images : {}\n  durée de draw           : {}",
            total.as_secs_f64(),
            mb / total.as_secs_f64(),
            self.screen.cols,
            self.screen.rows,
            self.frame_intervals.len() + 1,
            warmup.as_secs_f64() * 1000.0,
            stats(steady),
            stats(&self.draw_times.borrow()),
        )
    }
}

fn stats(samples: &[Duration]) -> String {
    if samples.is_empty() {
        return "aucune mesure".into();
    }
    let mut ms: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    let p95 = ms[(ms.len() * 95 / 100).min(ms.len() - 1)];
    format!(
        "moyenne {mean:.1} ms, p95 {p95:.1} ms, max {:.1} ms",
        ms[ms.len() - 1]
    )
}

fn view(app: &Flood) -> Element<'_, Message> {
    Canvas::new(Timed {
        view: TerminalView::new(&app.screen, app.metrics).font(fonts::MONO),
        times: &app.draw_times,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

fn subscription(app: &Flood) -> Subscription<Message> {
    let resize = window::resize_events().map(|(_, size)| Message::Resized(size));
    if app.report.is_none() {
        // `frames` provoque un redessin permanent : seulement pendant le flot.
        Subscription::batch([window::frames().map(Message::Frame), resize])
    } else {
        resize
    }
}

fn title(app: &Flood) -> String {
    match &app.report {
        Some(report) => format!("flood terminé : {}", report.lines().next().unwrap_or("")),
        None => format!("flood : {} %", app.pos * 100 / app.data.len().max(1)),
    }
}

/// Enveloppe de mesure : chronomètre `draw` sans toucher au widget.
struct Timed<'a> {
    view: TerminalView<'a, Message>,
    times: &'a RefCell<Vec<Duration>>,
}

impl canvas::Program<Message> for Timed<'_> {
    type State = <TerminalView<'static, Message> as canvas::Program<Message>>::State;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &iced::Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let start = Instant::now();
        let geometry =
            canvas::Program::<Message>::draw(&self.view, state, renderer, theme, bounds, cursor);
        self.times.borrow_mut().push(start.elapsed());
        geometry
    }
}

fn main() -> iced::Result {
    let app = fonts::ALL
        .into_iter()
        .fold(iced::application(boot, update, view), |app, font| {
            app.font(font)
        });
    app.subscription(subscription)
        .title(title)
        .window_size(WINDOW)
        .run()
}
