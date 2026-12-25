//! ITerm2 protocol implementation.
//!
//! Delivers the full raw png image on every render.
use image::DynamicImage;
use ratatui::{
    buffer::{Buffer, CellDiffOption},
    layout::{Rect, Size},
};
use std::{cmp::min, fmt::Write, io::Cursor};

use crate::{Result, picker::cap_parser::tmux_start_escape_end, protocol::UNIT_WIDTH};

use super::{ProtocolTrait, StatefulProtocolTrait, clear_area};
use crate::picker::ClearArea;

/// The iTerm2 image data of an image, to be rendered into a single cell.
///
/// The data begins with sequences that erase the cells behind the image if it has an alpha channel,
/// see [`crate::picker::ClearArea`].
///
/// It also puts the cursor one cell to the right of the first cell, where ratatui expects it
/// (images are sent with `doNotMoveCursor`), so it ends with `ESC [ C`. Under tmux it begins with
/// an erase of the first cell, which makes tmux draw the cells before the image and move the
/// terminal's cursor there first. Append the data to the output only with
/// [`ClearArea::Never`], which has neither.
#[derive(Clone, Default)]
pub struct Iterm2 {
    pub data: String,
    pub size: Size,
}

impl Iterm2 {
    /// Erases the cells behind the image if it has an alpha channel, like
    /// [`ClearArea::Alpha`]. Use [`crate::picker::Picker`] to choose.
    pub fn new(image: DynamicImage, size: Size, is_tmux: bool) -> Result<Self> {
        Self::with_clear_area(image, size, is_tmux, ClearArea::default())
    }

    pub(crate) fn with_clear_area(
        image: DynamicImage,
        size: Size,
        is_tmux: bool,
        clear_mode: ClearArea,
    ) -> Result<Self> {
        let png = encode(&image, size, is_tmux, clear_mode)?;
        Ok(Self { data: png, size })
    }
}

fn encode(img: &DynamicImage, size: Size, is_tmux: bool, clear_mode: ClearArea) -> Result<String> {
    let mut png: Vec<u8> = vec![];
    img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;

    let (start, escape, end) = tmux_start_escape_end(is_tmux);

    let width = size.width;
    let height = size.height;

    // `ClearArea::Never` is for appending to the output, so the cursor moves past the image.
    let moves_cursor = clear_mode == ClearArea::Never;

    let mut seq = String::new();
    if is_tmux && !moves_cursor {
        // tmux passes the image through right away, but it only draws the cells that came before
        // it, and moves the terminal's cursor to this one, when it has to write something that is
        // not a plain character. Otherwise the terminal draws the image wherever it left the
        // cursor last. Erasing the cell does that: it is under the image anyway.
        seq.push_str("\x1b[1X");
    }
    seq.push_str(start);
    if clear_mode.needed(img) {
        clear_area(&mut seq, escape, width, height);
    }

    let do_not_move_cursor = if moves_cursor {
        ""
    } else {
        ";doNotMoveCursor=1"
    };

    write!(
        seq,
        "{escape}]1337;File=inline=1;size={};width={}px;height={}px{}:",
        png.len(),
        img.width(),
        img.height(),
        do_not_move_cursor,
    )
    .unwrap();

    base64_simd::STANDARD.encode_append(&png, &mut seq);

    seq.push('\x07');
    seq.push_str(end);
    if !moves_cursor {
        // The cursor stays at the first cell with `doNotMoveCursor`, but ratatui's backends skip
        // moving it to the cell that directly follows, assuming that it is there already. That
        // cell is not skipped if the image is one column wide (or cropped to be). Relative to the
        // cursor, so it also works in a buffer that is not the screen. Under tmux this is outside
        // of the passthrough: tmux moves its own cursor, and the terminal's when it needs to.
        seq.push_str("\x1b[C");
    }
    Ok(seq)
}

impl ProtocolTrait for Iterm2 {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        render(self.size, &self.data, area, buf, false)
    }

    fn size(&self) -> Size {
        self.size
    }
}

fn render(size: Size, data: &str, area: Rect, buf: &mut Buffer, overdraw: bool) {
    let render_area = match render_area(size, area, overdraw) {
        None => {
            // If we render out of area, then the buffer will attempt to write regular text (or
            // possibly other sixels) over the image.
            //
            // Note that [StatefulProtocol] forces to ignore this early return, since it will
            // always resize itself to the area.
            return;
        }
        Some(r) => r,
    };

    if let Some(cell) = buf.cell_mut(render_area) {
        cell.set_symbol(data).set_diff_option(UNIT_WIDTH);
    }

    // Skip entire area (except first cell)
    for y in render_area.top()..render_area.bottom() {
        for x in render_area.left()..render_area.right() {
            if x == render_area.left() && y == render_area.top() {
                continue;
            }
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
    }
}

fn render_area(size: Size, area: Rect, overdraw: bool) -> Option<Rect> {
    if overdraw {
        return Some(Rect::new(
            area.x,
            area.y,
            min(size.width, area.width),
            min(size.height, area.height),
        ));
    }

    if size.width > area.width || size.height > area.height {
        return None;
    }
    Some(Rect::new(area.x, area.y, size.width, size.height))
}

/// How iTerm2 images are encoded, which does not depend on the image. [`StatefulIterm2`]
/// keeps it to encode every new image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Iterm2Options {
    /// Wrap the escape sequences for tmux passthrough.
    pub is_tmux: bool,
    /// When to erase the cells behind the image.
    pub clear_area: ClearArea,
}

/// An [`Iterm2`] that is encoded again for each new image, with the same [`Iterm2Options`].
#[derive(Clone, Default)]
pub struct StatefulIterm2 {
    iterm2: Iterm2,
    options: Iterm2Options,
}

impl StatefulIterm2 {
    pub fn new(options: Iterm2Options) -> Self {
        Self {
            iterm2: Iterm2::default(),
            options,
        }
    }
}

impl ProtocolTrait for StatefulIterm2 {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        self.iterm2.render(area, buf)
    }

    fn size(&self) -> Size {
        self.iterm2.size()
    }
}

impl StatefulProtocolTrait for StatefulIterm2 {
    fn resize_encode(&mut self, img: DynamicImage, size: Size) -> Result<()> {
        self.iterm2 =
            Iterm2::with_clear_area(img, size, self.options.is_tmux, self.options.clear_area)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use image::{DynamicImage, Rgb, RgbImage};
    use ratatui::layout::Size;

    use super::{ClearArea, Iterm2};

    fn data(is_tmux: bool, clear_area: ClearArea) -> String {
        let image = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 16, Rgb([255, 0, 0])));
        Iterm2::with_clear_area(image, Size::new(1, 1), is_tmux, clear_area)
            .unwrap()
            .data
    }

    /// The image does not move the cursor, but ratatui expects it one cell to the right.
    #[test]
    fn test_moves_the_cursor_right_after_the_image() {
        let data = data(false, ClearArea::Alpha);
        assert!(data.starts_with("\x1b]1337;File=inline=1;"), "{data:?}");
        assert!(data.contains(";doNotMoveCursor=1:"), "{data:?}");
        assert!(data.ends_with("\x07\x1b[C"), "{data:?}");
    }

    /// tmux passes the image through before it draws the cells that came before it, and without
    /// moving the terminal's cursor to the cell. Erasing the cell, outside of the passthrough,
    /// makes it do both. The cursor moves right outside of it too, for tmux itself.
    #[test]
    fn test_tmux_erases_the_cell_before_the_passthrough() {
        let data = data(true, ClearArea::Alpha);
        assert!(
            data.starts_with("\x1b[1X\x1bPtmux;\x1b\x1b]1337;File=inline=1;"),
            "{data:?}"
        );
        assert!(data.ends_with("\x07\x1b\\\x1b[C"), "{data:?}");
    }

    /// The cursor moves past the image like for a sixel, for appending to the output.
    #[test]
    fn test_never_clear_leaves_the_cursor_to_the_terminal() {
        for is_tmux in [false, true] {
            let data = data(is_tmux, ClearArea::Never);
            assert!(!data.contains("doNotMoveCursor"), "{data:?}");
            assert!(!data.contains("[C") && !data.contains("[1X"), "{data:?}");
        }
    }
}
