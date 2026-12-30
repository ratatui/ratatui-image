//! An image that can be cut off at any side.
use crate::sliced::SlicedProtocol;
use crate::{
    Rect, Resize, SignedPosition, Size,
    errors::Errors,
    grid::{
        iterm2_grid::GridIterm2,
        sixel_grid::{Crop, GridSixel},
    },
    picker::{Picker, ProtocolType},
    protocol::{Protocol, ProtocolTrait, halfblocks::Halfblocks, kitty::Kitty},
    surface::Surface,
};
use image::DynamicImage;

/// Options for [`GridProtocol::new_with_options`].
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct GridOptions {
    /// Also keep a [`SlicedProtocol`], and use that while the image is not cut off at the left or
    /// right, which is faster for Sixel and iTerm2.
    ///
    /// Both are built when the protocol is created and kept, so this takes more memory (and time
    /// to create), in exchange for no slowdown while the image is only cut off at the top and
    /// bottom. Has no effect with Kitty and Halfblocks, which are not slower in a grid.
    pub sliced_when_uncropped: bool,
}

impl GridOptions {
    /// The default options, which are all off.
    pub fn new() -> Self {
        Self::default()
    }

    /// See [`GridOptions::sliced_when_uncropped`].
    pub fn sliced_when_uncropped(mut self, sliced_when_uncropped: bool) -> Self {
        self.sliced_when_uncropped = sliced_when_uncropped;
        self
    }
}

/// An image that can be cut off at any side, for partially displaying it, for example in vertical
/// or horizontal scrolling.
///
/// Contains the data specialized for the protocol:
/// * Kitty and Halfblocks crop cells of the already encoded image.
/// * Sixel is quantized once, and the visible region is encoded at render-time (the latest one is
///   cached).
/// * iTerm2 is split into one image per cell, each encoded when first visible.
///
/// **This is slower and uses more memory than [`SlicedProtocol`]**, except with Kitty.
/// Use that instead if the image only is cut off at the top and bottom, or create this with
/// [`GridOptions::sliced_when_uncropped`] to keep both, which uses even more memory but is as fast
/// as [`SlicedProtocol`] while the image is not cut off at the left or right.
pub enum GridProtocol {
    /// A grid of one image per cell, which are encoded on first use, so only the visible cells of
    /// a large image ever are. Cells are looked up by index, and drawn at any offset.
    Iterm2(GridIterm2),
    /// Takes full advantage of the unicode-placeholder mechanism.
    Kitty(Kitty),
    /// Quantizes once, then encodes only the visible part, pixel-accurate in both dimensions, at
    /// render time. The latest encoding is cached.
    Sixel(GridSixel),
    /// Renders the full image (with chafa if available) for best ASCII art results, then just
    /// renders the relevant rows.
    Halfblocks(Halfblocks),
}

impl GridProtocol {
    /// Create a `GridProtocol` for the target [`Size`].
    ///
    /// If `size` is omitted, it will be calculated based on `dyn_img`'s image-pixel-size and
    /// `picker.font_size()`.
    pub fn new(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Option<Size>,
    ) -> Result<GridProtocol, Errors> {
        let size = size.unwrap_or_else(|| Resize::natural_size(&dyn_img, picker.font_size()));
        GridProtocol::new_with_resize(picker, dyn_img, size, Resize::Fit(None))
    }

    /// Create a `GridProtocol` for the target [`Size`] with the given
    /// [`Resize`] option.
    pub fn new_with_resize(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<GridProtocol, Errors> {
        GridProtocol::build(picker, dyn_img, size, resize, GridOptions::default())
    }

    /// Like [`GridProtocol::new`], with the given [`GridOptions`].
    pub fn new_with_options(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Option<Size>,
        options: GridOptions,
    ) -> Result<GridProtocol, Errors> {
        let size = size.unwrap_or_else(|| Resize::natural_size(&dyn_img, picker.font_size()));
        GridProtocol::build(picker, dyn_img, size, Resize::Fit(None), options)
    }

    fn build(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Size,
        resize: Resize,
        options: GridOptions,
    ) -> Result<GridProtocol, Errors> {
        let needs_sliced = options.sliced_when_uncropped
            && matches!(
                picker.protocol_type(),
                ProtocolType::Sixel | ProtocolType::Iterm2
            );
        let sliced = if needs_sliced {
            Some(SlicedProtocol::new_with_resize(
                picker,
                dyn_img.clone(),
                size,
                resize.clone(),
            )?)
        } else {
            None
        };
        match picker.protocol_type() {
            ProtocolType::Kitty => {
                let Protocol::Kitty(kitty) = picker.new_protocol(dyn_img, size, resize)? else {
                    unreachable!("ProtocolType::Kitty must produce Protocol::Kitty");
                };
                Ok(GridProtocol::Kitty(kitty))
            }
            ProtocolType::Sixel => {
                let (image, area) = picker.resize_to_area(dyn_img, size, resize);
                let image = picker.composite(image);
                let mut grid =
                    GridSixel::new(&image, area, picker.font_size(), picker.sixel_options())?;
                if let Some(sliced) = sliced {
                    grid = grid.with_sliced(sliced);
                }
                Ok(GridProtocol::Sixel(grid))
            }
            ProtocolType::Halfblocks => {
                let Protocol::Halfblocks(halfblocks) =
                    picker.new_protocol(dyn_img, size, resize)?
                else {
                    unreachable!("ProtocolType::Halfblocks must produce Protocol::Halfblocks");
                };
                Ok(GridProtocol::Halfblocks(halfblocks))
            }
            ProtocolType::Iterm2 => {
                let (image, area) = picker.resize_to_area(dyn_img, size, resize);
                let image = picker.composite(image);
                let mut grid = GridIterm2::new(
                    image,
                    area,
                    picker.font_size(),
                    picker.is_tmux,
                    picker.clear_mode(),
                );
                if let Some(sliced) = sliced {
                    grid = grid.with_sliced(sliced);
                }
                Ok(GridProtocol::Iterm2(grid))
            }
        }
    }

    /// Render the image into `area`, with its top left corner at `position`, relative to the top
    /// left corner of `area`.
    ///
    /// Whatever is outside of the area is cut off at any side. An image that starts above or left
    /// of the area (a negative `y` or `x`) is rendered as if scrolled.
    ///
    /// Example that renders an image as if starting at 3 lines *above* the area:
    ///
    /// ```rust
    /// use telepixel::{Picker, Rect, SignedPosition, grid::GridProtocol, surface::CellGrid};
    ///
    /// # let picker = Picker::halfblocks();
    /// let dyn_img = image::DynamicImage::new_rgb8(400, 300);
    ///
    /// // This example would render the image at its actual pixel size.
    /// let grid = GridProtocol::new(&picker, dyn_img, None)?;
    ///
    /// let area = Rect::new(0, 0, 80, 24);
    /// let mut surface = CellGrid::new(area);
    /// grid.render(area, SignedPosition::from((0, -3)), &mut surface);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The same works for e.g. ending N lines below the area, or within any other inner area.
    pub fn render(&self, area: Rect, position: SignedPosition, surface: &mut dyn Surface) {
        let size = self.size();
        let (Some((skip_line_count, drop_line_count)), Some((skip_col_count, drop_col_count))) = (
            Self::clip(position.y, size.height, area.height),
            Self::clip(position.x, size.width, area.width),
        ) else {
            return;
        };

        let x = position.x.max(0) as u16;
        let y = position.y.max(0) as u16;
        let image_area = Rect::new(
            area.x + x,
            area.y + y,
            size.width
                .saturating_sub((skip_col_count + drop_col_count) as u16),
            size.height
                .saturating_sub((skip_line_count + drop_line_count) as u16),
        );

        let cut_off_at_sides = skip_col_count + drop_col_count > 0;
        let crop = Crop {
            skip_rows: skip_line_count,
            drop_rows: drop_line_count,
            skip_cols: skip_col_count,
            drop_cols: drop_col_count,
        };

        match self {
            GridProtocol::Kitty(kitty) => {
                kitty.render_with_skip(image_area, surface, skip_line_count, skip_col_count);
            }
            GridProtocol::Iterm2(grid_iterm2) => match grid_iterm2.sliced() {
                Some(sliced) if !cut_off_at_sides => {
                    sliced.render_cropped(image_area, surface, skip_line_count, drop_line_count);
                }
                _ => grid_iterm2.render(image_area, surface, crop),
            },
            GridProtocol::Sixel(grid_sixel) => match grid_sixel.sliced() {
                Some(sliced) if !cut_off_at_sides => {
                    sliced.render_cropped(image_area, surface, skip_line_count, drop_line_count);
                }
                _ => grid_sixel.render(image_area, surface, crop),
            },
            GridProtocol::Halfblocks(halfblocks) => {
                halfblocks.render_with_skip(
                    image_area,
                    surface,
                    skip_line_count,
                    drop_line_count,
                    skip_col_count,
                    drop_col_count,
                );
            }
        }
    }

    /// How many cells to skip at the start and drop at the end of one axis, if any are visible.
    ///
    /// `position` is the (possibly negative) offset of the image start relative to the area start.
    fn clip(position: i16, size: u16, extent: u16) -> Option<(usize, usize)> {
        if extent == 0 {
            return None;
        }
        // Wider than i16, so that extreme positions can not overflow.
        let start = i32::from(position);
        let end = start + i32::from(size);
        let area_end = i32::from(extent);

        if start >= area_end || end <= 0 {
            return None;
        }

        let skip = (-start).max(0) as usize;
        let drop = (end - area_end).max(0) as usize;

        Some((skip, drop))
    }

    pub fn size(&self) -> Size {
        match self {
            GridProtocol::Iterm2(iterm2_grid) => iterm2_grid.size(),
            GridProtocol::Halfblocks(hb) => hb.size(),
            GridProtocol::Kitty(kitty) => kitty.size(),
            GridProtocol::Sixel(sixel_grid) => sixel_grid.size(),
        }
    }
}

/// iTerm2 slicing.
///
/// iTerm2 images can only be drawn whole, so to show any part of one, the image is cut into a grid
/// with one image per cell. The cells are kept in a flat list indexed by `row * columns + column`,
/// each encoded when it is first drawn. Moving the image only changes which cells are drawn where.
mod iterm2_grid {
    use std::sync::OnceLock;

    use image::DynamicImage;

    use super::sixel_grid::Crop;
    use crate::{
        FontSize, Rect, Size,
        picker::ClearArea,
        protocol::iterm2::Iterm2,
        sliced::SlicedProtocol,
        surface::{Cell, Surface},
    };

    pub struct GridIterm2 {
        image: DynamicImage,
        font_size: FontSize,
        /// Size of the whole image, in cells.
        size: Size,
        is_tmux: bool,
        clear_mode: ClearArea,
        /// The encoded cell images, `None` if encoding one failed.
        cells: Vec<OnceLock<Option<String>>>,
        sliced: Option<Box<SlicedProtocol>>,
    }

    impl GridIterm2 {
        pub fn new(
            image: DynamicImage,
            size: Size,
            font_size: FontSize,
            is_tmux: bool,
            clear_mode: ClearArea,
        ) -> GridIterm2 {
            let cells = (0..usize::from(size.width) * usize::from(size.height))
                .map(|_| OnceLock::new())
                .collect();
            GridIterm2 {
                image,
                font_size,
                size,
                is_tmux,
                clear_mode,
                cells,
                sliced: None,
            }
        }

        pub fn with_sliced(mut self, sliced: SlicedProtocol) -> GridIterm2 {
            self.sliced = Some(Box::new(sliced));
            self
        }

        pub fn sliced(&self) -> Option<&SlicedProtocol> {
            self.sliced.as_deref()
        }

        pub fn size(&self) -> Size {
            self.size
        }

        /// The sequence that draws the image at `column`, `row` of the grid, if it has anything to
        /// draw. The image is cut off at the edges of the whole image, so the cells at the right
        /// and bottom edges can be smaller than the font size.
        fn cell(&self, column: usize, row: usize) -> Option<&str> {
            let index = row * usize::from(self.size.width) + column;
            self.cells
                .get(index)?
                .get_or_init(|| {
                    let (fw, fh) = (
                        u32::from(self.font_size.width),
                        u32::from(self.font_size.height),
                    );
                    let (x, y) = (column as u32 * fw, row as u32 * fh);
                    if x >= self.image.width() || y >= self.image.height() {
                        return None;
                    }
                    let width = fw.min(self.image.width() - x);
                    let height = fh.min(self.image.height() - y);
                    let cell = self.image.crop_imm(x, y, width, height);
                    Iterm2::with_clear_area(cell, Size::new(1, 1), self.is_tmux, self.clear_mode)
                        .ok()
                        .map(|iterm2| iterm2.data)
                })
                .as_deref()
        }

        pub fn render(&self, area: Rect, surface: &mut dyn Surface, crop: Crop) {
            let columns = usize::from(self.size.width);
            let rows = usize::from(self.size.height);
            for row in crop.skip_rows..rows.saturating_sub(crop.drop_rows) {
                for column in crop.skip_cols..columns.saturating_sub(crop.drop_cols) {
                    let x = area.x + (column - crop.skip_cols) as u16;
                    let y = area.y + (row - crop.skip_rows) as u16;
                    let Some(data) = self.cell(column, row) else {
                        continue;
                    };
                    surface.set_cell(x, y, Cell::Sequence { data, fg: None });
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use crate::{
            FontSize, Rect, SignedPosition, Size,
            grid::{GridProtocol, sixel_grid::Crop},
            picker::{Picker, ProtocolType},
            surface::CellGrid,
        };

        fn iterm2_picker() -> Picker {
            Picker::new(FontSize::new(10, 20), ProtocolType::Iterm2)
        }

        #[test]
        fn test_cells_are_encoded_only_when_drawn() {
            let picker = iterm2_picker();
            let image = image::DynamicImage::new_rgb8(100, 100);
            let GridProtocol::Iterm2(sliced) = GridProtocol::new(&picker, image, None).unwrap()
            else {
                panic!("expected GridProtocol::Iterm2");
            };
            let size = sliced.size();
            assert!(sliced.cells.iter().all(|cell| cell.get().is_none()));

            let area = Rect::new(0, 0, size.width, size.height);
            let mut buf = CellGrid::new(area);
            let crop = Crop {
                skip_rows: 1,
                drop_rows: 0,
                skip_cols: 2,
                drop_cols: 1,
            };
            sliced.render(
                Rect::new(0, 0, size.width - 3, size.height - 1),
                &mut buf,
                crop,
            );

            let columns = usize::from(size.width);
            for (index, cell) in sliced.cells.iter().enumerate() {
                let (column, row) = (index % columns, index / columns);
                let visible = row >= 1 && (2..columns - 1).contains(&column);
                assert_eq!(cell.get().is_some(), visible, "cell {column},{row}");
            }
        }

        #[test]
        fn test_cells_are_drawn_at_the_cropped_offset() {
            let picker = iterm2_picker();
            let image = image::DynamicImage::new_rgb8(100, 100);
            let grid = GridProtocol::new(&picker, image, None).unwrap();
            let size = grid.size();
            let draw = |x: i16| {
                let area = Rect::new(0, 0, size.width, size.height);
                let mut buf = CellGrid::new(area);
                grid.render(area, SignedPosition::from((x, 0)), &mut buf);
                buf
            };
            let whole = draw(0);
            let cut = draw(-2);
            for y in 0..size.height {
                // The cursor sequence differs with the position, the image data does not.
                let image_data = |buf: &CellGrid, x: u16| {
                    let symbol = buf.get(x, y).unwrap().symbol();
                    symbol.split("\x1b[").next().unwrap().to_owned()
                };
                for x in 0..size.width - 2 {
                    assert_eq!(image_data(&cut, x), image_data(&whole, x + 2), "{x},{y}");
                }
                // The two columns that moved out of the area are not drawn.
                for x in size.width - 2..size.width {
                    assert!(cut.get(x, y).unwrap().symbol().trim().is_empty(), "{x},{y}");
                }
            }
        }

        #[test]
        fn test_cells_erase_only_if_transparent() {
            let transparent = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                16,
                32,
                image::Rgba([255, 0, 0, 0]),
            ));
            let first_cell = |background: Option<(u8, u8, u8)>| {
                let mut picker = iterm2_picker();
                picker.set_background_color(background);
                let sliced = GridProtocol::new(&picker, transparent.clone(), None).unwrap();
                let size = sliced.size();
                let area = Rect::new(0, 0, size.width, size.height);
                let mut buf = CellGrid::new(area);
                sliced.render(area, SignedPosition::from((0, 0)), &mut buf);
                buf.get(0, 0).unwrap().symbol()
            };
            assert!(first_cell(None).starts_with("\x1b[1X"));
            assert!(!first_cell(Some((1, 2, 3))).contains("\x1b[1X"));
            let _ = Size::new(0, 0);
        }
    }
}

/// Sixel slicing.
///
/// The image is quantized once. Whatever part is visible is then encoded from the palette indices
/// at render time, in both dimensions, down to the pixel, without quantizing again. The most recent
/// encoding is kept, so an image that does not move is not encoded again.
mod sixel_grid {
    use std::sync::Mutex;

    use icy_sixel::{BackgroundMode, EncodeOptions, IndexedImage, PixelAspectRatio};
    use image::DynamicImage;

    use crate::{
        FontSize, Rect, Size,
        errors::Errors,
        protocol::sixel::{self, SixelOptions},
        sliced::SlicedProtocol,
        surface::Surface,
    };

    /// How many cells are cut off each side of the image.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Crop {
        pub skip_rows: usize,
        pub drop_rows: usize,
        pub skip_cols: usize,
        pub drop_cols: usize,
    }

    pub struct GridSixel {
        image: IndexedImage,
        font_size: FontSize,
        /// Size of the whole image, in cells.
        size: Size,
        options: SixelOptions,
        clears_area: bool,
        cache: Mutex<Option<(Crop, String)>>,
        sliced: Option<Box<SlicedProtocol>>,
    }

    impl GridSixel {
        pub fn new(
            image: &DynamicImage,
            size: Size,
            font_size: FontSize,
            options: SixelOptions,
        ) -> Result<GridSixel, Errors> {
            let clears_area = options.clear_area.needed(image);
            let rgba = image.to_rgba8();
            let image = IndexedImage::quantize(
                rgba.as_raw(),
                rgba.width() as usize,
                rgba.height() as usize,
                &EncodeOptions::default(),
            )
            .map_err(|err| Errors::Sixel(format!("sixel encoding error: {err}")))?;
            Ok(GridSixel {
                image,
                font_size,
                size,
                options,
                clears_area,
                cache: Mutex::new(None),
                sliced: None,
            })
        }

        pub fn with_sliced(mut self, sliced: SlicedProtocol) -> GridSixel {
            self.sliced = Some(Box::new(sliced));
            self
        }

        pub fn sliced(&self) -> Option<&SlicedProtocol> {
            self.sliced.as_deref()
        }

        pub fn size(&self) -> Size {
            self.size
        }

        pub fn render(&self, area: Rect, surface: &mut dyn Surface, crop: Crop) {
            let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if cache.as_ref().is_none_or(|(cached, _)| *cached != crop) {
                *cache = self
                    .to_sequence(crop, Size::new(area.width, area.height))
                    .map(|data| (crop, data));
            }
            if let Some((_, data)) = cache.as_ref() {
                if area.width == 1 {
                    // What was cut off is a whole number of cells, so the height that is drawn is
                    // the one of the rows that are left.
                    let pixel_height = Self::range(
                        crop.skip_rows,
                        crop.drop_rows,
                        self.size.height,
                        self.font_size.height,
                        self.image.height(),
                    )
                    .map_or(0, |(_, height)| height as u32);
                    let symbol =
                        self.options
                            .restore_cursor(data, pixel_height, self.font_size.height);
                    sixel::render(&symbol, area, surface);
                } else {
                    sixel::render(data, area, surface);
                }
            }
        }

        /// The sequence for the part of the image that is left after cutting `crop`, which is
        /// drawn into an area of `area` cells. `None` if nothing is left.
        pub fn to_sequence(&self, crop: Crop, area: Size) -> Option<String> {
            let (x, width) = Self::range(
                crop.skip_cols,
                crop.drop_cols,
                self.size.width,
                self.font_size.width,
                self.image.width(),
            )?;
            let (y, height) = Self::range(
                crop.skip_rows,
                crop.drop_rows,
                self.size.height,
                self.font_size.height,
                self.image.height(),
            )?;
            let sixel = self
                .image
                .encode_region(
                    x,
                    y,
                    width,
                    height,
                    PixelAspectRatio::default(),
                    BackgroundMode::default(),
                )
                .ok()?;
            Some(sixel::wrap(
                &sixel,
                area,
                self.options.is_tmux,
                self.clears_area,
            ))
        }

        /// Pixel start and length of the part of one axis that is left, which can be shorter than
        /// the cells it spans.
        fn range(
            skip: usize,
            drop: usize,
            cells: u16,
            cell_pixels: u16,
            pixels: usize,
        ) -> Option<(usize, usize)> {
            let cell_pixels = cell_pixels as usize;
            let start = (skip * cell_pixels).min(pixels);
            let end = (usize::from(cells).saturating_sub(drop) * cell_pixels).min(pixels);
            (end > start).then_some((start, end - start))
        }
    }

    #[cfg(test)]
    mod tests {
        use crate::{
            FontSize, Size,
            grid::{GridProtocol, sixel_grid::Crop},
            picker::{Picker, ProtocolType},
        };

        fn crop(skip_rows: usize, drop_rows: usize, skip_cols: usize, drop_cols: usize) -> Crop {
            Crop {
                skip_rows,
                drop_rows,
                skip_cols,
                drop_cols,
            }
        }

        fn sixel_picker() -> Picker {
            Picker::new(FontSize::new(10, 20), ProtocolType::Sixel)
        }

        fn ada(picker: &Picker) -> GridProtocol {
            let image = image::ImageReader::open("../assets/Ada.png")
                .unwrap()
                .decode()
                .unwrap();
            GridProtocol::new(picker, image, None).unwrap()
        }

        #[test]
        fn test_crop_changes_the_encoded_pixel_size() {
            let picker = sixel_picker();
            let font_size = picker.font_size();
            assert_eq!((font_size.width, font_size.height), (10, 20));
            let GridProtocol::Sixel(sliced) = ada(&picker) else {
                panic!("expected GridProtocol::Sixel");
            };
            let size = sliced.size();
            let area = Size::new(1, 1);

            let header = |sequence: &str| {
                let raster = sequence.split('"').nth(1).unwrap();
                let mut dims = raster.split(';').skip(2);
                let width: usize = dims.next().unwrap().parse().unwrap();
                let height: usize = dims
                    .next()
                    .unwrap()
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                (width, height)
            };

            // Ada.png is 225 pixels tall, so the last row is only 5 pixels.
            let full = sliced.to_sequence(crop(0, 0, 0, 0), area).unwrap();
            let (width, height) = header(&full);
            assert_eq!(height, 225);

            let (w, h) = header(&sliced.to_sequence(crop(1, 1, 0, 0), area).unwrap());
            assert_eq!((w, h), (width, 225 - 20 - 5));

            let (w, h) = header(&sliced.to_sequence(crop(0, 0, 2, 3), area).unwrap());
            assert_eq!((w, h), (width - 50, 225));

            let (w, h) = header(&sliced.to_sequence(crop(2, 0, 1, 1), area).unwrap());
            assert_eq!((w, h), (width - 20, 225 - 40));

            assert!(
                sliced
                    .to_sequence(crop(0, 0, usize::from(size.width), 0), area)
                    .is_none()
            );
            assert!(
                sliced
                    .to_sequence(crop(0, usize::from(size.height), 0, 0), area)
                    .is_none()
            );
        }

        #[test]
        fn test_tmux_escapes_doubled() {
            let mut picker = sixel_picker();
            picker.set_tmux(true);
            let GridProtocol::Sixel(sliced) = ada(&picker) else {
                panic!("expected GridProtocol::Sixel");
            };
            let seq = sliced
                .to_sequence(crop(1, 0, 1, 0), Size::new(1, 1))
                .unwrap();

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
                let mut picker = sixel_picker();
                picker.set_background_color(background);
                let GridProtocol::Sixel(proto) =
                    GridProtocol::new(&picker, transparent.clone(), None).unwrap()
                else {
                    panic!("expected GridProtocol::Sixel");
                };
                proto
                    .to_sequence(crop(0, 0, 0, 0), Size::new(8, 10))
                    .unwrap()
            };
            assert!(sequence(None).starts_with("\x1b[8X"));
            assert!(sequence(Some((1, 2, 3))).starts_with("\x1bP"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontSize, surface::CellGrid};

    /// Rendering far outside of the area, or with extreme offsets, must neither panic (overflow)
    /// nor draw anything outside of the area.
    #[test]
    fn test_extreme_positions() {
        let image = image::ImageReader::open("../assets/Ada.png")
            .unwrap()
            .decode()
            .unwrap();
        for protocol_type in [
            ProtocolType::Halfblocks,
            ProtocolType::Sixel,
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
        ] {
            let picker = Picker::new(FontSize::new(10, 20), protocol_type);
            for sliced_when_uncropped in [false, true] {
                let grid = GridProtocol::new_with_options(
                    &picker,
                    image.clone(),
                    Some(Size::new(40, 12)),
                    GridOptions::new().sliced_when_uncropped(sliced_when_uncropped),
                )
                .unwrap();
                let outer = Rect::new(0, 0, 30, 20);
                let area = Rect::new(3, 4, 10, 10);
                let empty = CellGrid::new(outer);
                for (x, y) in [
                    (50, 0),
                    (0, 50),
                    (10, 0),
                    (0, 10),
                    (-40, 0),
                    (0, -12),
                    (i16::MAX, 0),
                    (0, i16::MAX),
                    (i16::MIN, 0),
                    (0, i16::MIN),
                    (i16::MAX, i16::MAX),
                    (i16::MIN, i16::MIN),
                    (-1000, 5),
                    (5, -1000),
                ] {
                    let mut buf = CellGrid::new(outer);
                    grid.render(area, SignedPosition::from((x, y)), &mut buf);
                    assert_eq!(
                        buf, empty,
                        "{protocol_type:?} sliced_when_uncropped={sliced_when_uncropped} at {x},{y}"
                    );
                }
                // Cut off at both sides and at the top and bottom at once.
                let mut buf = CellGrid::new(outer);
                grid.render(area, SignedPosition::from((-5, -3)), &mut buf);
                for cell_y in 0..outer.height {
                    for cell_x in 0..outer.width {
                        let inside = (area.left()..area.right()).contains(&cell_x)
                            && (area.top()..area.bottom()).contains(&cell_y);
                        if !inside {
                            assert_eq!(
                                buf.get(cell_x, cell_y),
                                empty.get(cell_x, cell_y),
                                "{protocol_type:?} drew outside of the area at {cell_x},{cell_y}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn test_sliced_when_uncropped() {
        let image = image::ImageReader::open("../assets/Ada.png")
            .unwrap()
            .decode()
            .unwrap();
        for protocol_type in [ProtocolType::Sixel, ProtocolType::Iterm2] {
            let picker = Picker::new(FontSize::new(10, 20), protocol_type);
            let size = Resize::natural_size(&image, picker.font_size());
            let new = |sliced_when_uncropped| {
                GridProtocol::new_with_options(
                    &picker,
                    image.clone(),
                    Some(size),
                    GridOptions::new().sliced_when_uncropped(sliced_when_uncropped),
                )
                .unwrap()
            };
            let has_sliced = |grid: &GridProtocol| match grid {
                GridProtocol::Sixel(grid) => grid.sliced().is_some(),
                GridProtocol::Iterm2(grid) => grid.sliced().is_some(),
                _ => panic!("expected Sixel or iTerm2"),
            };
            let (plain, both) = (new(false), new(true));
            assert!(!has_sliced(&plain), "{protocol_type:?}");
            assert!(has_sliced(&both), "{protocol_type:?}");
            let sliced = SlicedProtocol::new(&picker, image.clone(), None).unwrap();

            let area = Rect::new(0, 0, size.width + 4, size.height);
            let draw_grid = |grid: &GridProtocol, x: i16, y: i16| {
                let mut buf = CellGrid::new(area);
                grid.render(area, SignedPosition::from((x, y)), &mut buf);
                buf
            };
            let draw_sliced = |x: i16, y: i16| {
                let mut buf = CellGrid::new(area);
                sliced.render(area, SignedPosition::from((x, y)), &mut buf);
                buf
            };

            // Not cut off at the sides, even if cut off at the top: same as sliced.
            for y in [0, -2] {
                assert_eq!(
                    draw_grid(&both, 2, y),
                    draw_sliced(2, y),
                    "{protocol_type:?} uncropped, y={y}"
                );
            }
            // Cut off at either side: same as without the option.
            for x in [-3, 7] {
                assert_eq!(
                    draw_grid(&both, x, 1),
                    draw_grid(&plain, x, 1),
                    "{protocol_type:?} cropped, x={x}"
                );
            }
        }
    }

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
                GridProtocol::clip(y, size, area),
                "position.y:{y}, size.y:{size}, area.height:{area}",
            );
        }
    }

    #[test]
    fn test_halfblocks_horizontal_crop_matches_the_full_render() {
        let picker = Picker::halfblocks();
        let dyn_img = image::ImageReader::open("../assets/Ada.png")
            .unwrap()
            .decode()
            .unwrap();
        let sliced = GridProtocol::new(&picker, dyn_img, None).unwrap();
        let size = sliced.size();
        let draw = |area: Rect, x: i16| {
            let mut buf = CellGrid::new(area);
            sliced.render(area, SignedPosition::from((x, 0)), &mut buf);
            buf
        };

        let full = draw(Rect::new(0, 0, size.width, size.height), 0);

        // Cut off the left 3 columns.
        let cut_left = draw(Rect::new(0, 0, size.width, size.height), -3);
        for y in 0..size.height {
            for x in 0..size.width - 3 {
                assert_eq!(cut_left.get(x, y), full.get(x + 3, y), "left, cell {x},{y}");
            }
        }

        // Cut off the right 4 columns, by rendering into a narrower area.
        let cut_right = draw(Rect::new(0, 0, size.width - 4, size.height), 0);
        for y in 0..size.height {
            for x in 0..size.width - 4 {
                assert_eq!(cut_right.get(x, y), full.get(x, y), "right, cell {x},{y}");
            }
        }

        // Both at once, and also starting inside of the area.
        let both = draw(Rect::new(0, 0, size.width - 4, size.height), -3);
        for y in 0..size.height {
            for x in 0..size.width - 7 {
                assert_eq!(both.get(x, y), full.get(x + 3, y), "both, cell {x},{y}");
            }
        }
        let inside = draw(Rect::new(0, 0, size.width + 5, size.height), 2);
        for y in 0..size.height {
            for x in 0..size.width {
                assert_eq!(inside.get(x + 2, y), full.get(x, y), "inside, cell {x},{y}");
            }
        }

        // Completely out of view on either side.
        let empty = CellGrid::new(Rect::new(0, 0, 10, 10));
        assert_eq!(draw(Rect::new(0, 0, 10, 10), -(size.width as i16)), empty);
        assert_eq!(draw(Rect::new(0, 0, 10, 10), 10), empty);
    }
}
