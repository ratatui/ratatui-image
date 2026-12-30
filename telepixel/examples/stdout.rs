//! Shows an image in the terminal with no TUI library at all.
//!
//! The only thing that telepixel does not do is write cells to the terminal, which is what a
//! [`Surface`] is for. This one moves the cursor to each cell, and writes it right away. A real
//! TUI would put the cells into its own screen, diff it against the last frame, and write only
//! what changed.
//!
//! Draws on the alternate screen until Enter is pressed:
//!
//! ```text
//! cargo run -p telepixel --example stdout -- [path/to/image.png]
//! ```
use std::io::{self, Write};

use telepixel::{
    Picker, Rect, Resize,
    surface::{Cell, Surface},
};

/// Writes each cell at its position, as soon as it is set.
struct Terminal<W: Write> {
    out: W,
}

impl<W: Write> Surface for Terminal<W> {
    fn set_cell(&mut self, x: u16, y: u16, cell: Cell<'_>) {
        // Cursor positions are 1-based.
        let (column, row) = (u32::from(x) + 1, u32::from(y) + 1);
        let _ = match cell {
            Cell::Text { symbol, fg, bg } => write!(
                self.out,
                "\x1b[{row};{column}H\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m{symbol}\x1b[0m",
                fg.0[0], fg.0[1], fg.0[2], bg.0[0], bg.0[1], bg.0[2],
            ),
            Cell::Sequence { data, fg } => {
                let fg = fg.map_or(String::new(), |fg| {
                    format!("\x1b[38;2;{};{};{}m", fg.0[0], fg.0[1], fg.0[2])
                });
                write!(self.out, "\x1b[{row};{column}H{fg}{data}\x1b[0m")
            }
            // The image is drawn through another cell, and writing anything here would erase it.
            Cell::Skip => Ok(()),
        };
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "assets/Ada.png".to_string());
    let image = image::ImageReader::open(path)?.decode()?;

    // Ask the terminal what it can do, before anything reads stdin.
    let picker = Picker::from_query_stdio()?;
    let protocol = picker.new_protocol(image, (60, 20).into(), Resize::Fit(None))?;
    let size = protocol.size();

    let mut terminal = Terminal {
        out: io::stdout().lock(),
    };
    write!(terminal.out, "\x1b[?1049h\x1b[2J")?;
    protocol.render(Rect::new(2, 1, size.width, size.height), &mut terminal);
    write!(
        terminal.out,
        "\x1b[{};1H{:?}: press Enter",
        size.height + 3,
        picker.protocol_type(),
    )?;
    terminal.out.flush()?;

    io::stdin().read_line(&mut String::new())?;
    write!(terminal.out, "\x1b[?1049l")?;
    Ok(())
}
