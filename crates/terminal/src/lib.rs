//! Moteur de terminal, saisie clavier et widget iced.

pub mod engine;
pub mod highlight;
pub mod input;
pub mod links;
pub mod log_text;
pub mod mouse;
pub mod search;
pub mod widget;

pub use engine::{Cursor, CursorShape, Engine, Palette, Rgb, Screen, ScreenCell, SelectionKind};
pub use highlight::{Highlight, MAX_PATTERN_LEN, PatternError};
pub use input::{InputMode, encode_key, encode_paste, encode_snippet, key_for_terminal};
pub use links::{MAX_LINK_LEN, is_openable};
pub use log_text::LogText;
pub use mouse::{
    MouseAction, MouseButton, MouseEncoding, MouseProtocol, MouseTracking, encode_mouse,
};
pub use search::{MAX_MATCHES, SearchStatus};
pub use widget::{CellMetrics, TerminalEvent, TerminalView};
pub mod testdata;
