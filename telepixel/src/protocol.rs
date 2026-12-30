//! Protocol backends for the widgets

use std::{
    collections::hash_map::DefaultHasher,
    fmt::Write,
    hash::{Hash, Hasher},
};

use image::{DynamicImage, ImageBuffer, Rgba, imageops};

use self::{
    halfblocks::Halfblocks,
    iterm2::{Iterm2, StatefulIterm2},
    kitty::{Kitty, StatefulKitty},
    sixel::{Sixel, StatefulSixel},
};
use crate::{FontSize, Rect, Resize, Result, Size, surface::Surface};

pub mod halfblocks;
pub mod iterm2;
pub mod kitty;
pub mod sixel;

pub(crate) trait ProtocolTrait: Send + Sync {
    /// Render the currently resized and encoded data to the surface.
    fn render(&self, area: Rect, surface: &mut dyn Surface);

    // Get the size of the image.
    fn size(&self) -> Size;
}

trait StatefulProtocolTrait: ProtocolTrait {
    /// Resize the image and encode it for rendering. The result should be stored statefully so
    /// that next call for the given area does not need to redo the work.
    ///
    /// This can be done in a background thread, and the result is stored in this [StatefulProtocol].
    fn resize_encode(&mut self, img: DynamicImage, size: Size) -> Result<()>;
}

/// A fixed-size image protocol.
///
/// The image is resized and encoded once, when it is created by [`crate::picker::Picker::new_protocol`].
/// Rendering it is cheap, and does not block.
#[derive(Clone)]
pub enum Protocol {
    Halfblocks(Halfblocks),
    Sixel(Sixel),
    Kitty(Kitty),
    ITerm2(Iterm2),
}

impl Protocol {
    /// Render the encoded image into the cells of `area` of the surface.
    ///
    /// Sixel and iTerm2 only render if the whole image fits into `area`, since they can not be
    /// cut off, and otherwise the surface would write other characters over the image. Kitty and
    /// halfblocks render as much of the image as fits.
    pub fn render(&self, area: Rect, surface: &mut dyn Surface) {
        let inner: &dyn ProtocolTrait = match self {
            Self::Halfblocks(halfblocks) => halfblocks,
            Self::Sixel(sixel) => sixel,
            Self::Kitty(kitty) => kitty,
            Self::ITerm2(iterm2) => iterm2,
        };
        inner.render(area, surface);
    }

    /// Get the size of the image in cells.
    pub fn size(&self) -> Size {
        let inner: &dyn ProtocolTrait = match self {
            Self::Halfblocks(halfblocks) => halfblocks,
            Self::Sixel(sixel) => sixel,
            Self::Kitty(kitty) => kitty,
            Self::ITerm2(iterm2) => iterm2,
        };
        inner.size()
    }

    /// Returns a placeholder area, if the image will not render into the given area, or `None`.
    ///
    /// The returned [`Rect`] is the area the image would cover, constrained by
    /// the size of `area` argument, if the image does not fit.
    ///
    /// Kitty and Halfblocks can always render partially, so they always return `None`.
    pub fn needs_placeholder(&self, area: Rect) -> Option<Rect> {
        let image_size = self.size();
        if area.width < image_size.width
            || area.height < image_size.height
                && (matches!(self, Self::Sixel(_)) || matches!(self, Self::Halfblocks(_)))
        {
            let mut placeholder_area = area;
            placeholder_area.width = placeholder_area.width.min(image_size.width);
            placeholder_area.height = placeholder_area.height.min(image_size.height);
            return Some(placeholder_area);
        }
        // Kitty and Halfblocks can render into a smaller area.
        None
    }
}

/// A stateful resizing image protocol.
///
/// It resizes and encodes the image again for any area that [`StatefulProtocol::needs_resize`]
/// reports. Resizing and encoding is slow, so it is split from rendering, which is what lets
/// [`crate::thread::ThreadProtocol`] do it in another thread.
pub struct StatefulProtocol {
    source: ImageSource,
    font_size: FontSize,
    hash: u64,
    protocol_type: StatefulProtocolType,
    last_encoding_result: Option<Result<()>>,
}

#[derive(Clone)]
pub enum StatefulProtocolType {
    Halfblocks(Halfblocks),
    Sixel(StatefulSixel),
    Kitty(StatefulKitty),
    ITerm2(StatefulIterm2),
}

impl StatefulProtocolType {
    fn inner_trait(&self) -> &dyn StatefulProtocolTrait {
        match self {
            Self::Halfblocks(halfblocks) => halfblocks,
            Self::Sixel(sixel) => sixel,
            Self::Kitty(kitty) => kitty,
            Self::ITerm2(iterm2) => iterm2,
        }
    }
    fn inner_trait_mut(&mut self) -> &mut dyn StatefulProtocolTrait {
        match self {
            Self::Halfblocks(halfblocks) => halfblocks,
            Self::Sixel(sixel) => sixel,
            Self::Kitty(kitty) => kitty,
            Self::ITerm2(iterm2) => iterm2,
        }
    }
}

impl StatefulProtocol {
    pub fn new(
        image: DynamicImage,
        font_size: FontSize,
        background_color: Option<Rgba<u8>>,
        protocol_type: StatefulProtocolType,
    ) -> Self {
        let source = ImageSource::new(image, font_size, background_color);
        Self {
            source,
            font_size,
            hash: u64::default(),
            protocol_type,
            last_encoding_result: None,
        }
    }

    /// Calculate the area that this image will ultimately render to, inside the given area.
    pub fn size_for(&self, resize: Resize, size: Size) -> Size {
        resize.size_for(&self.source.image, self.font_size, size)
    }

    pub fn protocol_type(&self) -> &StatefulProtocolType {
        &self.protocol_type
    }

    pub fn protocol_type_owned(self) -> StatefulProtocolType {
        self.protocol_type
    }

    /// This returns the latest Result returned when encoding, and none if there was no encoding since the last result read. It is encouraged but not required to handle it
    pub fn last_encoding_result(&mut self) -> Option<Result<()>> {
        self.last_encoding_result.take()
    }

    /// Get the background color that fills in when resizing.
    pub fn background_color(&self) -> Option<Rgba<u8>> {
        self.source.background_color
    }

    fn last_encoding_area(&self) -> Size {
        self.protocol_type.inner_trait().size()
    }
}

impl StatefulProtocol {
    /// Resize the image and encode it for rendering. The result is stored so that rendering, and
    /// the next call for the given area, does not need to redo the work.
    ///
    /// This can be done in a background thread, see [`crate::thread::ThreadProtocol`]. Check the
    /// result with [`StatefulProtocol::last_encoding_result`].
    pub fn resize_encode(&mut self, resize: &Resize, size: Size) {
        if size.width == 0 || size.height == 0 {
            return;
        }

        let img = resize.resize(
            &self.source.image,
            self.font_size,
            size,
            self.background_color(),
        );

        // TODO: save err in struct
        let result = self
            .protocol_type
            .inner_trait_mut()
            .resize_encode(img, size);

        if result.is_ok() {
            self.hash = self.source.hash
        }

        self.last_encoding_result = Some(result)
    }

    /// Render the currently resized and encoded data to the surface.
    pub fn render(&mut self, area: Rect, surface: &mut dyn Surface) {
        self.protocol_type.inner_trait_mut().render(area, surface);
    }

    /// Check if the current image state would need resizing (grow or shrink) for the given area.
    ///
    /// The returned size is the one to pass to [`StatefulProtocol::resize_encode`], or `None` if
    /// the image already is the right size for the area.
    pub fn needs_resize(&self, resize: &Resize, size: Size) -> Option<Size> {
        resize.needs_resize(
            &self.source.image,
            Some(self.source.desired),
            self.font_size,
            Some(self.last_encoding_area()),
            size,
            self.source.hash != self.hash,
        )
    }
}

#[derive(Clone)]
/// Image source for [`StatefulProtocol`]s
///
/// A `[StatefulProtocol]` needs to resize the ImageSource to its state when the available area
/// changes. A `[Protocol]` only needs it once.
///
/// # Examples
/// ```text
/// use image::{DynamicImage, ImageBuffer, Rgb};
/// use telepixel::ImageSource;
///
/// let image: ImageBuffer::from_pixel(300, 200, Rgb::<u8>([255, 0, 0])).into();
/// let source = ImageSource::new(image, "filename.png", (7, 14));
/// assert_eq!((43, 14), (source.rect.width, source.rect.height));
/// ```
///
struct ImageSource {
    /// The original image without resizing.
    pub image: DynamicImage,
    /// The area that the [`ImageSource::image`] covers, but not necessarily fills.
    pub desired: Size,
    /// TODO: document this; when image changes but it doesn't need a resize, force a render.
    pub hash: u64,
    /// The background color that should be used for padding or background when resizing.
    pub background_color: Option<Rgba<u8>>,
}

impl ImageSource {
    /// Create a new image source
    pub fn new(
        mut image: DynamicImage,
        font_size: FontSize,
        background_color: Option<Rgba<u8>>,
    ) -> ImageSource {
        let desired = Resize::round_pixel_size_to_cells(image.width(), image.height(), font_size);

        let mut state = DefaultHasher::new();
        image.as_bytes().hash(&mut state);
        let hash = state.finish();

        image = composite_background(image, background_color);

        ImageSource {
            image,
            desired,
            hash,
            background_color,
        }
    }
}

/// Draw the image onto a `width` by `height` canvas filled with `color`.
///
/// The result has no alpha channel if `color` is opaque, since then nothing can be transparent.
/// Otherwise the alpha channel is kept.
///
/// Whether an image has an alpha channel is what decides if the cells behind it must be erased,
/// see [`clear_area`], so whatever composites an image onto an opaque color must drop it.
pub(crate) fn overlay_on_color(
    image: &DynamicImage,
    width: u32,
    height: u32,
    color: Rgba<u8>,
) -> DynamicImage {
    let mut canvas: DynamicImage = ImageBuffer::from_pixel(width, height, color).into();
    imageops::overlay(&mut canvas, image, 0, 0);
    if color.0[3] == 255 {
        DynamicImage::ImageRgb8(canvas.to_rgb8())
    } else {
        canvas
    }
}

/// Composite the image onto the background color, unless that is not needed because the color is
/// absent or transparent, or the image has no alpha channel.
pub(crate) fn composite_background(
    image: DynamicImage,
    background_color: Option<Rgba<u8>>,
) -> DynamicImage {
    let Some(background_color) = background_color else {
        return image;
    };
    if background_color.0[3] == 0 || !image.color().has_alpha() {
        return image;
    }
    overlay_on_color(&image, image.width(), image.height(), background_color)
}

// Transparency needs explicit erasing of stale characters, or they stay behind the rendered
// image due to skipping of the following characters _in the terminal buffer_.
// DECERA does not work in WezTerm, however ECH and and cursor CUD and CUU do.
// For each line, erase `width` characters, then move back and place image.
//
// Not needed if the image has no alpha channel.
pub(crate) fn clear_area(data: &mut String, escape: &str, width: u16, height: u16) {
    if height == 1 {
        // If the image is a single row then we don't need to move the cursor around at all.
        write!(data, "{escape}[{width}X").unwrap();
    } else {
        for _ in 0..height {
            write!(data, "{escape}[{width}X{escape}[1B").unwrap();
        }
        write!(data, "{escape}[{height}A").unwrap();
    }
}
