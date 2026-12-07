//! Moteur de terminal, saisie clavier et widget iced.

pub mod engine;
pub mod widget;

pub use engine::{Cursor, CursorShape, Engine, Palette, Rgb, Screen, ScreenCell};
pub use widget::{CellMetrics, TerminalView};
pub mod testdata;
