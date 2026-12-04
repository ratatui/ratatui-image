//! Terminal stdio query parser module.
//!
//! [`QueryStdioOptions`] and [`query`] write the query, and [`Parser`] reads the
//! terminal's replies back into [`Response`]s.
mod parser;
mod query;

pub use parser::Parser;
pub use query::{QueryStdioOptions, query};

/// A reply from the terminal to one of the queries written by [`query`].
///
/// Each variant documents which query it answers, and what the query is otherwise called. The
/// [`Response::Status`] reply comes last, as it answers the final query, which all terminals
/// implement.
#[derive(Debug, PartialEq, Clone)]
pub enum Response {
    /// Reply to Primary Device Attributes (DA1, `CSI c`): attribute `4` means sixel is supported.
    Sixel,
    /// Reply to Primary Device Attributes (DA1, `CSI c`): attribute `28` means rectangular editing
    /// operations are supported.
    RectangularOps,
    /// Reply to Primary Device Attributes (DA1, `CSI c`): only Bobcat replies with `1337`, meaning
    /// iTerm2 is supported. Bobcat does not reply to ReportCellSize nor XtVersion.
    Iterm2,
    /// Reply to the kitty graphics query `APC G i=31,...,a=q` (`\x1b_Gi=31;OK`): kitty graphics
    /// protocol is supported.
    Kitty,
    /// Reply to the kitty graphics query with `o=z` and image id 32: zlib transmission compression
    /// is supported.
    KittyCompression,
    /// Reply to the kitty graphics query with `t=s` and image id 33: POSIX shared memory
    /// transmission is supported.
    KittySharedMemory,
    /// Reply to the window manipulation report of character cell size in pixels (`CSI 16 t`, also
    /// known as XTWINOPS), `CSI 6 ; height ; width t`.
    CellSize { width: u16, height: u16 },
    /// Reply to iTerm2's `OSC 1337 ; ReportCellSize` query. The size is in points, and the scale
    /// converts it to pixels.
    Iterm2CellSize {
        width: f64,
        height: f64,
        scale: Option<f64>,
    },
    /// Reply to the Cursor Position Report (CPR, `CSI 6 n`), used to detect [Text Sizing Protocol]
    /// support.
    ///
    /// [Text Sizing Protocol] <https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>
    CursorPositionReport { column: u16, row: u16 },
    /// Reply to the background color query (`OSC 11 ; ?`), scaled to 8 bits per channel.
    Background { r: u8, g: u8, b: u8 },
    /// Reply to Secondary Device Attributes (DA2, `CSI > c`), which is sent only to detect tmux.
    /// Tmux answers it itself, with type `84` ("T"), instead of forwarding it to the terminal.
    Tmux,
    /// Reply to XTVERSION (`CSI > q`): terminal name and version, e.g.
    /// `WezTerm 20240203-110809-5046fc22`.
    XtVersion(String),
    /// Reply to the Device Status Report (DSR, `CSI 5 n`, answered by `CSI 0 n`). This is the
    /// last query sent and is understood by all terminals, so it marks the end of the replies.
    Status,
}

/// Tmux escaping needs some special start and end wrapper sequence, and double escapes.
///
/// Returns start, escape, and end strings, which are empty strings and a normal escape character if
/// not tmux, so this can be used unconditionally.
pub fn tmux_start_escape_end(is_tmux: bool) -> (&'static str, &'static str, &'static str) {
    match is_tmux {
        false => ("", "\x1b", ""),
        true => ("\x1bPtmux;", "\x1b\x1b", "\x1b\\"),
    }
}
