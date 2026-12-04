//! Terminal stdio query parser module.
//!
//! [`QueryStdioOptions`] and [`query`] write the query, and [`Parser`] reads the
//! terminal's replies back into [`Response`]s.
mod parser;
mod query;

pub use parser::Parser;
pub use query::{QueryStdioOptions, query};

#[derive(Debug, PartialEq, Clone)]
pub enum Response {
    Kitty,
    Sixel,
    RectangularOps,
    KittyCompression,
    KittySharedMemory,
    CellSize {
        width: u16,
        height: u16,
    },
    Iterm2CellSize {
        width: f64,
        height: f64,
        scale: Option<f64>,
    },
    CursorPositionReport {
        column: u16,
        row: u16,
    },
    Background {
        r: u8,
        g: u8,
        b: u8,
    },
    Status,
    Iterm2,
    Tmux,
    XtVersion(String),
}

/// Tmux escaping needs some special start and end wrapper sequence, and double escapes.
///
/// Returns start, escape, and end strings, which are empty strings and a normal escape character if
/// not tmux, so this can be used inconditionally.
pub fn tmux_start_escape_end(is_tmux: bool) -> (&'static str, &'static str, &'static str) {
    match is_tmux {
        false => ("", "\x1b", ""),
        true => ("\x1bPtmux;", "\x1b\x1b", "\x1b\\"),
    }
}
