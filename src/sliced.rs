//! Sliced image widget and protocol wrapper.
use crate::{
    FontSize, Resize,
    errors::Errors,
    picker::{Picker, ProtocolType},
    protocol::{Protocol, ProtocolTrait, halfblocks::Halfblocks, kitty::Kitty, sixel::Sixel},
    sliced::sixel_slice::SlicedSixel,
};
use image::DynamicImage;
use ratatui::{
    layout::{Rect, Size},
    widgets::Widget,
};

/// An image "sliced" into rows for partially displaying, for example in vertical scrolling.
///
/// Uses a specialized [`SlicedProtocol`] with specialized operations based on the protocol.
///
/// This can only be cut off at the top and bottom. See [`crate::grid::GridImage`] for an image that
/// can be cut off at any side, which is slower and uses more memory (except with Kitty).
pub struct SlicedImage<'a> {
    sliced_protocol: &'a SlicedProtocol,
    position: SignedPosition,
}

impl<'a> SlicedImage<'a> {
    /// Create a sliced image that will render with the given size at the given position.
    ///
    /// The position is relative to the `area` parameter of [`SlicedImage::render`], which is
    /// either a direct argument or stems from `frame.render_widget(w, area)`.
    ///
    /// Example that renders an image as if starting at 3 lines *above* the terminal viewport:
    ///
    /// ```rust
    /// # use ratatui_image::picker::Picker;
    /// # use ratatui::layout::Size;
    /// # use ratatui_image::sliced::{SignedPosition, SlicedProtocol, SlicedImage};
    /// # let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
    /// # let picker = Picker::halfblocks();
    /// let dyn_img = image::ImageReader::open("./assets/NixOS.png")?.decode()?;
    ///
    /// // This example would render the image at its actual pixel size.
    /// let sliced = SlicedProtocol::new(&picker, dyn_img, None)?;
    ///
    /// terminal.draw(|f| {
    ///     let position = SignedPosition::from((0, -3));
    ///     f.render_widget(SlicedImage::new(&sliced, position), f.area());
    /// });
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The same works for e.g. ending N lines below viewport, or within any other inner area of
    /// the TUI.
    pub fn new(sliced_protocol: &'a SlicedProtocol, position: SignedPosition) -> SlicedImage<'a> {
        SlicedImage {
            sliced_protocol,
            position,
        }
    }

    fn skip_and_drop(size: Size, position: SignedPosition, area: Rect) -> Option<(usize, usize)> {
        if area.height == 0 || area.width == 0 {
            return None;
        }
        let top = position.y;
        let bottom = position.y + size.height as i16;
        let area_top = 0;
        let area_bottom = area.height as i16;

        if top >= area_bottom || bottom <= area_top {
            return None;
        }

        let skip = (area_top - top).max(0) as usize;
        let drop = (bottom - area_bottom).max(0) as usize;

        Some((skip, drop))
    }
}

impl Widget for SlicedImage<'_> {
    fn render(self, area: Rect, buf: &mut ratatui::prelude::Buffer)
    where
        Self: Sized,
    {
        let size = self.sliced_protocol.size();
        let Some((skip_line_count, drop_line_count)) =
            Self::skip_and_drop(size, self.position, area)
        else {
            return;
        };

        let x = self.position.x.max(0) as u16;
        let y = self.position.y.max(0) as u16;
        let image_area = Rect::new(
            area.x + x.min(area.width),
            area.y + y.min(area.height),
            (x.saturating_add(size.width))
                .min(area.width)
                .saturating_sub(x),
            size.height
                .saturating_sub((skip_line_count + drop_line_count) as u16),
        );

        self.sliced_protocol
            .render_cropped(image_area, buf, skip_line_count, drop_line_count);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SignedPosition {
    pub x: i16,
    pub y: i16,
}

impl From<(i16, i16)> for SignedPosition {
    fn from((x, y): (i16, i16)) -> Self {
        Self { x, y }
    }
}

/// The sliced image for [`SlicedImage`].
///
/// Contains the sliced data specialized for the protocol.
pub enum SlicedProtocol {
    /// Generic, simply a list of image slices (or rows).
    /// Not suitable for Sixel, as the foot terminal has some striding glitch. In practice, this is
    /// only used for [`crate::protocol::iterm2::Iterm2`].
    Sliced(Vec<Protocol>),
    /// Takes full advantage of the unicode-placeholder mechanism.
    Kitty(Kitty),
    /// Strips sixel "bands" at render time to display only relevant parts, since the sixel format
    /// already is row based. Not pixel accurate, but good enough. Stores font-height to match
    /// against sixel "bands" height.
    ///
    /// TODO: deconstruct at encode-time instead of render-time.
    Sixel(SlicedSixel),
    /// Renders the full image (with chafa if available) for best ASCII art results, then just
    /// renders the relevant rows.
    Halfblocks(Halfblocks),
}

impl SlicedProtocol {
    /// Slice a [`Sixel`] that is already encoded, without encoding the image again.
    ///
    /// The `sixel` must have been made for the same `picker`, for example with
    /// [`Picker::new_protocol`] or [`Sixel::new`] with the picker's `is_tmux`: the picker tells
    /// the font size, whether the data is wrapped for tmux, and where the terminal leaves the
    /// cursor after an image.
    pub fn from_sixel(picker: &Picker, sixel: Sixel) -> SlicedProtocol {
        SlicedProtocol::Sixel(SlicedSixel::from_sixel(
            sixel,
            picker.font_size().height,
            picker.sixel_options(),
        ))
    }

    /// Create a `SlicedProtocol` for the target [`ratatui::layout::Size`].
    ///
    /// If `size` is omitted, it will be calculated based on `dyn_img`'s image-pixel-size and
    /// `picker.font_size()`.
    pub fn new(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Option<Size>,
    ) -> Result<SlicedProtocol, Errors> {
        let size = size.unwrap_or_else(|| Resize::natural_size(&dyn_img, picker.font_size()));
        SlicedProtocol::new_with_resize(picker, dyn_img, size, Resize::Fit(None))
    }

    /// Create a `SlicedProtocol` for the target [`ratatui::layout::Size`] with the given
    /// [`Resize`] option.
    pub fn new_with_resize(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<SlicedProtocol, Errors> {
        match picker.protocol_type() {
            ProtocolType::Kitty => {
                let Protocol::Kitty(kitty) = picker.new_protocol(dyn_img, size, resize)? else {
                    unreachable!("ProtocolType::Kitty must produce Protocol::Kitty");
                };
                Ok(SlicedProtocol::Kitty(kitty))
            }
            ProtocolType::Sixel => {
                let Protocol::Sixel(sixel) = picker.new_protocol(dyn_img, size, resize)? else {
                    unreachable!("ProtocolType::Sixel must produce Protocol::Sixel");
                };
                Ok(SlicedProtocol::from_sixel(picker, sixel))
            }
            ProtocolType::Halfblocks => {
                let Protocol::Halfblocks(halfblocks) =
                    picker.new_protocol(dyn_img, size, resize)?
                else {
                    unreachable!("ProtocolType::Halfblocks must produce Protocol::Halfblocks");
                };
                Ok(SlicedProtocol::Halfblocks(halfblocks))
            }
            _ => {
                let (slices, image_size) = slice_rows(dyn_img, picker.font_size(), size);
                let row_count = slices.len() as u16;
                let mut row_size = image_size;
                row_size.height /= row_count;
                let rows = slices
                    .into_iter()
                    .map(|row| picker.new_protocol_raw(row, row_size))
                    .collect::<Result<Vec<Protocol>, Errors>>()?;

                Ok(SlicedProtocol::Sliced(rows))
            }
        }
    }

    /// Render what is left of the image after cutting off the given number of rows at the top and
    /// bottom, into `image_area`, which has that size already.
    pub(crate) fn render_cropped(
        &self,
        image_area: Rect,
        buf: &mut ratatui::prelude::Buffer,
        skip_line_count: usize,
        drop_line_count: usize,
    ) {
        match self {
            SlicedProtocol::Kitty(kitty) => {
                kitty.render_with_skip(image_area, buf, skip_line_count, 0);
            }
            SlicedProtocol::Sliced(slices) => {
                let height = usize::from(image_area.height);
                let mut image_area = image_area;
                image_area.height = 1;
                for slice in slices.iter().skip(skip_line_count).take(height) {
                    slice.render(image_area, buf);
                    image_area.y += 1;
                }
            }
            SlicedProtocol::Sixel(sliced_sixel) => {
                let sliced = sliced_sixel.borrow_dependent();
                sliced.render(image_area, buf, skip_line_count, drop_line_count);
            }
            SlicedProtocol::Halfblocks(halfblocks) => {
                halfblocks.render_with_skip(
                    image_area,
                    buf,
                    skip_line_count,
                    drop_line_count,
                    0,
                    0,
                );
            }
        }
    }

    pub fn size(&self) -> Size {
        match self {
            SlicedProtocol::Sliced(protos) => Size::new(
                protos.first().map(|p| p.size().width).unwrap_or_default(),
                protos.len() as u16,
            ),
            SlicedProtocol::Halfblocks(hb) => hb.size(),
            SlicedProtocol::Kitty(kitty) => kitty.size(),
            SlicedProtocol::Sixel(sixel_slice) => sixel_slice.borrow_owner().size(),
        }
    }
}

/// Simply slices the DynamicImage into rows.
///
/// Could work for any protocol, but:
/// * Kitty would transmit multiple times.
/// * Halfblocks would not render as good with chafa.
/// * Sixel glitches in foot, would otherwise be okay.
///
/// So this only is used for Iterm2.
fn slice_rows(image: DynamicImage, font_size: FontSize, size: Size) -> (Vec<DynamicImage>, Size) {
    let image = image.resize(
        u32::from(size.width) * u32::from(font_size.width),
        u32::from(size.height) * u32::from(font_size.height),
        image::imageops::FilterType::Nearest,
    );

    let height = image.height();
    let width = image.width();

    let row_count = (height as f64 / font_size.height as f64).ceil() as u16;
    let mut rows = Vec::new();

    let font_height = font_size.height as u32;
    for i in 0..row_count {
        let y = i as u32 * font_height;
        let row_height = font_height.min(height - y);
        let cropped = image.crop_imm(0, y, width, row_height);
        rows.push(cropped);
    }

    let col_count = (width as f64 / font_size.width as f64).ceil() as u16;
    (rows, Size::new(col_count, row_count))
}

/// Sixel "slicing" functions
///
/// Generated with an LLM, seems to work, it's just an implementation detail.
/// Sixel data consists of some start and end data, and in between are "bands" of sixels, which are
/// six pixel columns of data. Therefore it's easy to remove some sixel bands anywhere in the
/// image, for vertical clipping.
mod sixel_slice {
    use ratatui::layout::Size;
    use self_cell::self_cell;

    use crate::{
        picker::cap_parser::tmux_start_escape_end,
        protocol::{
            clear_area,
            sixel::{self, Sixel, SixelOptions},
        },
    };

    self_cell!(
        pub struct SlicedSixel {
            owner: Sixel,
            #[covariant]
            dependent: SlicedSixelData,
        }
    );

    pub struct SlicedSixelData<'a> {
        size: Size,
        font_height: u16,
        options: SixelOptions,
        clears_area: bool,
        dcs_prefix: &'a str,
        decgra_prefix: Option<&'a str>,
        color_defs: &'a str,
        bands: Vec<&'a str>,
    }
    impl<'a> SlicedSixelData<'a> {
        pub fn render(
            &self,
            area: ratatui::prelude::Rect,
            buf: &mut ratatui::prelude::Buffer,
            skip_line_count: usize,
            drop_line_count: usize,
        ) {
            if self.size.width > area.width {
                return;
            }

            let data = self.to_sequence(skip_line_count, drop_line_count, area.width, area.height);
            if area.width == 1 {
                let height = self.painted_height(skip_line_count, drop_line_count);
                let symbol = self.options.restore_cursor(&data, height, self.font_height);
                sixel::render(&symbol, area, buf);
            } else {
                sixel::render(&data, area, buf);
            }
        }

        /// The height in pixels where the drawing ends, which is declared in the raster
        /// attributes. It is not a whole band if the sliced image has the last, partly filled band
        /// of the image, like the height that the encoder declares for the whole image.
        fn painted_height(&self, skip_line_count: usize, drop_line_count: usize) -> u32 {
            let skip_bands = (skip_line_count * self.font_height as usize).div_ceil(6) as u32;
            let bands = self.bands(skip_line_count, drop_line_count).len() as u32;
            let image_height = u32::from(self.size.height) * u32::from(self.font_height);
            ((skip_bands + bands) * 6).min(image_height) - skip_bands * 6
        }

        fn bands(&self, skip_line_count: usize, drop_line_count: usize) -> Vec<&str> {
            let skip_bands = (skip_line_count * self.font_height as usize).div_ceil(6);

            let bands: Vec<&str> = self.bands.to_vec();
            let end_bands = if drop_line_count == 0 {
                // The image's last band may be only partly filled.
                bands.len()
            } else {
                (self.size.height.saturating_sub(drop_line_count as u16)) as usize
                    * self.font_height as usize
                    / 6
            };
            let take_bands = end_bands.saturating_sub(skip_bands);

            let sliced_bands: Vec<&str> = bands
                .iter()
                .skip(skip_bands)
                .take(take_bands)
                .copied()
                .collect();

            let trimmed = &sliced_bands[..sliced_bands
                .iter()
                .rposition(|s| !s.is_empty())
                .map(|i| i + 1)
                .unwrap_or(0)];

            trimmed.into()
        }

        pub fn to_sequence(
            &self,
            skip_line_count: usize,
            drop_line_count: usize,
            width: u16,
            height: u16,
        ) -> String {
            let (start, escape, end) = tmux_start_escape_end(self.options.is_tmux);

            let mut data = String::from(start);
            if self.clears_area {
                clear_area(&mut data, escape, width, height);
            }
            data.push_str(self.dcs_prefix);

            let sliced_bands = self.bands(skip_line_count, drop_line_count);

            if let Some(prefix) = self.decgra_prefix {
                let pv = self.painted_height(skip_line_count, drop_line_count);
                data.push_str(prefix);
                data.push_str(&pv.to_string());
            }
            data.push_str(self.color_defs);

            data.push_str(&sliced_bands.join("-"));
            data.push_str(escape);
            data.push('\\');
            data.push_str(end);

            data
        }
    }

    impl SlicedSixel {
        /// `options` are the ones that `sixel` was made with, except that `clear_area` is not used,
        /// since the data tells whether it erases.
        pub fn from_sixel(sixel: Sixel, font_height: u16, options: SixelOptions) -> SlicedSixel {
            // TODO: return a Result, and revisit visibility.
            SlicedSixel::new(sixel, |s| {
                let size = s.size;
                // Under tmux the sixel DCS follows the `Ptmux;` wrapper and has a doubled ESC.
                let (dcs_start, dcs_introducer_size) = if options.is_tmux {
                    (s.data.find("\u{1b}\u{1b}P"), 3)
                } else {
                    (s.data.find("\u{1b}P"), 2)
                };
                debug_assert!(dcs_start.is_some());
                let dcs_start = dcs_start.unwrap_or(0);
                let clears_area = sixel::erases_area(&s.data[..dcs_start]);

                let data = &s.data[dcs_start..];
                let header_end = find_sixel_header_end(data, dcs_introducer_size);
                let (header, body) = data.split_at(header_end);
                let (dcs_prefix, decgra_prefix, color_defs) = parse_decgra(header);
                // The bands end where the terminator begins, which has the only escape.
                let bands_end = body.find('\u{1b}').unwrap_or(body.len());
                let mut bands: Vec<&str> = body[..bands_end].split('-').collect();
                if bands.last().is_some_and(|band| band.is_empty()) {
                    bands.pop();
                }
                SlicedSixelData {
                    size,
                    font_height,
                    options,
                    clears_area,
                    dcs_prefix,
                    decgra_prefix,
                    color_defs,
                    bands,
                }
            })
        }
    }

    /// Splits a sixel header (from DCS intro through colour definitions) into three parts:
    /// - `dcs_prefix`: everything up to but not including the DECGRA `"`
    /// - `decgra_prefix`: the DECGRA up to but not including the Pv field, e.g. `"1;1;100;`
    /// - `color_defs`: everything after the Pv digits (the palette entries)
    ///
    /// Returns `(header, None, "")` when no DECGRA is present.
    fn parse_decgra(header: &str) -> (&str, Option<&str>, &str) {
        let Some(quote_pos) = header.find('"') else {
            return (header, None, "");
        };

        // Count three semicolons inside the DECGRA to locate where Pv begins.
        let after_quote = &header[quote_pos + 1..];
        let mut semicolons = 0usize;
        let mut pv_offset = None;
        for (i, c) in after_quote.char_indices() {
            if c == ';' {
                semicolons += 1;
                if semicolons == 3 {
                    pv_offset = Some(i + 1);
                    break;
                }
            }
        }

        let Some(pv_offset) = pv_offset else {
            return (header, None, "");
        };

        let pv_start = quote_pos + 1 + pv_offset;
        let pv_len = header[pv_start..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(header.len() - pv_start);
        let pv_end = pv_start + pv_len;

        (
            &header[..quote_pos],
            Some(&header[quote_pos..pv_start]),
            &header[pv_end..],
        )
    }

    fn find_sixel_header_end(data: &str, dcs_introducer_index: usize) -> usize {
        let bytes = data.as_bytes();
        // Step 1: find the <esc>P has already been solved by caller, also accounted for tmux.
        let mut i = dcs_introducer_index;

        // Step 2: skip past `q`
        while i < bytes.len() && bytes[i] != b'q' {
            i += 1;
        }
        if i < bytes.len() {
            i += 1;
        }

        // Step 3: skip raster attrs and color *definitions* only
        while i < bytes.len() {
            match bytes[i] {
                b'"' => {
                    // raster attribute line, skip to next `#` or sixel data char
                    i += 1;
                    while i < bytes.len()
                        && bytes[i] != b'#'
                        && bytes[i] != b'-'
                        && !(63..=126).contains(&bytes[i])
                    {
                        i += 1;
                    }
                }
                b'-' => break,
                b'#' => {
                    // peek ahead: is this `#digits;` (color def) or `#digits` followed by data?
                    let start = i;
                    i += 1;
                    // skip digits
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b';' {
                        // it's a color definition — skip the rest of it
                        while i < bytes.len()
                            && bytes[i] != b'#'
                            && bytes[i] != b'-'
                            && !(63..=126).contains(&bytes[i])
                        {
                            i += 1;
                        }
                    } else {
                        // it's a color selector in band data — rewind to the `#`, we're done
                        i = start;
                        break;
                    }
                }
                63..=126 => break, // sixel data character
                _ => i += 1,
            }
        }

        i
    }

    #[cfg(test)]
    mod tests {
        use ratatui::layout::Size;

        use crate::{
            FontSize, Resize,
            picker::{Picker, ProtocolType},
            protocol::{
                Protocol,
                sixel::{Sixel, SixelOptions},
            },
            sliced::{SlicedProtocol, sixel_slice::SlicedSixel},
        };

        #[test]
        fn test_sixel_slice_bands() {
            // With and without a `-` before `<esc>\`.
            for end in ["-", ""] {
                let data = format!("\x1b[6X\x1bPq\"1;1;8;16#0band1-band2-band3{end}\x1b\\");
                let sixel = Sixel {
                    data,
                    size: Size::default(),
                };
                let sliced = SlicedSixel::from_sixel(sixel, 6, SixelOptions::default());
                let sliced = sliced.borrow_dependent();
                // band1 should be skipped, band2 should be present
                assert_eq!(sliced.bands, vec!["#0band1", "band2", "band3"]);
            }
        }

        #[test]
        fn test_idempotence() {
            let images = [
                "./assets/Screenshot.png",
                "./assets/NixOS.png",
                "./assets/Ada.png",
            ];
            let size = Size::new(10, 10);
            let font_size = FontSize::new(8, 16);
            let sliced_sixels = images.map(|p| {
                let dyn_img = image::ImageReader::open(p).unwrap().decode().unwrap();
                let dyn_img = Resize::Fit(None).resize(&dyn_img, font_size, size, None);
                let sixel = Sixel::new(dyn_img, size, false).unwrap();
                (
                    p,
                    SlicedSixel::from_sixel(sixel, font_size.height, SixelOptions::default()),
                )
            });
            for (path, sliced_sixel) in sliced_sixels {
                let mut source = sliced_sixel.borrow_owner().data.as_str();
                source = source.strip_suffix("\x1b\\").unwrap();
                source = source.trim_end_matches('-');
                let source = format!("{source}\x1b\\");

                let sliced_sixel_data = sliced_sixel.borrow_dependent();
                let sliced = sliced_sixel_data.to_sequence(0, 0, size.height, size.width);
                // The encoder gives the exact pixel height in the raster attributes, while
                // slicing always gives whole bands. Terminals draw the same either way.
                let normalize = |sequence: &str| {
                    // Remove the digits of Pv, after the third `;` of the raster attributes.
                    let Some(quote) = sequence.find('"') else {
                        return sequence.to_owned();
                    };
                    let rest = &sequence[quote..];
                    let pv_start = rest
                        .match_indices(';')
                        .nth(2)
                        .map_or(rest.len(), |(i, _)| i + 1);
                    let pv_len = rest[pv_start..]
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len() - pv_start);
                    format!(
                        "{}{}{}",
                        &sequence[..quote],
                        &rest[..pv_start],
                        &rest[pv_start + pv_len..]
                    )
                };
                let (sliced, source) = (normalize(&sliced), normalize(&source));
                if sliced != source {
                    let mut surrounding = String::new();
                    for (i, char) in source.chars().enumerate() {
                        if surrounding.len() > 20 {
                            surrounding = surrounding.split_off(19);
                        }
                        surrounding.push(char);

                        let Some(sliced_char) = sliced.chars().nth(i) else {
                            panic!("sliced is shorter after {i}");
                        };
                        assert_eq!(
                            char,
                            sliced_char,
                            "{path} index #{i} (surrounding: \"{}\")",
                            surrounding.replace('\x1b', "<esc>")
                        );
                    }
                    panic!("should have found the first different char");
                }
            }
        }

        #[test]
        fn test_tmux_escapes_doubled() {
            let image = image::ImageReader::open("./assets/Ada.png")
                .unwrap()
                .decode()
                .unwrap();
            let size = Size::new(10, 10);
            let font_size = FontSize::new(8, 16);
            let image = Resize::Fit(None).resize(&image, font_size, size, None);
            let sixel = Sixel::new(image, size, true).unwrap();
            let sliced = SlicedSixel::from_sixel(
                sixel,
                font_size.height,
                SixelOptions {
                    is_tmux: true,
                    ..SixelOptions::default()
                },
            );
            let seq = sliced
                .borrow_dependent()
                .to_sequence(0, 0, size.width, size.height);

            let inner = seq
                .strip_prefix("\x1bPtmux;")
                .and_then(|s| s.strip_suffix("\x1b\\"))
                .expect("wrapped in a single tmux passthrough");
            assert!(!inner.contains("Ptmux;"));
            // Every ESC inside the passthrough must be doubled, including the sixel terminator.
            assert!(inner.ends_with("\x1b\x1b\\"));
            assert_eq!(inner.replace("\x1b\x1b", "").matches('\x1b').count(), 0);
        }

        #[test]
        fn test_erase_only_if_transparent() {
            let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                160,
                200,
                image::Rgba([255, 0, 0, 0]),
            ));
            let sequence = |background: Option<(u8, u8, u8)>| {
                let mut picker = Picker::halfblocks();
                picker.set_protocol_type(ProtocolType::Sixel);
                picker.set_background_color(background);
                let SlicedProtocol::Sixel(proto) =
                    SlicedProtocol::new(&picker, transparent.clone(), None).unwrap()
                else {
                    panic!("expected SlicedProtocol::Sixel");
                };
                proto.borrow_dependent().to_sequence(0, 0, 8, 10)
            };
            assert!(sequence(None).starts_with("\x1b[8X"));
            assert!(sequence(Some((1, 2, 3))).starts_with("\x1bP"));
        }

        /// A sixel that is one column wide has the cursor sequences in its data, which the sliced
        /// sixel leaves out, and puts around its own sequence when it is rendered.
        #[test]
        fn test_one_column_sixel_is_sliced_without_its_cursor_sequences() {
            // Whether the erase sequences are there depends on the image having an alpha channel.
            let rgba = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                8,
                32,
                image::Rgba([255, 0, 0, 0]),
            ));
            let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                8,
                32,
                image::Rgb([255, 0, 0]),
            ));
            for is_tmux in [false, true] {
                for (image, erases) in [(&rgba, true), (&rgb, false)] {
                    let mut picker = Picker::halfblocks();
                    picker.set_protocol_type(ProtocolType::Sixel);
                    picker.is_tmux = is_tmux;
                    let SlicedProtocol::Sixel(proto) =
                        SlicedProtocol::new(&picker, image.clone(), None).unwrap()
                    else {
                        panic!("expected SlicedProtocol::Sixel");
                    };
                    let seq = proto.borrow_dependent().to_sequence(0, 0, 1, 2);
                    let case = format!("tmux {is_tmux}, erases {erases}: {seq:?}");
                    assert_eq!(seq.contains('X'), erases, "{case}");
                    assert!(!seq.contains("\x1b7") && !seq.contains("\x1b8"), "{case}");
                    assert!(!seq.contains("\x1b[C"), "{case}");
                }
            }
        }

        /// An encoded sixel is sliced the same as the one that `SlicedProtocol::new` makes.
        #[test]
        fn test_sliced_protocol_from_sixel_is_the_same_as_new() {
            let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                16,
                48,
                image::Rgb([255, 0, 0]),
            ));
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(ProtocolType::Sixel);
            let size = Size::new(2, 3);
            let font_size = picker.font_size();
            let image = Resize::Fit(None).resize(&image, font_size, size, None);
            let Protocol::Sixel(sixel) = picker.new_protocol_raw(image.clone(), size).unwrap()
            else {
                panic!("expected Protocol::Sixel");
            };
            let from_sixel = SlicedProtocol::from_sixel(&picker, sixel);
            let from_new = SlicedProtocol::new(&picker, image, Some(size)).unwrap();
            let (SlicedProtocol::Sixel(a), SlicedProtocol::Sixel(b)) = (from_sixel, from_new)
            else {
                panic!("expected SlicedProtocol::Sixel");
            };
            for (skip, drop) in [(0, 0), (1, 0), (0, 1)] {
                assert_eq!(
                    a.borrow_dependent().to_sequence(skip, drop, 2, 3),
                    b.borrow_dependent().to_sequence(skip, drop, 2, 3)
                );
            }
        }

        #[test]
        fn test_erase_only_if_transparent_in_tmux() {
            let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                160,
                200,
                image::Rgba([255, 0, 0, 0]),
            ));
            let sequence = |background: Option<(u8, u8, u8)>| {
                let mut picker = Picker::halfblocks();
                picker.set_protocol_type(ProtocolType::Sixel);
                picker.set_background_color(background);
                picker.is_tmux = true;
                let SlicedProtocol::Sixel(proto) =
                    SlicedProtocol::new(&picker, transparent.clone(), None).unwrap()
                else {
                    panic!("expected SlicedProtocol::Sixel");
                };
                proto.borrow_dependent().to_sequence(0, 0, 8, 10)
            };
            assert!(sequence(None).starts_with("\x1bPtmux;\x1b\x1b[8X"));
            assert!(sequence(Some((1, 2, 3))).starts_with("\x1bPtmux;\x1b\x1bP"));
        }

        #[test]
        fn test_iterm2_rows_erase_only_if_transparent() {
            let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                16,
                32,
                image::Rgba([255, 0, 0, 0]),
            ));
            let rows = |background: Option<(u8, u8, u8)>| {
                let mut picker = Picker::halfblocks();
                picker.set_protocol_type(ProtocolType::Iterm2);
                picker.set_background_color(background);
                let SlicedProtocol::Sliced(rows) =
                    SlicedProtocol::new(&picker, transparent.clone(), None).unwrap()
                else {
                    panic!("expected SlicedProtocol::Sliced");
                };
                rows.into_iter()
                    .map(|row| match row {
                        Protocol::ITerm2(iterm2) => iterm2.data,
                        _ => panic!("expected Protocol::ITerm2"),
                    })
                    .collect::<Vec<_>>()
            };
            assert!(rows(None).iter().all(|data| data.starts_with("\x1b[2X")));
            assert!(
                rows(Some((1, 2, 3)))
                    .iter()
                    .all(|data| data.starts_with("\x1b]1337"))
            );
        }

        #[test]
        fn test_bands_from_image() {
            let image = image::ImageReader::open("./assets/Ada.png")
                .unwrap()
                .decode()
                .unwrap();

            assert_eq!(225, image.height());

            // Picker::halfblocks() font-height is hardcoded to 20.
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(ProtocolType::Sixel);

            let SlicedProtocol::Sixel(proto) = SlicedProtocol::new(&picker, image, None).unwrap()
            else {
                panic!("expected SlicedProtocol::Sixel");
            };
            let sixel = proto.borrow_owner();

            assert_eq!(12, sixel.size.height);

            let sliced = proto.borrow_dependent();

            // ceil(225 / 6) = 38, full image, no matter what font-size
            assert_eq!(38, sliced.bands(0, 0).len());

            // one row is 20px, 20/6 = 3 bands
            assert_eq!(3, sliced.bands(0, 11).len());

            // Skipping lines does not move the bottom edge down.
            // Rows 1..2 are pixels 20..40: bands ceil(20/6) = 4 up to floor(40/6) = 6.
            assert_eq!(sliced.bands(0, 0)[4..6], sliced.bands(1, 10)[..]);
            // Rows 5..12 are pixels 100..240: bands ceil(100/6) = 17 to the end at 38.
            assert_eq!(sliced.bands(0, 0)[17..], sliced.bands(5, 0)[..]);
            // Nothing left between skip and drop.
            assert!(sliced.bands(6, 6).is_empty());
        }

        #[test]
        fn test_partial_last_band_is_kept() {
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(ProtocolType::Sixel);
            let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(20, 40));

            let SlicedProtocol::Sixel(proto) = SlicedProtocol::new(&picker, image, None).unwrap()
            else {
                panic!("expected SlicedProtocol::Sixel");
            };
            let sliced = proto.borrow_dependent();

            // 2 rows of 20px: ceil(40 / 6) = 7 bands.
            assert_eq!(7, sliced.bands(0, 0).len());
            // Skipping the first row still ends at the last band.
            assert_eq!(sliced.bands(0, 0)[4..], sliced.bands(1, 0)[..]);
            // A dropped row still rounds down to whole bands above it.
            assert_eq!(3, sliced.bands(0, 1).len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_skip_and_drop() {
        struct TCase {
            y: i16,
            size: u16,                    // height
            area: u16,                    // height
            want: Option<(usize, usize)>, // (skip, drop)
        }
        for TCase {
            y,
            size,
            area,
            want,
        } in [
            TCase {
                y: -1,
                size: 12,
                area: 10,
                want: Some((1, 1)),
            },
            TCase {
                y: 0,
                size: 10,
                area: 10,
                want: Some((0, 0)),
            },
            TCase {
                y: 0,
                size: 5,
                area: 10,
                want: Some((0, 0)),
            },
            TCase {
                y: 2,
                size: 5,
                area: 10,
                want: Some((0, 0)),
            },
            TCase {
                y: -1,
                size: 10,
                area: 10,
                want: Some((1, 0)),
            },
            TCase {
                y: -5,
                size: 10,
                area: 10,
                want: Some((5, 0)),
            },
            TCase {
                y: 0,
                size: 20,
                area: 10,
                want: Some((0, 10)),
            },
            TCase {
                y: 5,
                size: 10,
                area: 10,
                want: Some((0, 5)),
            },
            TCase {
                y: 9,
                size: 1,
                area: 10,
                want: Some((0, 0)),
            },
            TCase {
                y: -2,
                size: 14,
                area: 10,
                want: Some((2, 2)),
            },
            TCase {
                y: -10,
                size: 10,
                area: 10,
                want: None,
            },
            TCase {
                y: 10,
                size: 10,
                area: 10,
                want: None,
            },
            TCase {
                y: 11,
                size: 10,
                area: 10,
                want: None,
            },
            TCase {
                y: 0,
                size: 1,
                area: 10,
                want: Some((0, 0)),
            },
            TCase {
                y: -1,
                size: 1,
                area: 10,
                want: None,
            },
            TCase {
                y: 10,
                size: 1,
                area: 10,
                want: None,
            },
        ] {
            assert_eq!(
                want,
                SlicedImage::skip_and_drop(
                    (100, size).into(),
                    (0, y).into(),
                    Rect::new(0, 0, 100, area),
                ),
                "position.y:{y}, size.y:{size}, area.height:{area}",
            );
        }
    }

    #[test]
    fn test_slice_rows_basic() {
        use image::RgbaImage;

        // Create a 4x4 image (4 pixels wide, 4 pixels tall)
        let mut img = RgbaImage::new(4, 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                img.put_pixel(x, y, image::Rgba([(x * 64) as u8, (y * 64) as u8, 0, 255]));
            }
        }
        let dyn_img = DynamicImage::ImageRgba8(img);

        let font_size = FontSize::new(1, 1); // 1x1 font means 1 row per pixel row
        let size = Size::new(4, 4);

        let (rows, image_size) = slice_rows(dyn_img, font_size, size);

        assert_eq!(rows.len(), 4); // 4 rows
        assert_eq!(image_size, Size::new(4, 4));
        assert_eq!(rows[0].height(), 1);
        assert_eq!(rows[1].height(), 1);
        assert_eq!(rows[2].height(), 1);
        assert_eq!(rows[3].height(), 1);
    }

    #[test]
    fn test_slice_rows_font_height() {
        use image::RgbaImage;

        // Create a 4x8 image
        let mut img = RgbaImage::new(4, 8);
        for y in 0..8u32 {
            for x in 0..4u32 {
                img.put_pixel(x, y, image::Rgba([(x * 64) as u8, (y * 64) as u8, 0, 255]));
            }
        }
        let dyn_img = DynamicImage::ImageRgba8(img);

        let font_size = FontSize::new(1, 2); // font is 2 pixels tall
        let size = Size::new(4, 4); // 4 rows

        let (rows, image_size) = slice_rows(dyn_img, font_size, size);

        assert_eq!(rows.len(), 4); // 4 rows
        assert_eq!(image_size, Size::new(4, 4));
        // Each row should be 2 pixels tall (font height)
        for row in &rows {
            assert_eq!(row.height(), 2);
        }
    }

    #[test]
    fn render_past_the_right_edge_does_not_overflow() {
        // Regression test for #266: with the image's x offset past the
        // area's right edge and vertical overlap intact, the width
        // computation in `SlicedImage::render` subtracted with overflow.
        let mut img = image::RgbaImage::new(4, 8);
        for y in 0..8u32 {
            for x in 0..4u32 {
                img.put_pixel(x, y, image::Rgba([(x * 64) as u8, (y * 64) as u8, 0, 255]));
            }
        }
        let dyn_img = DynamicImage::ImageRgba8(img);
        let halfblocks =
            crate::protocol::halfblocks::Halfblocks::new(dyn_img, Size::new(4, 4)).unwrap();
        let protocol = SlicedProtocol::Halfblocks(halfblocks);
        let area = ratatui::layout::Rect::new(0, 0, 10, 5);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        let sliced = SlicedImage {
            sliced_protocol: &protocol,
            position: SignedPosition { x: 50, y: 0 },
        };
        <SlicedImage as ratatui::widgets::Widget>::render(sliced, area, &mut buf);
    }
}
