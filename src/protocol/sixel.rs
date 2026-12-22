//! Sixel protocol implementations.
//! Uses [`icy_sixel`] to draw image pixels, if the terminal [supports] the [Sixel] protocol.
//!
//! Delivers the image on each render as [Sixel]s.
//!
//! [`icy_sixel`]: https://github.com/mkrueger/icy_sixel
//! [supports]: https://arewesixelyet.com
//! [Sixel]: https://en.wikipedia.org/wiki/Sixel
use std::fmt::Write as _;

use icy_sixel::{EncodeOptions, sixel_encode};
use image::DynamicImage;
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::{Position, Rect, Size},
};

use super::{ProtocolTrait, StatefulProtocolTrait, clear_area};
use crate::picker::ClearArea;
use crate::{
    Result, errors::Errors, picker::cap_parser::tmux_start_escape_end, protocol::UNIT_WIDTH,
};

/// The sixel data of an image, to be rendered into a single cell.
///
/// The data begins with sequences that erase the cells behind the image if it has an alpha channel,
/// see [`crate::picker::ClearArea`].
#[derive(Clone, Default)]
pub struct Sixel {
    pub data: String,
    pub size: Size,
    pub is_tmux: bool,
    /// How the cursor is put back after the image, if it is one column wide.
    pub(crate) cursor: CursorRestore,
    /// What `cursor` makes of the current image.
    pub(crate) restore: Restore,
    /// When to erase the cells behind the image.
    pub(crate) clear_mode: ClearArea,
    /// Whether the data begins with the sequences that erase the cells behind the image, which is
    /// `clear_mode` resolved for the encoded image.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) clears_area: bool,
}

impl Sixel {
    /// Erases the cells behind the image if it has an alpha channel, like
    /// [`ClearArea::Alpha`]. Use [`crate::picker::Picker`] to choose.
    ///
    /// If the image is one column wide, the cursor is saved before it and restored after it, so
    /// that it is back at the first cell in any terminal, wherever the buffer is on the screen.
    /// [`crate::picker::Picker`] may choose to move the cursor up instead, in terminals where
    /// that is known to work. That needs the image to match `size` at the terminal's font size, as
    /// [`crate::picker::Picker::new_protocol`] makes it.
    pub fn new(image: DynamicImage, size: Size, is_tmux: bool) -> Result<Self> {
        Self::with_clear_area(
            image,
            size,
            is_tmux,
            ClearArea::default(),
            CursorRestore::default(),
        )
    }

    pub(crate) fn with_clear_area(
        image: DynamicImage,
        size: Size,
        is_tmux: bool,
        clear_mode: ClearArea,
        cursor: CursorRestore,
    ) -> Result<Self> {
        let clears_area = clear_mode.needed(&image);
        let data = encode(&image, size, is_tmux, clears_area)?;
        Ok(Self {
            data,
            size,
            is_tmux,
            cursor,
            restore: cursor.restore_for(&image, size),
            clear_mode,
            clears_area,
        })
    }
}

// TODO: change E to sixel_rs::status::Error and map when calling
fn encode(img: &DynamicImage, size: Size, is_tmux: bool, clear: bool) -> Result<String> {
    let (w, h) = (img.width(), img.height());
    let img_rgba8 = img.to_rgba8();
    let bytes = img_rgba8.as_raw();
    let sixel_data = sixel_encode(bytes, w as usize, h as usize, &EncodeOptions::default())
        .map_err(|err| Errors::Sixel(format!("sixel encoding error: {err}")))?;

    Ok(wrap(&sixel_data, size, is_tmux, clear))
}

/// Wraps a sixel sequence for output: erases the `size` area behind it if `clear`, and wraps
/// everything in the tmux passthrough if `is_tmux`.
pub(crate) fn wrap(sixel_data: &str, size: Size, is_tmux: bool, clear: bool) -> String {
    let (start, escape, end) = tmux_start_escape_end(is_tmux);

    let mut data = String::new();
    if is_tmux {
        debug_assert!(
            sixel_data.starts_with('\x1b'),
            "sixel data must start with escape"
        );
        let body = &sixel_data[1..sixel_data.len() - 2];
        let mut sixel_data = String::with_capacity(sixel_data.len() + 2 * (escape.len() - 1));
        sixel_data.push_str(escape);
        sixel_data.push_str(body);
        sixel_data.push_str(escape);
        sixel_data.push('\\');
        // The clear sequence must be inside the tmux passthrough since it uses
        // doubled escapes.
        data.push_str(start);
        if clear {
            clear_area(&mut data, escape, size.width, size.height);
        }
        data.push_str(&sixel_data);
        data.push_str(end);
    } else {
        if clear {
            clear_area(&mut data, escape, size.width, size.height);
        }
        data.push_str(sixel_data);
    }

    data
}

impl ProtocolTrait for Sixel {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        if self.size.width > area.width || self.size.height > area.height {
            return;
        }
        let size = self.size;
        let render_area = Rect::new(area.x, area.y, size.width, size.height);

        render(&self.data, self.is_tmux, self.restore, render_area, buf)
    }

    fn size(&self) -> Size {
        self.size
    }
}

/// How the cursor is put back at the first cell after a sixel image that is one column wide.
///
/// ratatui's backends skip moving the cursor to a cell that directly follows the previously
/// written one, assuming that the cursor already is there. After a sixel, the terminal leaves the
/// cursor somewhere else, and where is up to the terminal. The cell to the right of the first
/// cell is only not skipped by the backend if the image is wider than one column, so that is the
/// only case where the cursor has to be put back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CursorRestore {
    /// Save the cursor before the image, and restore it after. This works in every terminal, and
    /// in buffers that are not where the cursor is, like the one of `Terminal::insert_before`.
    #[default]
    Save,
    /// The terminal leaves the cursor in the last row of the image, which ends where the image
    /// does: move up from there, relative to the cursor. Observed in xterm.
    LastRow,
    /// Like [`CursorRestore::LastRow`], but the image ends at the last pixel of its last band of
    /// 6 pixels. Observed in foot.
    LastRowBands,
}

/// What to do around a sixel image to put the cursor back, with the numbers worked out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Restore {
    #[default]
    Save,
    /// Move up this many rows, which is not needed if 0.
    Up(u16),
}

impl CursorRestore {
    /// The way that is known to work in the terminal that answers `name` to XTVERSION.
    pub(crate) fn from_xtversion(name: &str) -> Self {
        if name.starts_with("foot(") {
            Self::LastRowBands
        } else if name.starts_with("XTerm(") {
            Self::LastRow
        } else {
            Self::Save
        }
    }

    /// For an image of `pixel_height` pixels, with cells of `font_height` pixels.
    pub(crate) fn restore(self, pixel_height: u32, font_height: u16) -> Restore {
        let rows_up = |height: u32| {
            let rows = height.div_ceil(u32::from(font_height.max(1)));
            Restore::Up(u16::try_from(rows).unwrap_or(u16::MAX).saturating_sub(1))
        };
        match self {
            Self::Save => Restore::Save,
            Self::LastRow => rows_up(pixel_height),
            Self::LastRowBands => rows_up(pixel_height.div_ceil(6) * 6),
        }
    }

    /// For an image that is `size` cells big at the terminal's font size, which is the contract
    /// of the image of a [`Sixel`].
    fn restore_for(self, image: &DynamicImage, size: Size) -> Restore {
        let font_height = image.height() / u32::from(size.height.max(1));
        self.restore(
            image.height(),
            u16::try_from(font_height).unwrap_or(u16::MAX),
        )
    }
}

/// Render the sixel `data` into the first cell of `area`. The cursor is left at the first cell
/// after the image.
pub(crate) fn render(data: &str, is_tmux: bool, restore: Restore, area: Rect, buf: &mut Buffer) {
    // Only needed for an image that is one column wide, see `CursorRestore`. Under tmux, the
    // sequences that the terminal must see are passed through, since only the terminal moved the
    // cursor. The move to the right is for tmux itself, which then moves the terminal's cursor
    // too.
    let mut symbol = String::with_capacity(data.len() + 32);
    if area.width == 1 {
        let (start, escape, end) = tmux_start_escape_end(is_tmux);
        if restore == Restore::Save {
            let _ = write!(symbol, "{start}{escape}7{end}");
        }
        symbol.push_str(data);
        match restore {
            Restore::Save => {
                let _ = write!(symbol, "{start}{escape}8{end}");
            }
            Restore::Up(rows) if rows > 0 => {
                let _ = write!(symbol, "{start}{escape}[{rows}A{end}");
            }
            Restore::Up(_) => {}
        }
        symbol.push_str("\x1b[C");
    } else {
        symbol.push_str(data);
    }
    buf.cell_mut(Into::<Position>::into(area))
        .map(|cell| cell.set_symbol(&symbol).set_diff_option(UNIT_WIDTH));

    let mut skip_first = false;

    // Skip entire area
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            if !skip_first {
                skip_first = true;
                continue;
            }
            buf.cell_mut((x, y))
                .map(|cell| cell.set_diff_option(CellDiffOption::Skip));
        }
    }
}

impl StatefulProtocolTrait for Sixel {
    fn resize_encode(&mut self, img: DynamicImage, size: Size) -> Result<()> {
        let clears_area = self.clear_mode.needed(&img);
        let data = encode(&img, size, self.is_tmux, clears_area)?;
        *self = Sixel {
            data,
            size,
            clears_area,
            restore: self.cursor.restore_for(&img, size),
            ..*self
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{buffer::Buffer, layout::Rect};

    use super::{CursorRestore, Restore, render};

    #[test]
    fn test_cursor_restore_from_xtversion() {
        assert_eq!(
            CursorRestore::from_xtversion("foot(1.28.0)"),
            CursorRestore::LastRowBands
        );
        assert_eq!(
            CursorRestore::from_xtversion("XTerm(397)"),
            CursorRestore::LastRow
        );
        for name in [
            "tmux 3.5a",
            "Konsole 26.08.3",
            "mlterm(3.9.4)",
            "contour 0.8.0",
        ] {
            assert_eq!(CursorRestore::from_xtversion(name), CursorRestore::Save);
        }
    }

    /// Measured in foot (cells of 12x24 and 6x13 pixels) and xterm (10x19 and 6x13): the cursor
    /// ends in the last row of the image. xterm goes by the height of the image, and foot by the
    /// height rounded up to the 6 pixels of a band, which is only different if the cells are not
    /// a multiple of 6 pixels high. `(font_height, image_height, xterm, foot)` are the rows that
    /// the cursor moved down.
    #[test]
    fn test_restore_moves_up_to_the_first_row() {
        for (font_height, pixel_height, xterm, foot) in [
            (24, 24, 0, 0),
            (24, 48, 1, 1),
            (24, 72, 2, 2),
            (19, 19, 0, 1),
            (19, 38, 1, 2),
            (19, 57, 2, 3),
            (13, 13, 0, 1),
            (13, 26, 1, 2),
            (13, 39, 2, 3),
            (13, 52, 3, 4),
        ] {
            assert_eq!(
                CursorRestore::LastRow.restore(pixel_height, font_height),
                Restore::Up(xterm),
                "xterm, font {font_height}, image {pixel_height}"
            );
            assert_eq!(
                CursorRestore::LastRowBands.restore(pixel_height, font_height),
                Restore::Up(foot),
                "foot, font {font_height}, image {pixel_height}"
            );
        }
        assert_eq!(CursorRestore::Save.restore(48, 24), Restore::Save);
    }

    fn symbol(data: &str, is_tmux: bool, restore: Restore, width: u16) -> String {
        let area = Rect::new(2, 3, width, 2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 10));
        render(data, is_tmux, restore, area, &mut buf);
        buf[(2u16, 3u16)].symbol().to_string()
    }

    #[test]
    fn test_render_one_column_saves_and_restores_cursor() {
        assert_eq!(
            symbol("DATA", false, Restore::Save, 1),
            "\x1b7DATA\x1b8\x1b[C"
        );
        // Only the terminal must see the save and restore, but tmux moves with the right.
        assert_eq!(
            symbol("DATA", true, Restore::Save, 1),
            "\x1bPtmux;\x1b\x1b7\x1b\\DATA\x1bPtmux;\x1b\x1b8\x1b\\\x1b[C"
        );
    }

    #[test]
    fn test_render_one_column_moves_up() {
        assert_eq!(
            symbol("DATA", false, Restore::Up(2), 1),
            "DATA\x1b[2A\x1b[C"
        );
        assert_eq!(symbol("DATA", false, Restore::Up(0), 1), "DATA\x1b[C");
        assert_eq!(
            symbol("DATA", true, Restore::Up(2), 1),
            "DATA\x1bPtmux;\x1b\x1b[2A\x1b\\\x1b[C"
        );
    }

    /// ratatui moves the cursor itself after a wider image, so it is left alone.
    #[test]
    fn test_render_wider_than_one_column_does_not_touch_cursor() {
        assert_eq!(symbol("DATA", false, Restore::Save, 2), "DATA");
        assert_eq!(symbol("DATA", true, Restore::Up(1), 3), "DATA");
    }
}
