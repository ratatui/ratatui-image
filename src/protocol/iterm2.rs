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
    let mut seq = String::from(start);
    if clear_mode.needed(img) {
        clear_area(&mut seq, escape, width, height);
    }

    // `ClearArea::Never` is for appending to the output, so the cursor moves past the image.
    let do_not_move_cursor = if clear_mode == ClearArea::Never {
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

    write!(seq, "\x07{end}").unwrap();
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
