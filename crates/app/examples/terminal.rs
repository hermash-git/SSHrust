//! Étapes 2b/2c : vraie session SSH dans la fenêtre iced (moteur, saisie, redimensionnement,
//! historique à la molette, sélection à la souris, copier-coller).
//!
//! Raccourcis : Ctrl+Maj+C copie la sélection, Ctrl+Maj+V ou Maj+Inser colle,
//! Maj+PageHaut/PageBas fait défiler l'historique.
//!
//! `cargo run -p sshrust-app --example terminal -- <SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]`
//!
//! Secrets : `SSHRUST_PASSWORD` / `SSHRUST_PASSPHRASE`, sinon les valeurs jetables du
//! conteneur de test. Jamais en argument (visibles dans `ps`).

use std::path::PathBuf;

use iced::futures::{SinkExt, Stream};
use iced::keyboard::{Key, key::Named};
use iced::widget::canvas::Canvas;
use iced::{Element, Length, Size, Subscription, Task, clipboard, keyboard, window};
use sshrust_app::theme::Theme;
use sshrust_core::{Auth, Session, ShellEvent, Target, Zeroizing};
use sshrust_terminal::{
    CellMetrics, Engine, Screen, TerminalEvent, TerminalView, encode_key, encode_paste,
    key_for_terminal,
};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

const WINDOW: Size = Size::new(1100.0, 720.0);

/// Ce qui identifie l'abonnement de session (doit être `Hash`, sans secret).
#[derive(Debug, Clone, Hash)]
struct Connection {
    target: Target,
    key: Option<PathBuf>,
}

/// Ordres de l'interface vers la tâche de session.
#[derive(Debug)]
enum Command {
    Write(Vec<u8>),
    Resize(u32, u32),
}

/// Événements de la tâche de session vers l'interface.
#[derive(Debug, Clone)]
enum SessionEvent {
    Ready(UnboundedSender<Command>),
    Output(Vec<u8>),
    Closed(Option<u32>),
    Failed(String),
}

#[derive(Debug, Clone)]
enum Message {
    Session(SessionEvent),
    Key(keyboard::Event),
    Terminal(TerminalEvent),
    Paste(Option<String>),
    Resized(Size),
}

enum Status {
    Connecting,
    Connected,
    Closed(Option<u32>),
    Failed,
}

struct App {
    connection: Connection,
    engine: Engine,
    screen: Screen,
    metrics: CellMetrics,
    commands: Option<UnboundedSender<Command>>,
    status: Status,
}

fn parse_args() -> Result<Connection, String> {
    const USAGE: &str =
        "usage : terminal <SHA256:…> [--key CHEMIN] [--user U] [--host H] [--port P]";
    let mut args = std::env::args().skip(1);
    let mut connection = Connection {
        target: Target {
            host: "127.0.0.1".into(),
            port: 2222,
            user: "test".into(),
            host_fingerprint: args.next().ok_or(USAGE)?,
        },
        key: None,
    };
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        let target = &mut connection.target;
        match flag.as_str() {
            "--key" => connection.key = Some(value.into()),
            "--user" => target.user = value,
            "--host" => target.host = value,
            "--port" => target.port = value.parse().map_err(|_| "port invalide")?,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(connection)
}

fn boot() -> (App, Task<Message>) {
    let connection = parse_args().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let metrics = CellMetrics::default();
    let (cols, rows) = metrics.grid_size(WINDOW);
    let engine = Engine::new(cols, rows, Theme::dark().terminal_palette());
    let screen = engine.snapshot();
    let app = App {
        connection,
        engine,
        screen,
        metrics,
        commands: None,
        status: Status::Connecting,
    };
    (app, Task::none())
}

impl App {
    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            // La tâche peut être terminée (session fermée) : on ignore l'erreur.
            let _ = commands.send(command);
        }
    }

    /// Défile dans l'historique (positif = vers le haut).
    fn scroll(&mut self, lines: i32) -> Task<Message> {
        self.engine.scroll(lines);
        self.screen = self.engine.snapshot();
        Task::none()
    }

    /// Message local affiché dans le terminal (connexion fermée, erreur).
    fn notice(&mut self, text: &str) {
        self.engine
            .feed(format!("\r\n\x1b[0m[{text}]\r\n").as_bytes());
        self.screen = self.engine.snapshot();
    }
}

fn update(app: &mut App, message: Message) -> Task<Message> {
    match message {
        Message::Session(event) => match event {
            SessionEvent::Ready(commands) => {
                app.commands = Some(commands);
                app.status = Status::Connected;
                // Le PTY est ouvert en 80×24 : on envoie tout de suite la vraie taille.
                let (cols, rows) = app.engine.size();
                app.send(Command::Resize(cols as u32, rows as u32));
            }
            SessionEvent::Output(bytes) => {
                app.engine.feed(&bytes);
                let replies = app.engine.take_replies();
                if !replies.is_empty() {
                    app.send(Command::Write(replies));
                }
                app.screen = app.engine.snapshot();
            }
            SessionEvent::Closed(code) => {
                app.status = Status::Closed(code);
                app.commands = None;
                app.notice(&format!("session fermée, code de sortie : {code:?}"));
            }
            SessionEvent::Failed(error) => {
                app.status = Status::Failed;
                app.commands = None;
                app.notice(&format!("erreur : {error}"));
            }
        },
        Message::Key(keyboard::Event::KeyPressed {
            key,
            modified_key,
            location,
            modifiers,
            text,
            ..
        }) => {
            let mode = app.engine.input_mode();
            let is = |c: &str| matches!(&key, Key::Character(k) if k.eq_ignore_ascii_case(c));
            let ctrl_shift = modifiers.control() && modifiers.shift();

            // Raccourcis de l'application, interceptés AVANT l'encodage.
            if ctrl_shift && is("c") {
                return app
                    .engine
                    .selection_text()
                    .map_or(Task::none(), clipboard::write);
            }
            if (ctrl_shift && is("v")) || (modifiers.shift() && key == Key::Named(Named::Insert)) {
                return clipboard::read().map(Message::Paste);
            }
            // Dans l'écran alternatif (vim, less…), Maj+PageHaut/Bas reste au programme.
            if modifiers.shift() && !mode.alt_screen {
                let page = app.engine.size().1 as i32;
                match key {
                    Key::Named(Named::PageUp) => return app.scroll(page),
                    Key::Named(Named::PageDown) => return app.scroll(-page),
                    _ => {}
                }
            }

            let key = key_for_terminal(&key, &modified_key, location);
            if let Some(bytes) = encode_key(key, modifiers, text.as_deref(), mode) {
                app.engine.scroll_to_bottom();
                app.screen = app.engine.snapshot();
                app.send(Command::Write(bytes));
            }
        }
        Message::Key(_) => {}
        Message::Terminal(event) => match event {
            TerminalEvent::SelectionStart {
                row,
                col,
                right_half,
                kind,
            } => {
                app.engine.start_selection(row, col, right_half, kind);
                app.screen = app.engine.snapshot();
            }
            TerminalEvent::SelectionUpdate {
                row,
                col,
                right_half,
            } => {
                app.engine.update_selection(row, col, right_half);
                app.screen = app.engine.snapshot();
            }
            TerminalEvent::SelectionEnd => {}
            TerminalEvent::Scroll(lines) => {
                let mode = app.engine.input_mode();
                if mode.alt_screen {
                    // Pas d'historique dans l'écran alternatif : la molette envoie des flèches,
                    // comme xterm et alacritty (vim, less, man défilent ainsi).
                    let arrow = if lines > 0 {
                        Named::ArrowUp
                    } else {
                        Named::ArrowDown
                    };
                    let key = Key::Named(arrow);
                    if let Some(bytes) = encode_key(&key, keyboard::Modifiers::empty(), None, mode)
                    {
                        app.send(Command::Write(bytes.repeat(lines.unsigned_abs() as usize)));
                    }
                } else {
                    return app.scroll(lines);
                }
            }
        },
        Message::Paste(Some(text)) => {
            let bytes = encode_paste(&text, app.engine.input_mode().bracketed_paste);
            app.engine.scroll_to_bottom();
            app.screen = app.engine.snapshot();
            app.send(Command::Write(bytes));
        }
        Message::Paste(None) => {}
        Message::Resized(size) => {
            let (cols, rows) = app.metrics.grid_size(size);
            if (cols, rows) != app.engine.size() {
                app.engine.resize(cols, rows);
                app.screen = app.engine.snapshot();
                app.send(Command::Resize(cols as u32, rows as u32));
            }
        }
    }
    Task::none()
}

fn view(app: &App) -> Element<'_, Message> {
    Canvas::new(TerminalView::new(&app.screen, app.metrics).on_event(Message::Terminal))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn subscription(app: &App) -> Subscription<Message> {
    Subscription::batch([
        Subscription::run_with(app.connection.clone(), session).map(Message::Session),
        keyboard::listen().map(Message::Key),
        window::resize_events().map(|(_, size)| Message::Resized(size)),
    ])
}

fn title(app: &App) -> String {
    let t = &app.connection.target;
    let state = match &app.status {
        Status::Connecting => "connexion…".to_owned(),
        Status::Connected => app.engine.title().unwrap_or("connecté").to_owned(),
        Status::Closed(code) => format!("fermée ({code:?})"),
        Status::Failed => "erreur".to_owned(),
    };
    format!("SSHRUST · {}@{}:{} · {state}", t.user, t.host, t.port)
}

/// Tâche de session : connexion, puis boucle entre les ordres de l'interface et le shell.
fn session(connection: &Connection) -> impl Stream<Item = SessionEvent> + use<> {
    let connection = connection.clone();
    iced::stream::channel(64, async move |mut output| {
        if let Err(error) = run_session(&connection, &mut output).await {
            let _ = output.send(SessionEvent::Failed(error.to_string())).await;
        }
        // Un abonnement ne doit pas se terminer seul.
        std::future::pending::<()>().await;
    })
}

async fn run_session(
    connection: &Connection,
    output: &mut iced::futures::channel::mpsc::Sender<SessionEvent>,
) -> sshrust_core::Result<()> {
    let secret = |var: &str, default: &str| {
        Zeroizing::new(std::env::var(var).unwrap_or_else(|_| default.into()))
    };
    let auth = match &connection.key {
        None => Auth::Password(secret("SSHRUST_PASSWORD", "sshrust-test")),
        Some(path) => Auth::Key {
            path: path.clone(),
            passphrase: Some(secret("SSHRUST_PASSPHRASE", "sshrust-key-pass")),
        },
    };
    let session = Session::connect(&connection.target, &auth).await?;
    drop(auth);
    let mut shell = session.open_shell(80, 24).await?;

    let (commands, mut orders) = unbounded_channel();
    let _ = output.send(SessionEvent::Ready(commands)).await;

    loop {
        tokio::select! {
            event = shell.next_event() => match event {
                Some(ShellEvent::Output(bytes)) => {
                    let _ = output.send(SessionEvent::Output(bytes)).await;
                }
                Some(ShellEvent::Closed { exit_status }) => {
                    let _ = output.send(SessionEvent::Closed(exit_status)).await;
                    break;
                }
                None => break,
            },
            order = orders.recv() => match order {
                Some(Command::Write(bytes)) => shell.write(&bytes).await?,
                Some(Command::Resize(cols, rows)) => shell.resize(cols, rows).await?,
                None => break,
            },
        }
    }
    let _ = session.disconnect().await;
    Ok(())
}

fn main() -> iced::Result {
    iced::application(boot, update, view)
        .subscription(subscription)
        .title(title)
        .window_size(WINDOW)
        .run()
}
