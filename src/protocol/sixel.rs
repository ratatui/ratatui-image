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
}

impl Sixel {
    /// Erases the cells behind the image if it has an alpha channel, like
    /// [`ClearArea::Alpha`]. Use [`crate::picker::Picker`] to choose.
    pub fn new(image: DynamicImage, size: Size, is_tmux: bool) -> Result<Self> {
        Self::with_clear_area(image, size, is_tmux, ClearArea::default())
    }

    pub(crate) fn with_clear_area(
        image: DynamicImage,
        size: Size,
        is_tmux: bool,
        clear_area: ClearArea,
    ) -> Result<Self> {
        let clears_area = clear_area.needed(&image);
        let data = encode(&image, size, is_tmux, clears_area)?;
        Ok(Self { data, size })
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
        let render_area = Rect::new(area.x, area.y, self.size.width, self.size.height);

        render(&self.data, render_area, buf)
    }

    fn size(&self) -> Size {
        self.size
    }
}

pub(crate) fn render(data: &str, area: Rect, buf: &mut Buffer) {
    // ratatui's backends skip moving the cursor to a cell that directly follows the previously
    // written one, assuming the cursor already is there. But a terminal leaves the cursor
    // somewhere else after a sixel, and the cell to the right of the first cell is not skipped
    // when the image is only one column wide (or cropped to be), so that cell would be written at
    // the wrong position and its old content would not be replaced. Therefore, put the cursor
    // where ratatui expects it to be after the first cell.
    let mut symbol = String::with_capacity(data.len() + 16);
    symbol.push_str(data);
    let _ = write!(symbol, "\x1b[{};{}H", area.y + 1, area.x + 2);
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

/// How sixel images are encoded, which does not depend on the image. [`StatefulSixel`]
/// keeps it to encode every new image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SixelOptions {
    /// Wrap the escape sequences for tmux passthrough.
    pub is_tmux: bool,
    /// When to erase the cells behind the image.
    pub clear_area: ClearArea,
}

/// A [`Sixel`] that is encoded again for each new image, with the same [`SixelOptions`].
#[derive(Clone, Default)]
pub struct StatefulSixel {
    sixel: Sixel,
    options: SixelOptions,
}

impl StatefulSixel {
    pub fn new(options: SixelOptions) -> Self {
        Self {
            sixel: Sixel::default(),
            options,
        }
    }
}

impl ProtocolTrait for StatefulSixel {
    fn render(&self, area: Rect, buf: &mut Buffer) {
        self.sixel.render(area, buf)
    }

    fn size(&self) -> Size {
        self.sixel.size()
    }
}

impl StatefulProtocolTrait for StatefulSixel {
    fn resize_encode(&mut self, img: DynamicImage, size: Size) -> Result<()> {
        self.sixel =
            Sixel::with_clear_area(img, size, self.options.is_tmux, self.options.clear_area)?;
        Ok(())
    }
}
