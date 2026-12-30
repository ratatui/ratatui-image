//! Halfblocks protocol implementations.
//!
//! Uses the unicode character `▀` combined with foreground and background color. Assumes that the
//! font aspect ratio is roughly 1:2. Should work in all terminals.
//!
//! If chafa is available, uses chafa for much richer rendering than primitive halfblocks:
//! - `chafa-static`: statically linked at compile time (requires static libchafa.a)
//! - `chafa-dyn`: dynamically linked at compile time via pkg-config

use image::{DynamicImage, Rgb};

use super::{ProtocolTrait, StatefulProtocolTrait};
use crate::{
    Rect, Result, Size,
    surface::{Cell, Surface},
};

#[cfg(any(feature = "chafa-dyn", feature = "chafa-static",))]
mod chafa;

#[cfg(not(any(feature = "chafa-dyn", feature = "chafa-static",)))]
mod primitive;

#[derive(Clone, Default)]
pub struct Halfblocks {
    data: Vec<HalfBlock>,
    size: Size,
}

#[derive(Clone, Debug)]
pub struct HalfBlock {
    pub upper: Rgb<u8>,
    pub lower: Rgb<u8>,
    pub char: char,
}

impl HalfBlock {
    fn cell(&self) -> Cell<'static> {
        Cell::Text {
            symbol: self.char,
            fg: self.upper,
            bg: self.lower,
        }
    }
}

impl Halfblocks {
    /// Create a FixedHalfblocks from an image.
    ///
    /// The "resolution" is determined by the font size of the terminal. Smaller fonts will result
    /// in more half-blocks for the same image size. To get a size independent of the font size,
    /// the image could be resized in relation to the font size beforehand.
    /// Also note that the font-size is probably just some arbitrary size with a 1:2 ratio when the
    /// protocol is Halfblocks, and not the actual font size of the terminal.
    pub fn new(image: DynamicImage, size: Size) -> Result<Self> {
        let data = encode(&image, size);
        Ok(Self { data, size })
    }

    /// Specialized render for [`crate::sliced::SlicedProtocol`].
    ///
    /// Renders the rows and columns that remain after skipping/dropping the given counts of rows
    /// at the top/bottom and columns at the left/right.
    pub(crate) fn render_with_skip(
        &self,
        area: Rect,
        surface: &mut dyn Surface,
        skip_line_count: usize,
        drop_line_count: usize,
        skip_col_count: usize,
        drop_col_count: usize,
    ) {
        let width = self.size.width as usize;
        let height = self.size.height as usize;
        let cols = width.saturating_sub(skip_col_count + drop_col_count);
        let rows = height.saturating_sub(skip_line_count + drop_line_count);
        for row in 0..rows {
            let start = (skip_line_count + row) * width + skip_col_count;
            let Some(hbs) = self.data.get(start..start + cols) else {
                break;
            };
            for (col, hb) in hbs.iter().enumerate() {
                if col >= area.width as usize || row >= area.height as usize {
                    continue;
                }
                surface.set_cell(area.x + col as u16, area.y + row as u16, hb.cell());
            }
        }
    }

    fn render_halfblocks(&self, hbs: &[HalfBlock], area: Rect, surface: &mut dyn Surface) {
        for (i, hb) in hbs.iter().enumerate() {
            // `i` indexes the cell buffer and can exceed u16; narrowing it
            // before the divide aliases every cell past 65535 back to the top
            // left, so the bottom of a large image is never drawn.
            let x = (i % usize::from(self.size.width)) as u16;
            let y = (i / usize::from(self.size.width)) as u16;
            if x >= area.width || y >= area.height {
                continue;
            }

            surface.set_cell(area.x + x, area.y + y, hb.cell());
        }
    }
}

// chafa-static and chafa-dyn: always use chafa (no fallback needed/possible)
#[cfg(any(feature = "chafa-static", feature = "chafa-dyn"))]
fn encode(img: &DynamicImage, size: Size) -> Vec<HalfBlock> {
    chafa::encode(img, size).expect("chafa is always available with compile-time linking")
}

// no chafa feature: use primitive only
#[cfg(not(any(feature = "chafa-dyn", feature = "chafa-static")))]
fn encode(img: &DynamicImage, size: Size) -> Vec<HalfBlock> {
    primitive::encode(img, size)
}

impl ProtocolTrait for Halfblocks {
    fn render(&self, area: Rect, surface: &mut dyn Surface) {
        self.render_halfblocks(&self.data, area, surface);
    }
    fn size(&self) -> Size {
        self.size
    }
}

impl StatefulProtocolTrait for Halfblocks {
    fn resize_encode(&mut self, img: DynamicImage, size: Size) -> Result<()> {
        let data = encode(&img, size);
        *self = Halfblocks { data, size };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::{HalfBlock, Halfblocks};
    use crate::{
        Rect, Size,
        protocol::ProtocolTrait,
        surface::{CellGrid, GridCell},
    };

    /// Every cell of a grid larger than `u16::MAX` must be drawn where it
    /// belongs.
    ///
    /// `render_halfblocks` derived its coordinates as `i as u16 % width`, and `i`
    /// indexes the cell buffer. Narrowing before the divide aliases every cell
    /// past 65535 back to the top left, so a large image paints its own lower
    /// rows over its top rows and never draws its bottom at all.
    ///
    /// The half-blocks are built here rather than encoded from an image, because
    /// the defect is in this function's index arithmetic and nothing else.
    /// `encode` is chafa's under the default features and `primitive`'s without,
    /// and the two lay a picture out differently -- chafa fits and dithers where
    /// primitive stretches -- so a test that reached an image through either
    /// would be asserting the encoder's business rather than the renderer's, and
    /// would hold for exactly one feature combination. Going straight at the data
    /// makes it true for both.
    #[test]
    fn renders_every_cell_of_a_grid_larger_than_u16_max() {
        let size = Size::new(458, 144);
        let cells = usize::from(size.width) * usize::from(size.height);
        assert!(
            cells > usize::from(u16::MAX),
            "the grid must actually exceed the ceiling this is about: {cells}"
        );

        // Distinct colours for the first and last rows, so a cell drawn from the
        // wrong index is unmistakable: under the narrowing bug the last row's
        // half-blocks land back at the top and the bottom is never written.
        let (first, last, middle) = (Rgb([255, 0, 0]), Rgb([0, 0, 255]), Rgb([0, 255, 0]));
        let data: Vec<HalfBlock> = (0..cells)
            .map(|i| {
                let row = i / usize::from(size.width);
                let colour = if row == 0 {
                    first
                } else if row == usize::from(size.height) - 1 {
                    last
                } else {
                    middle
                };
                HalfBlock {
                    upper: colour,
                    lower: colour,
                    char: '\u{2580}',
                }
            })
            .collect();

        let hbs = Halfblocks { data, size };
        let area = Rect::new(0, 0, size.width, size.height);
        let mut grid = CellGrid::new(area);
        hbs.render(area, &mut grid);

        let top = grid.get(10, 0).expect("a cell on the first row").fg();
        let bottom = grid
            .get(10, size.height - 1)
            .expect("a cell on the last row");

        assert_ne!(bottom, &GridCell::Empty, "the last row is drawn at all");
        assert_eq!(
            top,
            Some(first),
            "the first row is drawn from the first row's data"
        );
        assert_eq!(
            bottom.fg(),
            Some(last),
            "and the last row from the last -- its cells are indexed past {}",
            u16::MAX
        );
    }
}
