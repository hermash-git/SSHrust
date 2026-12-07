//! Point d'entrée de SSHRUST.
//!
//! `SSHRUST_HOSTS_FILE` permet d'utiliser un autre fichier d'hôtes (essais).

use sshrust_app::app::{App, WINDOW};
use sshrust_app::fonts;

fn main() -> iced::Result {
    fonts::ALL
        .into_iter()
        .fold(
            iced::application(App::new, App::update, App::view),
            |app, font| app.font(font),
        )
        .default_font(fonts::UI)
        .subscription(App::subscription)
        .title(App::title)
        .theme(App::iced_theme)
        .window_size(WINDOW)
        .run()
}
