//! # Terminal graphics for any TUI, or none
//!
//! **Unify terminal image rendering across Sixels, Kitty, and iTerm2 protocols.**
//!
//! telepixel does everything that is needed to show an image in a terminal, except drawing
//! it on a screen that a TUI library owns. That is left to the library, or to your program, which
//! only has to implement [`surface::Surface`]. The [ratatui-image] crate does so for [ratatui].
//!
//! It tackles 3 general problems:
//!
//! **Query the terminal for available graphics protocols and font-size**
//!
//! Some terminals may implement one or more graphics protocols, such as Sixels, or the iTerm2 or
//! Kitty graphics protocols.
//! Fallback to "halfblocks" which uses some unicode half-block characters with fore- and
//! background colors.
//!
//! If there is an actual graphics protocol available, it is necessary to know the font-size to
//! be able to map the image pixels to character cell area. The [`picker::Picker`] does all this
//! guessing.
//!
//! **Resize the image to the area of cells that it is going to cover**
//!
//! An image has to be a multiple of the font-size to cover cells exactly. [`Resize`] can fit,
//! crop or scale an image into an area, and tells how many cells that results in.
//!
//! **Encode the image for the protocol**
//!
//! The [`protocol::Protocol`] holds the image as data that a terminal understands: Sixel data,
//! Kitty data, iTerm2 base64 PNG data, or some kind of ASCII-art.
//!
//! Some protocols, like Sixels, are essentially "immediate-mode", but we still need to avoid the
//! TUI from overwriting the image area, even with blank characters.
//! Other protocols, like Kitty, are essentially stateful, but at least provide a way to re-render
//! an image that has been loaded, at a different or same position.
//! Since we have the font-size in pixels, we can precisely map the characters/cells/rows-columns
//! that will be covered by the image and skip drawing over the image.
//! So a protocol is rendered into a [`surface::Surface`], where it puts a [`surface::Cell`] in each
//! cell that the image covers.
//!
//! # Quick start
//!
//! ```rust
//! use telepixel::{Rect, Resize, picker::Picker, surface::CellGrid};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Should use `Picker::from_query_stdio()?` to get the font size and protocol,
//! // but we can't put that here because that would break doctests!
//! let picker = Picker::halfblocks();
//!
//! // Any image from the image crate, for example from `image::ImageReader::open(path)?.decode()?`.
//! let dyn_img = image::DynamicImage::new_rgb8(400, 300);
//!
//! // Transform the image data to Sixels, Kitty data, iTerm2 base64 PNG data, or some kind of
//! // ASCII-art, fitting into 40 columns and 20 rows of terminal cells.
//! let protocol = picker.new_protocol(dyn_img, (40, 20).into(), Resize::Fit(None))?;
//!
//! // The size is the area of cells that the image covers after fitting, which can be smaller.
//! let size = protocol.size();
//!
//! // Render it into some area of the surface, which is where the host program's screen is. This
//! // is cheap, since the image was encoded already, and can be done in every frame.
//! let area = Rect::new(0, 0, size.width, size.height);
//! let mut surface = CellGrid::new(area);
//! protocol.render(area, &mut surface);
//! # Ok(())
//! # }
//! ```
//!
//! # Which protocol type to use
//!
//! * [`protocol::Protocol`] is encoded once for a fixed size. It cannot possibly block rendering.
//! * [`protocol::StatefulProtocol`] adapts to an area that is only known when rendering, but
//!   resizing and encoding block: it must be offloaded to another thread or async task, which is
//!   what [`thread::ThreadProtocol`] is for.
//! * [`sliced::SlicedProtocol`] can be partially scrolled out of view at the top and bottom. It is
//!   as fast as a regular [`protocol::Protocol`] for most protocols, since it slices the already
//!   encoded data (or relies on the protocol's own slicing, like Kitty's).
//! * [`grid::GridProtocol`] can be cut off at any side, so it can also scroll horizontally. The
//!   price is that it is slower and uses more memory than [`sliced::SlicedProtocol`], except with
//!   Kitty, where both work the same way. Sixel is re-encoded for every visible region, and iTerm2
//!   is split into one image per cell.
//!
//! # Features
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
//!   `--no-default-features --features image-defaults`, or a variation thereof, which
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
//! * `tokio` whether to use tokio's `UnboundedSender` in [`thread::ThreadProtocol`].
//!
//! [ratatui]: https://github.com/ratatui-org/ratatui
//! [ratatui-image]: https://crates.io/crates/ratatui-image
use std::cmp::{max, min};

use image::{DynamicImage, Rgba};
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub mod errors;
pub mod geometry;
pub mod grid;
pub mod picker;
pub mod protocol;
pub mod sliced;
pub mod surface;
pub mod thread;
pub use geometry::{Rect, SignedPosition, Size};
pub use image::imageops::FilterType;
pub use picker::Picker;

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
#[derive(Debug, Clone)]
/// Resize accounting for terminal [`FontSize`].
///
/// Resizes images with [`FontSize`] grid boundaries.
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
    /// The behaviour is the same as rendering a [`protocol::Protocol`] that is too large, with the
    /// overhead of resizing, but some terminals might misbehave when overdrawing characters over
    /// graphics.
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
        let width = u32::from(size.width) * u32::from(font_size.width);
        let height = u32::from(size.height) * u32::from(font_size.height);

        // Resize/Crop/etc., fitting a multiple of font-size, but not necessarily the `size`.
        let mut image = self.resize_pixels(image, width, height);

        if image.width() != width || image.height() != height {
            image = protocol::overlay_on_color(
                &image,
                width,
                height,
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
        let (width, height) = self.needs_resize_pixels(
            image,
            (available.width as u32) * (font_size.width as u32),
            (available.height as u32) * (font_size.height as u32),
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
    pub(crate) fn needs_resize(
        &self,
        image: &DynamicImage,
        desired: Option<Size>,
        font_size: FontSize,
        current: Option<Size>,
        target: Size,
        force: bool,
    ) -> Option<Size> {
        let desired = desired.unwrap_or_else(|| Self::natural_size(image, font_size));

        // Check if resize is needed at all.
        if !force
            && !matches!(self, &Resize::Scale(_))
            && desired.width <= target.width
            && desired.height <= target.height
            && (current.is_none() || current == Some(desired))
        {
            let width = u32::from(desired.width) * u32::from(font_size.width);
            let height = u32::from(desired.height) * u32::from(font_size.height);
            if image.width() == width || image.height() == height {
                return None;
            }
        }

        let rect = self.size_for(image, font_size, target);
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
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(101, 101),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 10),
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
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(8, 10),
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
        );
        assert_eq!(Some(r(8, 8)), to);

        let to = resize.needs_resize(
            &s(100, 50),
            None,
            FONT_SIZE,
            Some(r(99, 99)),
            r(4, 4),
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
        );
        assert_eq!(Some(r(2, 4)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(8, 8)),
            r(11, 11),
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
        );
        assert_eq!(None, to);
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
        );
        assert_eq!(None, to);

        let to = resize.needs_resize(
            &s(80, 100),
            None,
            FONT_SIZE,
            Some(r(8, 10)),
            r(10, 10),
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
        );
        assert_eq!(Some(r(8, 10)), to);

        let to = resize.needs_resize(
            &s(100, 100),
            None,
            FONT_SIZE,
            Some(r(10, 10)),
            r(10, 8),
            false,
        );
        assert_eq!(Some(r(10, 8)), to);
    }
}
