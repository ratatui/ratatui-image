//! # Image widgets with multiple graphics protocol backends for [ratatui]
//!
//! **Unify terminal image rendering across Sixels, Kitty, and iTerm2 protocols.**
//!
//! [ratatui] is an immediate-mode TUI library.
//! ratatui-image tackles 3 general problems when rendering images with an immediate-mode TUI.
//! The work that does not depend on ratatui is done by the [telepixel] crate, which can also be
//! used on its own, or with another TUI library. ratatui-image adapts it to ratatui: it renders
//! into the [`ratatui::buffer::Buffer`], and provides the widgets.
//!
//! **Query the terminal for available graphics protocols and font-size**
//!
//! Some terminals may implement one or more graphics protocols, such as Sixels, or the iTerm2 or
//! Kitty graphics protocols.
//! Fallback to "halfblocks" which uses some unicode half-block characters with fore- and
//! background colors.
//!
//! If there is an actual graphics protocol available, it is necessary to know the font-size to
//! be able to map the image pixels to character cell area.
//!
//! **Render the image by the means of the guessed protocol.**
//!
//! Some protocols, like Sixels, are essentially "immediate-mode", but we still need to avoid the
//! TUI from overwriting the image area, even with blank characters.
//! Other protocols, like Kitty, are essentially stateful, but at least provide a way to re-render
//! an image that has been loaded, at a different or same position.
//! Since we have the font-size in pixels, we can precisely map the characters/cells/rows-columns
//! that will be covered by the image and skip drawing over the image.
//!
//! To cover the unique nuances of "render an image in a ratatui program", there are several widgets
//! and state types available in this crate.
//!
//! # Quick start
//! ```rust
//! use ratatui::{backend::TestBackend, layout::Size, Terminal, Frame};
//! use ratatui_image::{Image, picker::Picker, protocol::Protocol, Resize};
//!
//! struct App {
//!     // We need to hold the image data somewhere.
//!     image: Protocol,
//! }
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let backend = TestBackend::new(80, 30);
//!     let mut terminal = Terminal::new(backend)?;
//!
//!     // Should use `Picker::from_query_stdio()?` to get the font size and protocol,
//!     // but we can't put that here because that would break doctests!
//!     let mut picker = Picker::halfblocks();
//!
//!     // Load an image with the image crate.
//!     let dyn_img = image::ImageReader::open("./assets/Ada.png")?.decode()?;
//!
//!     let font_size = picker.font_size();
//!     let size = Size::new(
//!         dyn_img.width().div_ceil(font_size.width as u32) as u16,
//!         dyn_img.height().div_ceil(font_size.height as u32) as u16,
//!     );
//!
//!     // Create the Protocol once, or in other words, transform the image data to Sixels, Kitty
//!     // data, iTerm2 base64 PNG data, or some kind of ASCII-art.
//!     let image = picker.new_protocol(dyn_img, size, Resize::Fit(None))?;
//!
//!     let mut app = App { image };
//!
//!     // This would be your typical `loop {` in a real app:
//!     terminal.draw(|f| {
//!         let image = Image::new(&app.image);
//!         // Rendering the transformed data is now cheap.
//!         f.render_widget(image, f.area());
//!     });
//!
//!     Ok(())
//! }
//! ```
//! While this approach is usually sufficient, and leaves a lot of room for customizing where the
//! image actually gets transformed, for more advanced usage I really recommend using
//! [`thread::ThreadProtocol`] and looking at `excamples/thread.rs` to get an idea how to
//! dynamically resize images to fit into some area but without blocking the UI.
//!
//! The [picker::Picker] helper is there to do all this font-size and graphics-protocol guessing,
//! and also to map character-cell-size to pixel size so that we can e.g. "fit" an image inside
//! a desired columns+rows bound, and so on.
//!
//! # Widget choice
//! * The [`Image`] widget has a fixed size in rows/columns. If the image pixel size exceeds the
//!   pixel area of the rows/columns, the image is scaled down proportionally to "fit" once, at the
//!   creation time of the [`Protocol`].  
//!   The big upside is that this widget is _stateless_ (in terms of ratatui, i.e. immediate-mode),
//!   and thus can never block the rendering thread/task. A lot of ratatui apps only use stateless
//!   widgets, so this factor is also important when chosing.  
//!   What happens when the image does not fit into the render area can be controlled with
//!   [`Image::allow_clipping`].
//! * The [`StatefulImage`] widget adapts to its render area at render-time. It can be set to fit,
//!   crop, or scale to the available render area.
//!   This means the widget must be stateful, i.e. use `render_stateful_widget` which takes a
//!   mutable state parameter.
//!   The resizing and encoding is blocking, and since it happens at render-time, it should always
//!   be offloaded to another thread or async task, to keep the UI responsive (see
//!   `examples/thread.rs` and `examples/tokio.rs` on how to use [`thread::ThreadProtocol`]).
//! * The [`sliced::SlicedImage`] widget can be partially scrolled out of view at the top and bottom.
//!   It is as fast as a regular [`Image`] for most protocols, since it slices the already encoded
//!   data (or relies on the protocol's own slicing, like Kitty's).
//!   It can not be cut off at the left and right.
//! * The [`grid::GridImage`] widget can be cut off at any side, so it can also scroll horizontally.
//!   The price is that it is slower and uses more memory than [`sliced::SlicedImage`], except
//!   with Kitty, where both work the same way. Sixel is re-encoded for every visible region,
//!   and iTerm2 is split into one image per cell. Prefer [`sliced::SlicedImage`] if vertical
//!   scrolling is enough. [`grid::GridOptions::sliced_when_uncropped`] makes it keep both, to be as
//!   fast as [`sliced::SlicedImage`] while not cut off at the sides, for even more memory.
//!
//! ### So which widget and state types should we use?
//!
//! ```text
//!                                    ┌─────────────────────┐
//!                                    │   React to dynamic  │
//!                                    │ area during render? │
//!                                    └──────────┬──────────┘
//!                     ┌────────── no ───────────┴────────── yes ──────────┐
//!                     ▼                                                   ▼
//!           ┌────────────────────┐                                ┌────────────────┐
//!           │ Partially scrolled │                                │ Allow blocking │
//!           │    out of view?    │                                │ during render? │
//!           └─────────┬──────────┘                                └───────┬────────┘
//!        ┌──── no ────┴─── yes ────┐                            ┌── no ───┴ yes (bad)┐
//!        │                         ▼                            │                    │
//!        │               ┌───────────────────┐                  │                    │
//!        │               │ Horizontally too? │                  │                    │
//!        │               └─────────┬─────────┘                  │                    │
//!        │                ┌── no ──┴── yes ──┐                  │                    │
//!        ▼                ▼                  ▼                  ▼                    ▼
//!   ┌──────────┐  ┌────────────────┐  ┌──────────────┐  ┌────────────────┐  ┌──────────────────┐
//!   │  Image   │  │  SlicedImage   │  │  GridImage   │  │ StatefulImage  │  │  StatefulImage   │
//!   │    +     │  │       +        │  │      +       │  │       +        │  │        +         │
//!   │ Protocol │  │ SlicedProtocol │  │ GridProtocol │  │ ThreadProtocol │  │ StatefulProtocol │
//!   └──────────┘  └────────────────┘  └──────────────┘  └────────────────┘  └──────────────────┘
//! ```
//!
//! Rules of thumb (not hard rules):
//! * If the available area size is know, then [`Image`] + [`Protocol`] beats everything else in
//!   terms of performance.  
//!   The image is encoded once, and it cannot possibly block rendering.
//! * If you need to scroll / offset the image out of some viewport, and sometimes render only a
//!   part of it, then [`sliced::SlicedImage`] or [`grid::GridImage`] are the solution.  
//!   There is a higher cost in encoding, and a slightly higher cost during rendering, but it's not
//!   inherently blocking.
//! * If you need to crop, fit, or scale the image to some area size that is only known when you
//!   render the rest of TUI (dynamic layout, percentage sizes, etc.), then [`StatefulImage`] +
//!   [`thread::ThreadProtocol`] is what you need.  
//!   When offloaded correctly, the TUI is not blocked at all. The cost is code complexity, and the
//!   necessity of an impure "view / render" function (state mutation during render).  
//!   Alternatively, consider pre-adjusting the image size to some maximum, and then either accept
//!   not displaying at all with insufficient space, or the sliced or grid variants.
//! * [`StatefulImage`] + [`protocol::StatefulProtocol`] should almost always be **avoided**, unless
//!   for some reason it is acceptable to block during render (which should be **never**), or unless
//!   you are using it as a primitive for your own async handling to avoid blocking.
//! * "Block during render" here means that *image encoding* is running on the thread that also
//!   reads events, like keypresses. This means the TUI and the whole program "freezes up" during
//!   some time, most likely in an unpredictable and frustrating way.
//!
//! # Examples
//!
//! * `examples/demo.rs` is a fully fledged demo.
//! * `examples/thread.rs` shows how to offload resize and encoding to another thread, to avoid
//!   blocking the UI thread.
//! * `examples/tokio.rs` same as `thread.rs` but with tokio.
//! * `examples/sliced.rs` shows how to use an image that can have "rows" or "horizontal slices"
//!   for vertical scrolling, partially hidden at the top and bottom.
//! * `examples/grid.rs` is the same, but with an image that can be cut off at any side.
//!
//! The lib also includes a binary that renders an image file, but it is focused on testing.
//!
//! # Features
//!
//! ### Backend
//!
//! * `crossterm` (default) if this matches your ratatui backend (most likely).
//! * `termion` if this matches your ratatui backend.
//! * `termwiz` is available, but not working correctly with ratatui-image.
//!
//! ### Chafa library
//!
//! * `chafa-dyn` (default) to use the amazing [chafa](https://hpjansson.org/chafa/) library for
//!   rendering without image protocols. Dynamically link against libchafa.so at compile time.
//!   Requires libchafa to be available at runtime in the same way, which is then something your
//!   users must know.
//! * `chafa-static` to statically link against libchafa.a at compile time. The library is embedded
//!   in the binary. It is up to you to get a statically linked libchafa.a that matches your
//!   program's static linking. See
//!   `chafaMuslStatic` in [mdfried's flake](https://github.com/benjajaja/mdfried/blob/master/flake.nix)
//!   to get an idea how complicated this is.
//! * If you absolutely don't want to deal with libchafa, then you should use
//!   `--no-default-features --features image-defaults,crossterm`, or a variation thereof, which
//!   will then render with [`protocol::halfblocks`].
//!
//! Note: The chafa features are mutually exclusive - enable only one at a time.
//! There is *NO* compiler error for enabling both features at the same time, because some tools
//! (like cargo-semver-checks) need to build with all features enabled. If both features are
//! enabled, then `chafa-dyn` takes precedence, because that one makes it easier for running such
//! tools in CI.
//!
//! ### Others
//!
//! * `image-defaults` (default) just enables `image/defaults` (`image` has `default-features =
//!   false`). To only support a selection of image formats and cut down dependencies, disable this
//!   feature, add `image` to your crate, and enable its features/formats as desired. See
//!   <https://doc.rust-lang.org/cargo/reference/features.html#feature-unification/>.
//! * `serde` adds `Serialize` and `Deserialize` implementations on [picker::ProtocolType] and
//!   [picker::Picker].
//! * `tokio` whether to use tokio's `UnboundedSender` in `ThreadProtocol`.
//!
//! The chafa, `image-defaults`, `serde` and `tokio` features are the ones of [telepixel], which does
//! the work.
//!

//! [sixel]: https://en.wikipedia.org/wiki/Sixel
//! [`render_stateful_widget`]: https://docs.rs/ratatui/latest/ratatui/terminal/struct.Frame.html#method.render_stateful_widget
//! [telepixel]: https://crates.io/crates/telepixel
//! [ratatui]: https://github.com/ratatui-org/ratatui

use std::marker::PhantomData;

use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
    widgets::{StatefulWidget, Widget},
};

mod convert;
pub mod grid;
pub mod picker;
pub mod protocol;
pub mod sliced;
mod surface;
pub mod thread;

pub use surface::BufferSurface;
pub use telepixel;
pub use telepixel::errors;
pub use telepixel::{CropOptions, FilterType, FontSize, Resize};

use protocol::Protocol;

type Result<T> = std::result::Result<T, errors::Errors>;

/// Fixed size image widget that uses [Protocol].
///
/// The widget does **not** react to area resizes.
/// Its advantage lies in that the [Protocol] needs only one initial resize.
///
/// The image won't render if it doesn't fit, unless [`Image::allow_clipping`] has been set.
/// ```rust
/// # use ratatui_image::picker::Picker;
/// # use ratatui::layout::Size;
/// # use ratatui_image::{*, sliced::{SlicedProtocol, SlicedImage}};
/// # let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
/// # let picker = Picker::halfblocks(); // Note: use from_query_studio
/// // let picker = Picker::from_query_studio()?;
/// let image = image::ImageReader::open("./assets/NixOS.png")?.decode()?;
/// let proto = picker.new_protocol(image, Size::new(20, 10), Resize::Fit(None))?;
///
/// terminal.draw(|f| {
///     f.render_widget(Image::new(&proto), f.area());
/// });
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Image<'a> {
    image: &'a Protocol,
    allow_clipping: bool,
}

impl<'a> Image<'a> {
    pub fn new(image: &'a Protocol) -> Self {
        Self {
            image,
            allow_clipping: false,
        }
    }

    /// Allow clipping the image if the render area is smaller than the image, and if the protocol
    /// supports it ([`protocol::kitty`] and [`protocol::halfblocks`]).
    ///
    /// This is disabled by default to make the behavior consistent.
    ///
    /// See also [`protocol::Protocol::needs_placeholder`], which is an excellent complement if you
    /// need to render *something* when the image couldn't.
    ///
    /// ```rust
    /// # use ratatui_image::picker::Picker;
    /// # use ratatui::layout::Size;
    /// # use ratatui_image::{*, sliced::*};
    /// # let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
    /// # let picker = Picker::halfblocks();
    /// # let dyn_img = image::ImageReader::open("./assets/NixOS.png")?.decode()?;
    /// # let proto = picker.new_protocol(dyn_img, (20, 10).into(), Resize::Fit(None))?;
    /// terminal.draw(|f| {
    ///     if let Some(placeholder_area) = proto.needs_placeholder(f.area()) {
    ///         // Render `Box` or something with placeholder_area.
    ///     } else {
    ///         f.render_widget(Image::new(&proto).allow_clipping(true), f.area());
    ///     }
    /// });
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn allow_clipping(mut self, allow: bool) -> Self {
        self.allow_clipping = allow;
        self
    }
}

impl Widget for Image<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }

        if !self.allow_clipping
            && (self.image.size().width > area.width || self.image.size().height > area.height)
        {
            return;
        }

        self.image
            .inner()
            .render(convert::rect(area), &mut BufferSurface::new(buf));
    }
}

pub trait ResizeEncodeRender {
    /// Resize and encode if necessary, and render immediately.
    fn resize_encode_render(&mut self, resize: &Resize, area: Rect, buf: &mut Buffer) {
        if let Some(rect) = self.needs_resize(resize, area.into()) {
            self.resize_encode(resize, rect);
        }
        self.render(area, buf);
    }

    /// Resize the image and encode it for rendering. The result should be stored statefully so
    /// that next call for the given area does not need to redo the work.
    ///
    /// This can be done in a background thread, and the result is stored in this [protocol::StatefulProtocol].
    fn resize_encode(&mut self, resize: &Resize, size: Size);

    /// Render the currently resized and encoded data to the buffer.
    fn render(&mut self, area: Rect, buf: &mut Buffer);

    /// Check if the current image state would need resizing (grow or shrink) for the given area.
    ///
    /// This can be called by the UI thread to check if this [protocol::StatefulProtocol] should be sent off
    /// to some background thread/task to do the resizing and encoding, instead of rendering. The
    /// thread should then return the [protocol::StatefulProtocol] so that it can be rendered.
    fn needs_resize(&self, resize: &Resize, size: Size) -> Option<Size>;
}

/// Resizeable image widget that uses a [protocol::StatefulProtocol] state.
///
/// This stateful widget resizes the image at render time.
///
/// **Do not use it withou [`thread::ThreadProtocol`] in a reactive UI**. Rendering the widget
/// **will** block the UI thread if the image has not been resized by another thread.
///
/// ```rust
/// # use ratatui::Frame;
/// # use ratatui_image::{Resize, StatefulImage, protocol::{StatefulProtocol}};
/// struct App {
///     image_state: StatefulProtocol,
/// }
/// fn ui(f: &mut Frame<'_>, app: &mut App) {
///     let image = StatefulImage::default().resize(Resize::Crop(None));
///     f.render_stateful_widget(
///         image,
///         f.area(),
///         &mut app.image_state,
///     );
/// }
/// ```
pub struct StatefulImage<T>
where
    T: ResizeEncodeRender,
{
    resize: Resize,
    phantom: PhantomData<T>,
}

impl<T> Default for StatefulImage<T>
where
    T: ResizeEncodeRender,
{
    fn default() -> Self {
        Self::new()
    }
}
impl<T> StatefulImage<T>
where
    T: ResizeEncodeRender,
{
    pub const fn resize(self, resize: Resize) -> Self {
        Self { resize, ..self }
    }

    pub const fn new() -> Self {
        Self {
            resize: Resize::Fit(None),
            phantom: PhantomData,
        }
    }
}

impl<T> StatefulWidget for StatefulImage<T>
where
    T: ResizeEncodeRender,
{
    type State = T;
    fn render(self, area: Rect, buf: &mut Buffer, state: &mut Self::State) {
        if area.width == 0 || area.height == 0 {
            return;
        }

        state.resize_encode_render(&self.resize, area, buf);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{
        buffer::{Buffer, CellDiffOption},
        layout::Rect,
        widgets::{StatefulWidget, Widget},
    };
    use telepixel::picker::ProtocolType;

    use super::{FontSize, Image, Resize, StatefulImage, picker::Picker};

    fn picker(protocol_type: ProtocolType) -> Picker {
        Picker::new(FontSize::new(10, 20), protocol_type)
    }

    fn image() -> image::DynamicImage {
        image::DynamicImage::new_rgb8(40, 40)
    }

    /// Sixel is drawn through the first cell, and the others are not written, and the
    /// widget only draws if the image fits, unless clipping is allowed and the protocol can.
    #[test]
    fn image_renders_a_sixel_into_the_first_cell_and_skips_the_rest() {
        let proto = picker(ProtocolType::Sixel)
            .new_protocol(image(), (4, 2).into(), Resize::Fit(None))
            .unwrap();
        let size = proto.size();
        let area = Rect::new(2, 1, size.width, size.height);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 5));
        Image::new(&proto).render(area, &mut buf);

        assert!(buf[(2u16, 1u16)].symbol().starts_with("\x1bP"));
        assert!(matches!(
            buf[(2u16, 1u16)].diff_option,
            CellDiffOption::ForcedWidth(width) if width.get() == 1
        ));
        for y in 1..1 + size.height {
            for x in 2..2 + size.width {
                if (x, y) != (2, 1) {
                    assert_eq!(buf[(x, y)].diff_option, CellDiffOption::Skip, "{x},{y}");
                }
            }
        }
        // Outside of the image nothing is touched.
        assert_eq!(buf[(1u16, 1u16)], Buffer::empty(buf.area)[(1u16, 1u16)]);
    }

    #[test]
    fn image_does_not_render_if_it_does_not_fit_unless_clipping() {
        let proto = picker(ProtocolType::Kitty)
            .new_protocol(image(), (4, 2).into(), Resize::Fit(None))
            .unwrap();
        let small = Rect::new(0, 0, 4, 1);
        let empty = Buffer::empty(small);

        let mut buf = empty.clone();
        Image::new(&proto).render(small, &mut buf);
        assert_eq!(buf, empty);

        Image::new(&proto)
            .allow_clipping(true)
            .render(small, &mut buf);
        assert_ne!(buf, empty);
        assert_eq!(proto.needs_placeholder(small), None);

        let sixel = picker(ProtocolType::Sixel)
            .new_protocol(image(), (4, 2).into(), Resize::Fit(None))
            .unwrap();
        assert_eq!(sixel.needs_placeholder(small), Some(small));
    }

    #[test]
    fn stateful_image_resizes_to_the_area_and_renders() {
        let mut state = picker(ProtocolType::Halfblocks).new_resize_protocol(image());
        let area = Rect::new(0, 0, 6, 3);
        let mut buf = Buffer::empty(area);
        StatefulImage::default().render(area, &mut buf, &mut state);
        assert_ne!(buf, Buffer::empty(area));
        assert!(state.last_encoding_result().is_some_and(|r| r.is_ok()));
    }

    /// With `tokio`, the channel is tokio's, and the example shows that.
    #[cfg(not(feature = "tokio"))]
    #[test]
    fn thread_protocol_renders_after_the_worker_responded() {
        use super::thread::ThreadProtocol;

        let (tx_worker, rx_worker) = std::sync::mpsc::channel();
        let mut state = ThreadProtocol::new(
            tx_worker,
            Some(picker(ProtocolType::Halfblocks).new_resize_protocol(image())),
        );
        let area = Rect::new(0, 0, 6, 3);

        // The first render asks the worker to resize, and draws nothing.
        let mut buf = Buffer::empty(area);
        StatefulImage::default().render(area, &mut buf, &mut state);
        assert_eq!(buf, Buffer::empty(area));

        let request: super::thread::ResizeRequest = rx_worker.try_recv().unwrap();
        assert!(state.update_resized_protocol(request.resize_encode().unwrap()));

        StatefulImage::default().render(area, &mut buf, &mut state);
        assert_ne!(buf, Buffer::empty(area));
    }
}
