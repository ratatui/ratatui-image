//! Grid image widget and protocol wrapper.
use image::DynamicImage;
use ratatui::{
    layout::{Rect, Size},
    widgets::Widget,
};
pub use telepixel::grid::GridOptions;

use crate::{BufferSurface, Resize, Result, convert, picker::Picker, sliced::SignedPosition};

/// An image that can be cut off at any side, for partially displaying it, for example in vertical
/// or horizontal scrolling.
///
/// Uses a specialized [`GridProtocol`] with specialized operations based on the protocol:
/// * Kitty and Halfblocks crop cells of the already encoded image.
/// * Sixel is quantized once, and the visible region is encoded at render-time (the latest one is
///   cached).
/// * iTerm2 is split into one image per cell, each encoded when first visible.
///
/// **This is slower and uses more memory than [`crate::sliced::SlicedImage`]**, except with Kitty.
/// Use that instead if the image only is cut off at the top and bottom, or create this with
/// [`GridOptions::sliced_when_uncropped`] to keep both, which uses even more memory but is as fast
/// as [`crate::sliced::SlicedImage`] while the image is not cut off at the left or right.
pub struct GridImage<'a> {
    grid_protocol: &'a GridProtocol,
    position: SignedPosition,
}

impl<'a> GridImage<'a> {
    /// Create a grid image that will render with the given size at the given position.
    ///
    /// The position is relative to the `area` parameter of [`GridImage::render`], which is
    /// either a direct argument or stems from `frame.render_widget(w, area)`.
    ///
    /// Example that renders an image as if starting at 3 lines *above* the terminal viewport:
    ///
    /// ```rust
    /// # use ratatui_image::picker::Picker;
    /// # use ratatui::layout::Size;
    /// # use ratatui_image::{grid::{GridProtocol, GridImage}, sliced::SignedPosition};
    /// # let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
    /// # let picker = Picker::halfblocks();
    /// let dyn_img = image::ImageReader::open("./assets/NixOS.png")?.decode()?;
    ///
    /// // This example would render the image at its actual pixel size.
    /// let grid = GridProtocol::new(&picker, dyn_img, None)?;
    ///
    /// terminal.draw(|f| {
    ///     let position = SignedPosition::from((0, -3));
    ///     f.render_widget(GridImage::new(&grid, position), f.area());
    /// });
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The same works for e.g. ending N lines below viewport, or within any other inner area of
    /// the TUI.
    pub fn new(grid_protocol: &'a GridProtocol, position: SignedPosition) -> GridImage<'a> {
        GridImage {
            grid_protocol,
            position,
        }
    }
}

impl Widget for GridImage<'_> {
    fn render(self, area: Rect, buf: &mut ratatui::prelude::Buffer)
    where
        Self: Sized,
    {
        self.grid_protocol.0.render(
            convert::rect(area),
            self.position,
            &mut BufferSurface::new(buf),
        );
    }
}

/// The image for [`GridImage`].
///
/// This is a [`telepixel::grid::GridProtocol`], which contains the data specialized for the
/// protocol.
pub struct GridProtocol(telepixel::grid::GridProtocol);

impl From<telepixel::grid::GridProtocol> for GridProtocol {
    fn from(protocol: telepixel::grid::GridProtocol) -> Self {
        Self(protocol)
    }
}

impl GridProtocol {
    /// Create a `GridProtocol` for the target [`ratatui::layout::Size`].
    ///
    /// If `size` is omitted, it will be calculated based on `dyn_img`'s image-pixel-size and
    /// `picker.font_size()`.
    pub fn new(picker: &Picker, dyn_img: DynamicImage, size: Option<Size>) -> Result<Self> {
        telepixel::grid::GridProtocol::new(picker.inner(), dyn_img, size.map(convert::size))
            .map(Self)
    }

    /// Create a `GridProtocol` for the target [`ratatui::layout::Size`] with the given
    /// [`Resize`] option.
    pub fn new_with_resize(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<Self> {
        telepixel::grid::GridProtocol::new_with_resize(
            picker.inner(),
            dyn_img,
            convert::size(size),
            resize,
        )
        .map(Self)
    }

    /// Like [`GridProtocol::new`], with the given [`GridOptions`].
    pub fn new_with_options(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Option<Size>,
        options: GridOptions,
    ) -> Result<Self> {
        telepixel::grid::GridProtocol::new_with_options(
            picker.inner(),
            dyn_img,
            size.map(convert::size),
            options,
        )
        .map(Self)
    }

    /// The [`telepixel::grid::GridProtocol`] that this wraps.
    pub fn inner(&self) -> &telepixel::grid::GridProtocol {
        &self.0
    }

    /// The [`telepixel::grid::GridProtocol`] that this wraps.
    pub fn into_inner(self) -> telepixel::grid::GridProtocol {
        self.0
    }

    pub fn size(&self) -> Size {
        convert::from_size(self.0.size())
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
    use telepixel::picker::ProtocolType;

    use super::{GridImage, GridProtocol};
    use crate::{FontSize, picker::Picker, sliced::SignedPosition};

    /// The part of the image that is cut off at the left is not drawn, and the rest is drawn at
    /// the area's offset into the buffer, not at the buffer's origin.
    #[test]
    fn renders_only_into_the_area_of_the_buffer() {
        for protocol_type in [
            ProtocolType::Halfblocks,
            ProtocolType::Sixel,
            ProtocolType::Kitty,
            ProtocolType::Iterm2,
        ] {
            let picker = Picker::new(FontSize::new(10, 20), protocol_type);
            let image = image::DynamicImage::new_rgb8(80, 80);
            let grid = GridProtocol::new(&picker, image, None).unwrap();
            let outer = Rect::new(0, 0, 20, 10);
            let area = Rect::new(5, 3, 6, 3);
            let mut buf = Buffer::empty(outer);
            GridImage::new(&grid, SignedPosition::from((-2, -1))).render(area, &mut buf);

            let empty = Buffer::empty(outer);
            let mut drawn = 0;
            for y in 0..outer.height {
                for x in 0..outer.width {
                    let inside = (area.left()..area.right()).contains(&x)
                        && (area.top()..area.bottom()).contains(&y);
                    if inside {
                        drawn += usize::from(buf[(x, y)] != empty[(x, y)]);
                    } else {
                        assert_eq!(buf[(x, y)], empty[(x, y)], "{protocol_type:?} {x},{y}");
                    }
                }
            }
            assert!(drawn > 0, "{protocol_type:?} drew nothing");
        }
    }
}
