//! Sliced image widget and protocol wrapper.
use image::DynamicImage;
use ratatui::{
    layout::{Rect, Size},
    widgets::Widget,
};
pub use telepixel::SignedPosition;

use crate::{BufferSurface, Resize, Result, convert, picker::Picker};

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
}

impl Widget for SlicedImage<'_> {
    fn render(self, area: Rect, buf: &mut ratatui::prelude::Buffer)
    where
        Self: Sized,
    {
        self.sliced_protocol.0.render(
            convert::rect(area),
            self.position,
            &mut BufferSurface::new(buf),
        );
    }
}

/// The sliced image for [`SlicedImage`].
///
/// This is a [`telepixel::sliced::SlicedProtocol`], which contains the sliced data specialized
/// for the protocol.
pub struct SlicedProtocol(telepixel::sliced::SlicedProtocol);

impl From<telepixel::sliced::SlicedProtocol> for SlicedProtocol {
    fn from(protocol: telepixel::sliced::SlicedProtocol) -> Self {
        Self(protocol)
    }
}

impl SlicedProtocol {
    /// Create a `SlicedProtocol` for the target [`ratatui::layout::Size`].
    ///
    /// If `size` is omitted, it will be calculated based on `dyn_img`'s image-pixel-size and
    /// `picker.font_size()`.
    pub fn new(picker: &Picker, dyn_img: DynamicImage, size: Option<Size>) -> Result<Self> {
        telepixel::sliced::SlicedProtocol::new(picker.inner(), dyn_img, size.map(convert::size))
            .map(Self)
    }

    /// Create a `SlicedProtocol` for the target [`ratatui::layout::Size`] with the given
    /// [`Resize`] option.
    pub fn new_with_resize(
        picker: &Picker,
        dyn_img: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<Self> {
        telepixel::sliced::SlicedProtocol::new_with_resize(
            picker.inner(),
            dyn_img,
            convert::size(size),
            resize,
        )
        .map(Self)
    }

    /// The [`telepixel::sliced::SlicedProtocol`] that this wraps.
    pub fn inner(&self) -> &telepixel::sliced::SlicedProtocol {
        &self.0
    }

    /// The [`telepixel::sliced::SlicedProtocol`] that this wraps.
    pub fn into_inner(self) -> telepixel::sliced::SlicedProtocol {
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

    use super::{SignedPosition, SlicedImage, SlicedProtocol};
    use crate::{FontSize, picker::Picker};

    fn sliced(protocol_type: ProtocolType) -> SlicedProtocol {
        let picker = Picker::new(FontSize::new(10, 20), protocol_type);
        let image = image::DynamicImage::new_rgb8(80, 80);
        SlicedProtocol::new(&picker, image, None).unwrap()
    }

    /// Whatever is scrolled out of the area is not drawn, and the rest is drawn at the area's
    /// offset into the buffer, not at the buffer's origin.
    #[test]
    fn renders_only_into_the_area_of_the_buffer() {
        for protocol_type in [ProtocolType::Halfblocks, ProtocolType::Iterm2] {
            let sliced = sliced(protocol_type);
            let outer = Rect::new(0, 0, 20, 10);
            let area = Rect::new(5, 3, 8, 4);
            let mut buf = Buffer::empty(outer);
            SlicedImage::new(&sliced, SignedPosition::from((0, -1))).render(area, &mut buf);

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

    /// A position far outside of the area, or at the extremes of `i16`, is not a panic.
    #[test]
    fn a_position_outside_of_the_area_draws_nothing() {
        let sliced = sliced(ProtocolType::Halfblocks);
        let area = Rect::new(0, 0, 10, 5);
        let empty = Buffer::empty(area);
        for position in [(50, 0), (0, 50), (0, -50), (i16::MAX, i16::MAX)] {
            let mut buf = Buffer::empty(area);
            SlicedImage::new(&sliced, SignedPosition::from(position)).render(area, &mut buf);
            assert_eq!(buf, empty, "{position:?}");
        }
    }
}
