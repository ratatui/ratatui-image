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
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

/// The sixel data of an image, to be rendered into a single cell.
///
/// The data begins with sequences that erase the cells behind the image if it has an alpha channel,
/// see [`crate::picker::ClearArea`]. If the image is one column wide, it also puts the cursor back
/// at the first cell, see [`SixelOptions::cursor`].
#[derive(Clone, Default)]
pub struct Sixel {
    pub data: String,
    pub size: Size,
}

impl Sixel {
    /// Erases the cells behind the image if it has an alpha channel, like
    /// [`ClearArea::Alpha`]. Use [`crate::picker::Picker`] to choose.
    ///
    /// If the image is one column wide, the cursor is saved before it and restored after it, like
    /// [`CursorAfterSixel::Unknown`]. This never moves the cursor relative to where the image ends,
    /// which the faster [`CursorAfterSixel::LastRow`] and [`CursorAfterSixel::LastBandRow`] do:
    /// those need the terminal's font size, so use [`crate::picker::Picker::new_protocol`] for them.
    /// If the image scrolls the screen, the cursor is put back in the wrong row.
    pub fn new(image: DynamicImage, size: Size, is_tmux: bool) -> Result<Self> {
        Self::with_options(
            image,
            size,
            SixelOptions {
                is_tmux,
                ..SixelOptions::default()
            },
        )
    }

    /// The image must be as big as its `size` in cells at the terminal's font size, as
    /// [`crate::picker::Picker::new_protocol`] makes it. That is how big a cell is, which is
    /// needed for [`SixelOptions::cursor`].
    pub(crate) fn with_options(
        image: DynamicImage,
        size: Size,
        options: SixelOptions,
    ) -> Result<Self> {
        let clears_area = options.clear_area.needed(&image);
        let mut data = encode(&image, size, options.is_tmux, clears_area)?;
        if size.width == 1 {
            let rows = u32::from(size.height.max(1));
            debug_assert!(
                options.cursor == CursorAfterSixel::Unknown || image.height() % rows == 0,
                "the image is not as high as its cells"
            );
            let font_height = image.height() / rows;
            data = options.restore_cursor(
                &data,
                image.height(),
                u16::try_from(font_height).unwrap_or(u16::MAX),
            );
        }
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

/// Render the sixel `data` into the first cell of `area`, and skip the others.
pub(crate) fn render(data: &str, area: Rect, buf: &mut Buffer) {
    buf.cell_mut(Into::<Position>::into(area))
        .map(|cell| cell.set_symbol(data).set_diff_option(UNIT_WIDTH));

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

/// Where a terminal leaves the cursor after drawing a sixel image.
///
/// This is only needed for images that are one column wide: ratatui's backends skip moving the
/// cursor to a cell that directly follows the previous one, assuming that the cursor already is
/// there. After a sixel the terminal has left it somewhere else, and where is up to the terminal.
/// For a wider image the next cell is not the one right of the first, so ratatui moves the cursor
/// itself.
///
/// Part of [`SixelOptions`]. The [`crate::picker::Picker`] knows from the terminal's XTVERSION.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(Deserialize, Serialize),
    serde(rename_all = "lowercase")
)]
#[non_exhaustive]
pub enum CursorAfterSixel {
    /// Not known, or it varies: save the cursor before the image, and restore it after.
    ///
    /// This works in every terminal and in buffers that are not where the cursor is, like the one
    /// of `Terminal::insert_before`. But if the image scrolls the screen, the saved row is not the
    /// first row of the image any more.
    #[default]
    Unknown,
    /// In the last row of the image, which ends where the image does, in the column where it
    /// started: move up from there, relative to the cursor. This is also right if the image
    /// scrolled the screen. Observed in xterm.
    LastRow,
    /// Like [`CursorAfterSixel::LastRow`], but the image ends at the last pixel of its last band
    /// of 6 pixels. Observed in foot.
    LastBandRow,
}

/// How sixel images are encoded and rendered, which does not depend on the image.
/// [`StatefulSixel`] keeps it to encode every new image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SixelOptions {
    /// Wrap the escape sequences for tmux passthrough.
    pub is_tmux: bool,
    /// When to erase the cells behind the image.
    pub clear_area: ClearArea,
    /// Where the terminal leaves the cursor after an image, to put it back for images that are
    /// one column wide.
    ///
    /// Anything but [`CursorAfterSixel::Unknown`] needs an image to be as big as its cells at the
    /// terminal's font size, to know how many rows the image covers.
    pub cursor: CursorAfterSixel,
    /// Never draw below the cells of the image: leave out the pixels of the last band of 6 that
    /// would not fit in them. The terminal then draws what the image is, and not up to 5 pixels
    /// more, into a row that is not the image's.
    ///
    /// Zellij needs this: it counts the row of the extra pixels as part of the image, and erases it
    /// when it draws the cells around the image, which leaves holes in what is drawn next to it,
    /// and scrolls the screen when the image is at the bottom of it.
    pub whole_bands: bool,
}

impl SixelOptions {
    /// The image as it must be for [`SixelOptions::whole_bands`]: as high as the bands of 6 pixels
    /// that fit in it. Any other image is returned as it is.
    pub(crate) fn fit_bands(&self, image: DynamicImage) -> DynamicImage {
        if self.whole_bands && image.height() > 6 && image.height() % 6 != 0 {
            image.crop_imm(0, 0, image.width(), image.height() / 6 * 6)
        } else {
            image
        }
    }

    /// The `data` of a sixel image with what puts the cursor back at the first cell. The image is
    /// `pixel_height` pixels high, in cells of `font_height` pixels.
    ///
    /// Only for an image that is one column wide, see [`CursorAfterSixel`]: for a wider one the
    /// data is left alone.
    ///
    /// Under tmux, the sequences that the terminal must see are passed through, since only the
    /// terminal moved the cursor. The move to the right is for tmux itself, which then moves the
    /// terminal's cursor too.
    pub(crate) fn restore_cursor(&self, data: &str, pixel_height: u32, font_height: u16) -> String {
        let rows_of = |height: u32| {
            let rows = height.div_ceil(u32::from(font_height.max(1)));
            u16::try_from(rows).unwrap_or(u16::MAX)
        };
        let rows_up = match self.cursor {
            CursorAfterSixel::Unknown => None,
            CursorAfterSixel::LastRow => Some(rows_of(pixel_height).saturating_sub(1)),
            CursorAfterSixel::LastBandRow => {
                Some(rows_of(pixel_height.div_ceil(6) * 6).saturating_sub(1))
            }
        };

        let (start, escape, end) = tmux_start_escape_end(self.is_tmux);
        let mut symbol = String::with_capacity(data.len() + 32);
        match rows_up {
            None => {
                let _ = write!(symbol, "{start}{escape}7{end}");
                symbol.push_str(data);
                let _ = write!(symbol, "{start}{escape}8{end}");
            }
            Some(rows) => {
                symbol.push_str(data);
                if rows > 0 {
                    let _ = write!(symbol, "{start}{escape}[{rows}A{end}");
                }
            }
        }
        symbol.push_str("\x1b[C");
        symbol
    }
}

/// Whether `prefix`, what is in the data of a [`Sixel`] before its DCS, erases the area behind
/// the image, see [`clear_area`]: it is the only thing in there that has an ECH, `X`.
pub(crate) fn erases_area(prefix: &str) -> bool {
    prefix.contains('X')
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
        let img = self.options.fit_bands(img);
        self.sixel = Sixel::with_options(img, size, self.options)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Size;

    use super::{CursorAfterSixel, Sixel, SixelOptions, erases_area, wrap};
    use image::{DynamicImage, Rgba, RgbaImage};

    fn raster_height(sixel: &Sixel) -> u32 {
        let attrs = sixel.data.split('\"').nth(1).expect("raster attributes");
        attrs
            .split(';')
            .nth(3)
            .unwrap()
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    #[test]
    fn test_fit_bands_leaves_out_the_partial_last_band() {
        let image =
            || DynamicImage::ImageRgba8(RgbaImage::from_pixel(10, 28, Rgba([9, 99, 199, 255])));
        let whole = SixelOptions {
            whole_bands: true,
            ..SixelOptions::default()
        };
        assert_eq!(whole.fit_bands(image()).height(), 24);
        assert_eq!(SixelOptions::default().fit_bands(image()).height(), 28);
        let sixel = Sixel::with_options(whole.fit_bands(image()), Size::new(1, 1), whole).unwrap();
        assert_eq!(raster_height(&sixel), 24);
    }

    fn restored(cursor: CursorAfterSixel, is_tmux: bool, height: u32, ch: u16) -> String {
        SixelOptions {
            is_tmux,
            cursor,
            ..SixelOptions::default()
        }
        .restore_cursor("DATA", height, ch)
    }

    #[test]
    fn test_unknown_saves_and_restores_cursor() {
        let restored = |is_tmux| restored(CursorAfterSixel::Unknown, is_tmux, 48, 24);
        assert_eq!(restored(false), "\x1b7DATA\x1b8\x1b[C");
        // Only the terminal must see the save and restore, but tmux moves with the right.
        assert_eq!(
            restored(true),
            "\x1bPtmux;\x1b\x1b7\x1b\\DATA\x1bPtmux;\x1b\x1b8\x1b\\\x1b[C"
        );
    }

    /// Measured in foot (cells of 12x24 and 6x13 pixels) and xterm (10x19 and 6x13): the cursor
    /// ends in the last row of the image. xterm goes by the height of the image, and foot by the
    /// height rounded up to the 6 pixels of a band, which is only different if the cells are not
    /// a multiple of 6 pixels high. `(font_height, image_height, xterm, foot)` are the rows that
    /// the cursor moved down.
    #[test]
    fn test_last_row_moves_up_to_the_first_row() {
        let up = |rows: u16| match rows {
            0 => "DATA\x1b[C".to_string(),
            rows => format!("DATA\x1b[{rows}A\x1b[C"),
        };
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
                restored(CursorAfterSixel::LastRow, false, pixel_height, font_height),
                up(xterm),
                "xterm, font {font_height}, image {pixel_height}"
            );
            assert_eq!(
                restored(
                    CursorAfterSixel::LastBandRow,
                    false,
                    pixel_height,
                    font_height
                ),
                up(foot),
                "foot, font {font_height}, image {pixel_height}"
            );
        }
        assert_eq!(
            restored(CursorAfterSixel::LastRow, true, 48, 24),
            "DATA\x1bPtmux;\x1b\x1b[1A\x1b\\\x1b[C"
        );
    }

    /// ratatui moves the cursor itself after a wider image, so it is left alone.
    #[test]
    fn test_sixel_of_one_column_has_the_cursor_sequences_and_a_wider_one_does_not() {
        let image = |width| {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                width * 8,
                32,
                image::Rgb([255, 0, 0]),
            ))
        };
        let sixel = |width| {
            Sixel::with_options(
                image(u32::from(width)),
                Size::new(width, 2),
                SixelOptions::default(),
            )
            .unwrap()
            .data
        };
        let narrow = sixel(1);
        assert!(narrow.starts_with("\x1b7\x1bP"), "{narrow:?}");
        assert!(narrow.ends_with("\x1b\\\x1b8\x1b[C"), "{narrow:?}");
        let wide = sixel(2);
        assert!(wide.starts_with("\x1bP"), "{wide:?}");
        assert!(wide.ends_with("\x1b\\"), "{wide:?}");
    }

    /// `erases_area` tells what `wrap` did, with and without tmux.
    #[test]
    fn test_erases_area_is_what_wrap_does() {
        let sixel = "\x1bPq#0;2;100;0;0#0!8~-\x1b\\";
        for is_tmux in [false, true] {
            for clear in [false, true] {
                let data = wrap(sixel, Size::new(2, 2), is_tmux, clear);
                let dcs = data
                    .find(if is_tmux { "\x1b\x1bP" } else { "\x1bP" })
                    .unwrap();
                assert_eq!(erases_area(&data[..dcs]), clear, "tmux {is_tmux}: {data:?}");
            }
        }
    }
}
