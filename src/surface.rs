use std::num::NonZeroU16;

use ratatui::{
    buffer::{Buffer, CellDiffOption},
    style::Color,
};
use telepixel::surface::{Cell, Surface};

/// What a cell that holds a control sequence is: one column wide, however long the sequence is.
const UNIT_WIDTH: CellDiffOption = CellDiffOption::ForcedWidth(NonZeroU16::new(1).unwrap());

/// A [`telepixel::surface::Surface`] that sets the cells of a ratatui [`Buffer`].
///
/// The widgets of this crate use it to render the protocols. It is also what to use to render a
/// telepixel protocol from your own widget:
///
/// ```rust
/// # use ratatui::{buffer::Buffer, layout::Rect};
/// # use ratatui_image::{BufferSurface, protocol::Protocol};
/// fn render_protocol(protocol: &Protocol, area: Rect, buf: &mut Buffer) {
///     let area = telepixel::Rect::new(area.x, area.y, area.width, area.height);
///     protocol.inner().render(area, &mut BufferSurface::new(buf));
/// }
/// ```
pub struct BufferSurface<'a> {
    buf: &'a mut Buffer,
}

impl<'a> BufferSurface<'a> {
    pub fn new(buf: &'a mut Buffer) -> Self {
        Self { buf }
    }
}

impl Surface for BufferSurface<'_> {
    fn set_cell(&mut self, x: u16, y: u16, cell: Cell<'_>) {
        let Some(buffer_cell) = self.buf.cell_mut((x, y)) else {
            return;
        };
        match cell {
            Cell::Text { symbol, fg, bg } => {
                buffer_cell
                    .set_fg(Color::Rgb(fg.0[0], fg.0[1], fg.0[2]))
                    .set_bg(Color::Rgb(bg.0[0], bg.0[1], bg.0[2]))
                    .set_char(symbol);
            }
            Cell::Sequence { data, fg } => {
                buffer_cell.set_symbol(data).set_diff_option(UNIT_WIDTH);
                if let Some(fg) = fg {
                    buffer_cell.set_fg(Color::Rgb(fg.0[0], fg.0[1], fg.0[2]));
                }
            }
            Cell::Skip => {
                buffer_cell.set_diff_option(CellDiffOption::Skip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::Rgb;
    use ratatui::{buffer::Buffer, layout::Rect, style::Color};
    use telepixel::surface::{Cell, Surface};

    use super::{BufferSurface, CellDiffOption, UNIT_WIDTH};

    fn buffer() -> Buffer {
        Buffer::empty(Rect::new(0, 0, 3, 1))
    }

    #[test]
    fn text_sets_the_character_and_both_colors() {
        let mut buf = buffer();
        BufferSurface::new(&mut buf).set_cell(
            1,
            0,
            Cell::Text {
                symbol: '▀',
                fg: Rgb([1, 2, 3]),
                bg: Rgb([4, 5, 6]),
            },
        );
        assert_eq!(buf[(1u16, 0u16)].symbol(), "▀");
        assert_eq!(buf[(1u16, 0u16)].fg, Color::Rgb(1, 2, 3));
        assert_eq!(buf[(1u16, 0u16)].bg, Color::Rgb(4, 5, 6));
    }

    /// The sequence must not count as columns of text, or ratatui would skip the cells after it.
    #[test]
    fn a_sequence_is_one_column_wide_and_may_carry_a_color() {
        let mut buf = buffer();
        let mut surface = BufferSurface::new(&mut buf);
        surface.set_cell(
            0,
            0,
            Cell::Sequence {
                data: "\x1b[1Xlong sequence",
                fg: None,
            },
        );
        surface.set_cell(
            1,
            0,
            Cell::Sequence {
                data: "placeholder",
                fg: Some(Rgb([7, 8, 9])),
            },
        );
        assert_eq!(buf[(0u16, 0u16)].symbol(), "\x1b[1Xlong sequence");
        assert_eq!(buf[(0u16, 0u16)].diff_option, UNIT_WIDTH);
        assert_eq!(buf[(0u16, 0u16)].fg, Color::Reset);
        assert_eq!(buf[(1u16, 0u16)].fg, Color::Rgb(7, 8, 9));
        assert_eq!(buf[(1u16, 0u16)].diff_option, UNIT_WIDTH);
    }

    #[test]
    fn skip_is_never_written_and_keeps_the_symbol() {
        let mut buf = buffer();
        buf[(2u16, 0u16)].set_symbol("x");
        BufferSurface::new(&mut buf).set_cell(2, 0, Cell::Skip);
        assert_eq!(buf[(2u16, 0u16)].diff_option, CellDiffOption::Skip);
        assert_eq!(buf[(2u16, 0u16)].symbol(), "x");
    }

    #[test]
    fn cells_outside_of_the_buffer_are_ignored() {
        let mut buf = buffer();
        let empty = buf.clone();
        let mut surface = BufferSurface::new(&mut buf);
        surface.set_cell(3, 0, Cell::Skip);
        surface.set_cell(0, 1, Cell::Skip);
        surface.set_cell(u16::MAX, u16::MAX, Cell::Skip);
        assert_eq!(buf, empty);
    }
}
