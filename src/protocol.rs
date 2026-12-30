//! Protocol backends for the widgets
//!
//! The protocols are the ones of [`telepixel::protocol`], with the geometry of ratatui.

use image::DynamicImage;
use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
};
pub use telepixel::protocol::{StatefulProtocolType, halfblocks, iterm2, kitty, sixel};

use crate::{BufferSurface, FontSize, Resize, ResizeEncodeRender, Result, convert};

/// A fixed-size image protocol for the [crate::Image] widget.
///
/// This is a [`telepixel::protocol::Protocol`], which is the enum of the protocols. Get it with
/// [`Protocol::inner`] to find out which protocol it is.
///
/// # Deleting a Kitty image
///
/// Kitty keeps a transmitted image until it is deleted. [`kitty::Kitty::delete_sequence`] is the
/// escape sequence that does it, and has to be written to the terminal when the image is no longer
/// needed. See there for what it does. Here is how to get it into ratatui.
///
/// Either write it directly through the ratatui backend, between two `draw` calls:
///
/// ```no_run
/// # use std::io::Write;
/// # use ratatui::{Terminal, backend::Backend};
/// # use ratatui_image::{protocol::Protocol, telepixel::protocol::Protocol as Kind};
/// # fn example<B: Backend + Write>(
/// #     terminal: &mut Terminal<B>,
/// #     protocol: Protocol,
/// # ) -> Result<(), Box<dyn std::error::Error>> {
/// let mut pending_deletes: Vec<String> = Vec::new();
///
/// // The image is not needed anymore, for example the user closed the preview.
/// if let Kind::Kitty(kitty) = protocol.inner() {
///     pending_deletes.extend(kitty.delete_sequence());
/// }
/// drop(protocol); // The sequence is a plain `String`, so the image is not needed anymore.
///
/// // ... later, for example when the app exits ...
/// for seq in pending_deletes {
///     terminal.backend_mut().write_all(seq.as_bytes())?;
/// }
/// Write::flush(terminal.backend_mut())?;
/// # Ok(())
/// # }
/// ```
///
/// Or, if that is not reachable from where the image is dropped, put it into a cell of the next
/// frame. Ratatui writes the cell when it differs from the previous frame, which it does as the
/// symbol contains the sequence. The cell must keep its display width, else ratatui would count the
/// sequence's characters as part of it, which is what
/// [`ForcedWidth`](ratatui::buffer::CellDiffOption::ForcedWidth) is for. Pick a cell that is not
/// overwritten later in the same frame, and that is not
/// [`Skip`](ratatui::buffer::CellDiffOption::Skip), as ratatui never writes those.
///
/// ```
/// # use std::num::NonZeroU16;
/// # use ratatui::buffer::{Buffer, CellDiffOption, CellWidth};
/// # use ratatui_image::{protocol::Protocol, telepixel::protocol::Protocol as Kind};
/// # fn example(buf: &mut Buffer, protocol: Protocol) {
/// if let Kind::Kitty(kitty) = protocol.inner() {
///     if let Some(seq) = kitty.delete_sequence() {
///         // Pick any cell, for example the first one.
///         if let Some(cell) = buf.cell_mut(buf.area.as_position()) {
///             // Append the deletion sequence, and force the width the cell had before
///             // (an existing `ForcedWidth` is kept, otherwise it is the symbol's width).
///             let width = NonZeroU16::new(cell.cell_width()).unwrap_or(NonZeroU16::MIN);
///             cell.set_symbol(&format!("{}{seq}", cell.symbol()))
///                 .set_diff_option(CellDiffOption::ForcedWidth(width));
///         }
///     }
/// }
/// # }
/// ```
///
/// These two ways can be extended, as shown in the `kitty_delete` example:
///
/// - A guard type around the image, whose `Drop` takes the sequence and queues it, so that
///   deleting does not depend on every code path remembering to do it.
/// - Writing the queued sequences from one place: either the main loop, directly to the backend,
///   or a custom widget rendered every frame, that puts them into a cell it owns, instead of a
///   cell picked from the buffer by whatever code happens to drop the image.
#[derive(Clone)]
pub struct Protocol(telepixel::protocol::Protocol);

impl From<telepixel::protocol::Protocol> for Protocol {
    fn from(protocol: telepixel::protocol::Protocol) -> Self {
        Self(protocol)
    }
}

impl Protocol {
    /// The [`telepixel::protocol::Protocol`] that this wraps.
    pub fn inner(&self) -> &telepixel::protocol::Protocol {
        &self.0
    }

    /// The [`telepixel::protocol::Protocol`] that this wraps.
    pub fn into_inner(self) -> telepixel::protocol::Protocol {
        self.0
    }

    /// Get the size of the image.
    pub fn size(&self) -> Size {
        convert::from_size(self.0.size())
    }

    /// Returns a placeholder area, if the image will not render into the given area, or `None`.
    ///
    /// The returned [`ratatui::layout::Rect`] is the area the image would cover, constrained by
    /// the size of `area` argument, if the image does not fit.
    ///
    /// Kitty and Halfblocks can always render partially, so they always return `None`.
    pub fn needs_placeholder(&self, area: Rect) -> Option<Rect> {
        self.0
            .needs_placeholder(convert::rect(area))
            .map(convert::from_rect)
    }
}

/// A stateful resizing image protocol for the [crate::StatefulImage] widget.
///
/// The [crate::thread::ThreadProtocol] widget also uses this, and is the reason why resizing is
/// split from rendering.
pub struct StatefulProtocol(telepixel::protocol::StatefulProtocol);

impl From<telepixel::protocol::StatefulProtocol> for StatefulProtocol {
    fn from(protocol: telepixel::protocol::StatefulProtocol) -> Self {
        Self(protocol)
    }
}

impl StatefulProtocol {
    pub fn new(
        image: DynamicImage,
        font_size: FontSize,
        background_color: Option<image::Rgba<u8>>,
        protocol_type: StatefulProtocolType,
    ) -> Self {
        Self(telepixel::protocol::StatefulProtocol::new(
            image,
            font_size,
            background_color,
            protocol_type,
        ))
    }

    /// The [`telepixel::protocol::StatefulProtocol`] that this wraps.
    pub fn inner(&self) -> &telepixel::protocol::StatefulProtocol {
        &self.0
    }

    /// The [`telepixel::protocol::StatefulProtocol`] that this wraps.
    pub fn into_inner(self) -> telepixel::protocol::StatefulProtocol {
        self.0
    }

    /// Calculate the area that this image will ultimately render to, inside the given area.
    pub fn size_for(&self, resize: Resize, size: Size) -> Size {
        convert::from_size(self.0.size_for(resize, convert::size(size)))
    }

    pub fn protocol_type(&self) -> &StatefulProtocolType {
        self.0.protocol_type()
    }

    pub fn protocol_type_owned(self) -> StatefulProtocolType {
        self.0.protocol_type_owned()
    }

    /// This returns the latest Result returned when encoding, and none if there was no encoding since the last result read. It is encouraged but not required to handle it
    pub fn last_encoding_result(&mut self) -> Option<Result<()>> {
        self.0.last_encoding_result()
    }

    /// Get the background color that fills in when resizing.
    pub fn background_color(&self) -> Option<image::Rgba<u8>> {
        self.0.background_color()
    }
}

impl ResizeEncodeRender for StatefulProtocol {
    fn resize_encode(&mut self, resize: &Resize, size: Size) {
        self.0.resize_encode(resize, convert::size(size));
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        self.0
            .render(convert::rect(area), &mut BufferSurface::new(buf));
    }

    fn needs_resize(&self, resize: &Resize, size: Size) -> Option<Size> {
        self.0
            .needs_resize(resize, convert::size(size))
            .map(convert::from_size)
    }
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;
    use ratatui::{Terminal, backend::TestBackend, layout::Size};

    use super::Protocol;
    use crate::Image;

    #[test]
    fn render_image() {
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| {
                let image = image::ImageReader::open("./assets/NixOS.png")
                    .unwrap()
                    .decode()
                    .unwrap();
                let area = telepixel::Size::new(40, 20);
                let hbs = super::halfblocks::Halfblocks::new(image, area).unwrap();
                let protocol = Protocol::from(telepixel::protocol::Protocol::Halfblocks(hbs));
                assert_eq!(protocol.size(), Size::new(40, 20));
                frame.render_widget(Image::new(&protocol), frame.area());
            })
            .unwrap();

        #[cfg(any(feature = "chafa-static", feature = "chafa-dyn",))]
        assert_snapshot!("chafa", terminal.backend());
        #[cfg(not(any(feature = "chafa-static", feature = "chafa-dyn",)))]
        assert_snapshot!("halfblocks", terminal.backend());
    }
}
