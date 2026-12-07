//! Point d'entrée : fenêtre vide sur le fond du thème (étape 0).

use iced::widget::{container, text};
use iced::{Element, Length, Task};
use sshrust_app::theme::Theme;

struct App {
    theme: Theme,
}

#[derive(Debug, Clone)]
enum Message {}

fn boot() -> (App, Task<Message>) {
    (
        App {
            theme: Theme::dark(),
        },
        Task::none(),
    )
}

fn update(_app: &mut App, message: Message) -> Task<Message> {
    match message {}
}

fn view(app: &App) -> Element<'_, Message> {
    let colors = app.theme.colors;
    container(
        text("SSHRUST")
            .size(app.theme.text.h2)
            .color(colors.text_muted),
    )
    .center(Length::Fill)
    .style(move |_| container::Style {
        background: Some(colors.background.into()),
        ..container::Style::default()
    })
    .into()
}

fn main() -> iced::Result {
    iced::application(boot, update, view)
        .title("SSHRUST")
        .window_size((1100.0, 720.0))
        .run()
}
