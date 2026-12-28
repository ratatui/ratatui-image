//! # Image widgets with multiple graphics protocol backends for [ratatui]
//!
//! **Unify terminal image rendering across Sixels, Kitty, and iTerm2 protocols.**
//!
//! [ratatui] is an immediate-mode TUI library.
//! ratatui-image tackles 3 general problems when rendering images with an immediate-mode TUI:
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
//!
//! [ratatui]: https://github.com/ratatui-org/ratatui
//! [sixel]: https://en.wikipedia.org/wiki/Sixel
//! [`render_stateful_widget`]: https://docs.rs/ratatui/latest/ratatui/terminal/struct.Frame.html#method.render_stateful_widget
use std::{
    cmp::{max, min},
    marker::PhantomData,
};

use image::{DynamicImage, Rgba};
use protocol::Protocol;
use ratatui::{
    buffer::Buffer,
    layout::{Rect, Size},
    widgets::{StatefulWidget, Widget},
};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub mod errors;
pub mod grid;
pub mod picker;
pub mod protocol;
pub mod sliced;
pub mod thread;
pub use image::imageops::FilterType;

type Result<T> = std::result::Result<T, errors::Errors>;

/// The terminal's font size in `(width, height)`
#[derive(Copy, Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub struct FontSize {
    pub width: u16,
    pub height: u16,
}

impl FontSize {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }
}

impl From<(u16, u16)> for FontSize {
    fn from((width, height): (u16, u16)) -> Self {
        Self::new(width, height)
    }
}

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

        self.image.render(area, buf);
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

#[derive(Debug, Clone)]
/// Resize accounting for terminal [`FontSize`].
///
/// Resizes images with [`FontSize`] grid boundaries.
///
/// # Sixel
///
/// A sixel image is drawn in bands of 6 pixels, and a terminal draws a whole last band, even if
/// the image has no data in it. If that band reached below the cells of the image, it could scroll
/// the screen or leave holes, depending on the terminal and on what is between it and the program,
/// like a terminal multiplexer. So for sixel, an image is never higher than the whole bands that
/// fit in its cells, which is up to 5 pixels less than the cells.
///
/// With [`Resize::Fit`] the whole image is made smaller, and with it narrower to keep its
/// proportions. With [`Resize::Crop`] and [`Resize::Scale`] the bottom of the image is cut off.
/// An image that does not reach the bottom of its cells is not changed. The other protocols are
/// not affected.
///
/// ```text
///  px  cells         sixel in 20px of cells
///
///   0  ┌──────────┐  ┌──────────────┐
///   1  │  row 0   │  │    band 0    │
///   2  │          │  │              │
///   3  │          │  │              │
///   4  │          │  │              │
///   5  │          │  │              │
///   6  │          │  ├──────────────┤
///   7  │          │  │    band 1    │
///   8  │          │  │              │
///   9  │          │  │              │
///  10  ├──────────┤  │              │
///  11  │  row 1   │  │              │
///  12  │          │  ├──────────────┤
///  13  │          │  │    band 2    │
///  14  │          │  │              │
///  15  │          │  │              │
///  16  │          │  │              │
///  17  │          │  │              │
///  18  │          │  └──────────────┘
///  19  │          │
///  20  └──────────┘
/// ```
pub enum Resize {
    /// Fit to a [`Size`].
    ///
    /// If the image width or height is smaller than the target size, the image will be resized
    /// maintaining proportions.
    ///
    /// The [FilterType] (re-exported from the [image] crate) defaults to [FilterType::Nearest].
    Fit(Option<FilterType>),
    /// Crop to size.
    ///
    /// If the width or height is smaller than the area, the image will be cropped.
    /// The behaviour is the same as using [`Image`] widget with the overhead of resizing,
    /// but some terminals might misbehave when overdrawing characters over graphics.
    /// For example, the sixel branch of Alacritty never draws text over a cell that is currently
    /// being rendered by some sixel sequence, not necessarily originating from the same cell.
    ///
    /// The [CropOptions] defaults to clipping the bottom and the right sides.
    Crop(Option<CropOptions>),
    /// Scale the image
    ///
    /// Same as `Resize::Fit` except it resizes the image even if the image is smaller than the render area
    Scale(Option<FilterType>),
}

impl Default for Resize {
    fn default() -> Self {
        Self::Fit(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Specifies which sides to be clipped when cropping an image.
pub struct CropOptions {
    /// If `true`, the top side should be clipped.
    pub clip_top: bool,
    /// If `true`, the left side should be clipped.
    pub clip_left: bool,
}

const DEFAULT_BACKGROUND: Rgba<u8> = Rgba([0, 0, 0, 0]);

impl Resize {
    /// Resize [`image::DynamicImage`] to fit into the [`Size`] or smaller.
    ///
    /// The image is composited onto `background_color` if it is padded to the size of the cells,
    /// and also if it is transparent. If the color is opaque, the result has no alpha channel.
    pub fn resize(
        &self,
        image: &DynamicImage,
        font_size: FontSize,
        size: Size,
        background_color: Option<Rgba<u8>>,
    ) -> DynamicImage {
        self.resize_bands(image, font_size, size, background_color, false)
    }

    /// Like [`Resize::resize`], but with `whole_bands` for a sixel image: it is not higher than
    /// the whole bands of 6 pixels that fit in `size`, see [`Resize::needs_resize`].
    pub(crate) fn resize_bands(
        &self,
        image: &DynamicImage,
        font_size: FontSize,
        size: Size,
        background_color: Option<Rgba<u8>>,
        whole_bands: bool,
    ) -> DynamicImage {
        let width = u32::from(size.width) * u32::from(font_size.width);
        let full_height = u32::from(size.height) * u32::from(font_size.height);

        if whole_bands {
            // The image is not padded to its cells, which would not be drawn anyway, and is not
            // higher than the whole bands that fit in them.
            let limit = fit_bands(full_height, true);
            let image = match self {
                // Scaled as for any other protocol, with the bottom cut off like Crop.
                Self::Scale(_) => {
                    let scaled = self.resize_pixels(image, width, full_height);
                    let height = scaled.height().min(limit);
                    scaled.crop_imm(0, 0, scaled.width(), height)
                }
                _ => self.resize_pixels(image, width, limit),
            };
            return protocol::composite_background(image, background_color);
        }

        // Resize/Crop/etc., fitting a multiple of font-size, but not necessarily the `size`.
        let mut image = self.resize_pixels(image, width, full_height);

        if image.width() != width || image.height() != full_height {
            image = protocol::overlay_on_color(
                &image,
                width,
                full_height,
                background_color.unwrap_or(DEFAULT_BACKGROUND),
            );
        } else {
            // No padding, but the image itself may be transparent.
            image = protocol::composite_background(image, background_color);
        }
        image
    }

    /// Calculate the [`Size`] for the [`DynamicImage`] for `available` size after resizing.
    pub fn size_for(&self, image: &DynamicImage, font_size: FontSize, available: Size) -> Size {
        self.size_for_bands(image, font_size, available, false)
    }

    /// Like [`Resize::size_for`], with `whole_bands` as in [`Resize::needs_resize`].
    pub(crate) fn size_for_bands(
        &self,
        image: &DynamicImage,
        font_size: FontSize,
        available: Size,
        whole_bands: bool,
    ) -> Size {
        let available_height = (available.height as u32) * (font_size.height as u32);
        // Scale is scaled as it would be without bands, and cut off after that.
        let height = match self {
            Self::Scale(_) => available_height,
            _ => fit_bands(available_height, whole_bands),
        };
        let (width, height) = self.needs_resize_pixels(
            image,
            (available.width as u32) * (font_size.width as u32),
            height,
        );
        Self::round_pixel_size_to_cells(width, height, font_size)
    }

    /// Calculate the "natural" [`Size`] needed to render the [`DynamicImage`] at the [`FontSize`],
    /// without any resizing.
    pub fn natural_size(image: &DynamicImage, font_size: FontSize) -> Size {
        Self::round_pixel_size_to_cells(image.width(), image.height(), font_size)
    }

    /// Check if [`image::DynamicImage`]'s "desired" fits into `target` and is different than `current`.
    ///
    /// The returned `Size` is the area the image needs to be resized to, depending on the resize
    /// type, or `None` if the image matches `target` perfectly at the [`FontSize`].
    ///
    /// With `whole_bands`, for a sixel image, the image must also not be higher than the whole
    /// bands of 6 pixels that fit in the area, because the terminal draws a whole last band, even
    /// if the image ends in the middle of it: that would draw below the cells of the image. An image
    /// that is too high is made to fit with the same [`Resize`] as always, so it is made smaller,
    /// not cut off. The area can then be narrower than without it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn needs_resize(
        &self,
        image: &DynamicImage,
        desired: Option<Size>,
        font_size: FontSize,
        current: Option<Size>,
        target: Size,
        force: bool,
        whole_bands: bool,
    ) -> Option<Size> {
        let desired = desired.unwrap_or_else(|| Self::natural_size(image, font_size));

        // A sixel image is drawn in whole bands, which must stay in the cells.
        let drawn_height = if whole_bands {
            image.height().div_ceil(6) * 6
        } else {
            image.height()
        };

        // Check if resize is needed at all.
        if !force
            && !matches!(self, &Resize::Scale(_))
            && desired.width <= target.width
            && desired.height <= target.height
            && drawn_height <= u32::from(desired.height) * u32::from(font_size.height)
            && (current.is_none() || current == Some(desired))
        {
            let width = u32::from(desired.width) * u32::from(font_size.width);
            let height = u32::from(desired.height) * u32::from(font_size.height);
            if image.width() == width || image.height() == height {
                return None;
            }
        }

        let rect = self.size_for_bands(image, font_size, target, whole_bands);
        debug_assert!(
            rect.width <= target.width,
            "needs_resize exceeds area width"
        );
        debug_assert!(
            rect.height <= target.height,
            "needs_resize exceeds area height"
        );
        if force || Some(rect) != current {
            return Some(rect);
        }
        None
    }

    fn resize_pixels(&self, image: &DynamicImage, width: u32, height: u32) -> DynamicImage {
        const DEFAULT_FILTER_TYPE: FilterType = FilterType::Nearest;
        const DEFAULT_CROP_OPTIONS: CropOptions = CropOptions {
            clip_top: false,
            clip_left: false,
        };
        match self {
            Self::Fit(filter_type) | Self::Scale(filter_type) => {
                image.resize(width, height, filter_type.unwrap_or(DEFAULT_FILTER_TYPE))
            }
            Self::Crop(options) => {
                let options = options.as_ref().unwrap_or(&DEFAULT_CROP_OPTIONS);
                let y = if options.clip_top {
                    image.height().saturating_sub(height)
                } else {
                    0
                };
                let x = if options.clip_left {
                    image.width().saturating_sub(width)
                } else {
                    0
                };
                image.crop_imm(x, y, width, height)
            }
        }
    }

    fn needs_resize_pixels(&self, image: &DynamicImage, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Fit(_) => fit_area_proportionally(
                image.width(),
                image.height(),
                min(width, image.width()),
                min(height, image.height()),
            ),

            Self::Crop(_) => (min(image.width(), width), min(image.height(), height)),
            Self::Scale(_) => fit_area_proportionally(image.width(), image.height(), width, height),
        }
    }

    /// Round an image pixel size to the nearest matching cell size, given a font size.
    fn round_pixel_size_to_cells(img_width: u32, img_height: u32, font_size: FontSize) -> Size {
        let width = (img_width as f32 / font_size.width as f32).ceil() as u16;
        let height = (img_height as f32 / font_size.height as f32).ceil() as u16;
        Size::new(width, height)
    }
}

/// The height in pixels of the whole bands of 6 pixels that fit in `height`, if `whole_bands`.
fn fit_bands(height: u32, whole_bands: bool) -> u32 {
    if whole_bands && height > 6 {
        height / 6 * 6
    } else {
        height
    }
}

/// Ripped from https://github.com/image-rs/image/blob/master/src/math/utils.rs#L12
/// Calculates the width and height an image should be resized to.
/// This preserves aspect ratio, and based on the `fill` parameter
/// will either fill the dimensions to fit inside the smaller constraint
/// (will overflow the specified bounds on one axis to preserve
/// aspect ratio), or will shrink so that both dimensions are
/// completely contained within the given `width` and `height`,
/// with empty space on one axis.
fn fit_area_proportionally(width: u32, height: u32, nwidth: u32, nheight: u32) -> (u32, u32) {
    let wratio = nwidth as f64 / width as f64;
    let hratio = nheight as f64 / height as f64;

    let ratio = f64::min(wratio, hratio);

    let nw = max((width as f64 * ratio).round() as u64, 1);
    let nh = max((height as f64 * ratio).round() as u64, 1);

    if nw > u64::from(u16::MAX) {
        let ratio = u16::MAX as f64 / width as f64;
        (u32::MAX, max((height as f64 * ratio).round() as u32, 1))
    } else if nh > u64::from(u16::MAX) {
        let ratio = u16::MAX as f64 / height as f64;
        (max((width as f64 * ratio).round() as u32, 1), u32::MAX)
    } else {
        (nw as u32, nh as u32)
    }
}

#[cfg(test)]
mod tests {
    use image::{ImageBuffer, Rgba};

    use super::*;

    const FONT_SIZE: FontSize = FontSize::new(10, 10);

    fn s(w: u16, h: u16) -> DynamicImage {
        let image: DynamicImage =
            ImageBuffer::from_pixel(w as _, h as _, Rgba::<u8>([255, 0, 0, 255])).into();
        image
    }

    fn r(w: u16, h: u16) -> Size {
        Size::new(w, h)
    }

    #[test]
    fn needs_resize_fit() {
        let resize = Resize::Fit(None);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 10),
            false,
            false,
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(101, 101),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 10),
            false,
            false,
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(80, 100),
            None,
            FONT_SIZE,
            Some(r(8, 10)),
            r(10, 10),
            false,
            false,
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(8, 10),
            false,
            false,
        );
        assert_eq!(Some(r(8, 8)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(10, 8),
            false,
            false,
        );
        assert_eq!(Some(r(8, 8)), to);

        let to = resize.needs_resize(
            &s(100, 50),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(4, 4),
            false,
            false,
        );
        assert_eq!(Some(r(4, 2)), to);

        let to = resize.needs_resize(
            &s(50, 100),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(4, 4),
            false,
            false,
        );
        assert_eq!(Some(r(2, 4)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(8, 8)),
            r(11, 11),
            false,
            false,
        );
        assert_eq!(Some(r(10, 10)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(11, 11),
            false,
            false,
        );
        assert_eq!(None, to);
    }

    #[test]
    fn needs_resize_whole_bands() {
        let resize = Resize::Fit(None);
        // A sixel image is drawn in whole bands of 6 pixels: 100 pixels are 102, which is
        // outside of the 10 cells of 10 pixels.
        let to = resize.needs_resize(&s(100, 100), None, FONT_SIZE, None, r(10, 10), false, false);
        assert_eq!(None, to);
        let to = resize.needs_resize(&s(100, 100), None, FONT_SIZE, None, r(10, 10), false, true);
        assert_eq!(Some(r(10, 10)), to);
        // 96 pixels are drawn as they are, 100 pixels are no more than the cells.
        let to = resize.needs_resize(&s(100, 96), None, FONT_SIZE, None, r(10, 10), false, true);
        assert_eq!(None, to);
        // The image does not reach the bottom of its cells, so it is not touched.
        let to = resize.needs_resize(&s(100, 51), None, FONT_SIZE, None, r(10, 10), false, true);
        assert_eq!(None, to);
        // A taller image is made smaller with the proportions it has, so it can be narrower.
        let to = resize.needs_resize(&s(102, 200), None, FONT_SIZE, None, r(10, 10), false, false);
        assert_eq!(Some(r(6, 10)), to);
        let to = resize.needs_resize(&s(102, 200), None, FONT_SIZE, None, r(10, 10), false, true);
        assert_eq!(Some(r(5, 10)), to);
    }

    #[test]
    fn resize_whole_bands_makes_the_image_smaller_and_does_not_cut_it() {
        let resize = Resize::Fit(None);
        let area = r(10, 10);
        let image = s(100, 100);

        let drawn = resize.resize_bands(&image, FONT_SIZE, area, None, true);
        // 100 pixels have 16 whole bands of 6, which are 96 pixels. The image is scaled to
        // 96x96, not cut off and not padded.
        assert_eq!((drawn.width(), drawn.height()), (96, 96));
        let drawn = drawn.to_rgba8();
        assert_eq!(drawn.get_pixel(0, 0)[3], 255);
        assert_eq!(drawn.get_pixel(95, 95)[3], 255);

        // Not a sixel: the image is as high as its cells.
        let drawn = resize.resize_bands(&image, FONT_SIZE, area, None, false);
        assert_eq!((drawn.width(), drawn.height()), (100, 100));
    }

    #[test]
    fn needs_resize_crop() {
        let resize = Resize::Crop(None);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 10),
            false,
            false,
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(80, 100),
            None,
            FONT_SIZE,
            Some(r(8, 10)),
            r(10, 10),
            false,
            false,
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(8, 10),
            false,
            false,
        );
        assert_eq!(Some(r(8, 10)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 8),
            false,
            false,
        );
        assert_eq!(Some(r(10, 8)), to);
    }
}
