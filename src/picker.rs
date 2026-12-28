//! Helper module to build a protocol, and swap protocols at runtime

#[cfg(not(windows))]
use std::os::fd::{AsFd, BorrowedFd};
use std::{
    io::{self},
    time::{Duration, Instant},
};

use crate::{
    FontSize, Resize, Result,
    errors::Errors,
    protocol::{
        Protocol, StatefulProtocol, StatefulProtocolType, composite_background,
        halfblocks::Halfblocks,
        iterm2::{Iterm2, Iterm2Options, StatefulIterm2},
        kitty::{Kitty, KittyOptions, StatefulKitty},
        sixel::{CursorAfterSixel, Sixel, SixelOptions, StatefulSixel},
    },
};
use cap_parser::{Parser, QueryStdioOptions, Response};
use image::{DynamicImage, Rgba};
use rand::random;
use ratatui::layout::Size;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub mod cap_parser;

#[derive(Debug, PartialEq, Clone)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub enum Capability {
    /// Reports supporting kitty graphics protocol.
    Kitty,
    /// Reports supporting sixel graphics protocol.
    Sixel,
    /// Reports supporting rectangular ops.
    RectangularOps,
    /// Reports supporting the iTerm2 image protocol, in its reply to Device Attributes 1.
    ///
    /// Only Bobcat does this. Other terminals that support the protocol are recognized by
    /// [`Capability::Iterm2CellSize`] instead.
    Iterm2,
    /// Reports being able to inflate a zlib-compressed kitty transmission
    /// (`o=z`).
    ///
    /// Only probed for, and so only ever present, when
    /// [`cap_parser::QueryStdioOptions::kitty_compression`] is set: it
    /// optimises for bandwidth at the cost of render latency, so it is off
    /// by default and you probably want it off. See that field's doc for
    /// when it's worth turning on.
    KittyCompression,
    /// Reports being able to read a kitty image transmitted as a POSIX shared memory object.
    ///
    /// Only probed for, and so only ever present, when
    /// [`cap_parser::QueryStdioOptions::kitty_shared_memory_object`] is set. It is reported only
    /// where the terminal answered the one-pixel probe object (`a=q`, `t=s`) with `OK`.
    KittySharedMemory,
    /// Font size in pixels.
    CellSize(u16, u16),
    /// iTerm2 font size in points with scale
    Iterm2CellSize(f64, f64, Option<f64>),
    /// The terminal queries are answered by tmux, so they have been repeated wrapped in tmux's
    /// passthrough escape.
    Tmux,
    /// Reports the terminal's default background color.
    ///
    /// Only present when [`cap_parser::QueryStdioOptions::terminal_background_color_osc`] is set.
    /// See there for how to use it with [`Picker::set_background_color`].
    Background(u8, u8, u8),
    /// The terminal's name and version, from XTVERSION, like
    /// `WezTerm 20240203-110809-5046fc22`.
    ///
    /// The format is up to the terminal. Some protocol choices are made based on it, such as not
    /// using kitty graphics in WezTerm, Konsole, contour and iTerm2, not using sixel or iTerm2
    /// images in Konsole, and not using kitty or iTerm2 images in Zellij.
    XtVersion(String),
    /// A reply that was not recognized as a response to the built-in queries, as received. See
    /// [`cap_parser::QueryStdioOptions::extra_queries`] on how to make custom queries and get the
    /// responses here.
    Unhandled(Vec<u8>),
}

const STDIN_READ_TIMEOUT_MILLIS: i32 = 2000;

/// Creates image protocols that fit the terminal.
///
/// Build one with [Picker::from_query_stdio], which asks the terminal what it supports and how
/// large a cell is, then call [Picker::new_protocol] or [Picker::new_resize_protocol].
///
/// # Configuration
///
/// Settings that depend on what the terminal supports are requested up front, with
/// [QueryStdioOptions] passed to [Picker::from_query_stdio_with_options]. For example, kitty's
/// compression and shared memory transmission. They only take effect if the terminal confirms
/// them.
///
/// Settings that work on any terminal are setters on the [Picker], and can be changed at any
/// time: [Picker::set_background_color], [Picker::set_clear_area], [Picker::set_sixel_overshoot]
/// and [Picker::set_kitty_alternate_ids]. The protocol is the one that was detected, and
/// [Picker::to_halfblocks] makes a copy that uses halfblocks instead.
///
/// # Transparency
///
/// Since the cells under an image are skipped when rendering, whatever was there before stays in
/// the terminal and would show through transparent pixels. Sixel and iTerm2 images that have an
/// alpha channel therefore erase the cells behind them first (see [ClearArea]).
///
/// Sixels only have binary transparency and look bad with it, so for them it is recommended to set
/// a background color with [Picker::set_background_color]: it composes the image over the
/// background color, removing any transparency, which also means that nothing needs to be erased.
/// You can query the background color with
/// [`QueryStdioOptions::terminal_background_color_osc`] and read it from the capabilities at
/// [`Capability::Background`] if the terminal supports it. The demo showcases exactly this.
///
/// [Picker::set_clear_area] can turn the erase off if the area is known to be clear, which is
/// intended for some special cases outside of typical TUI applications. It can also force it on as
/// a workaround for a terminal that needs it even for opaque images.
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub struct Picker {
    font_size: FontSize,
    protocol_type: ProtocolType,
    #[cfg_attr(feature = "serde", serde(with = "rgba"))]
    background_color: Option<Rgba<u8>>,
    pub(crate) is_tmux: bool,
    #[cfg_attr(feature = "serde", serde(default))]
    kitty_config: KittyConfig,
    #[cfg_attr(feature = "serde", serde(default))]
    clear_area: ClearArea,
    #[cfg_attr(feature = "serde", serde(default))]
    sixel_cursor: CursorAfterSixel,
    #[cfg_attr(feature = "serde", serde(default))]
    sixel_overshoot: bool,
}

/// Whether sixel and iTerm2 images erase the cells behind them first, see
/// [Picker::set_clear_area].
///
/// Erasing is done with the sequences `ECH`, `CUD` and `CUU`, which are part of the data of the
/// image, in front of the image sequence. It is only needed so that transparent pixels do not show
/// what was in the cells before: the buffer skips the cells under the image, so whatever the
/// terminal has there stays. Kitty and halfblocks never erase.
#[derive(PartialEq, Eq, Clone, Debug, Copy, Default)]
#[cfg_attr(
    feature = "serde",
    derive(Deserialize, Serialize),
    serde(rename_all = "lowercase")
)]
pub enum ClearArea {
    /// Always erase the cells behind the image, even if it is opaque.
    ///
    /// This is only a workaround, for a terminal or multiplexer that needs the erase, or for an
    /// inaccurate font size that leaves the image short of its cells. Please report it if you
    /// need it.
    Always,
    /// Erase the cells behind the image if it has an alpha channel. This is the default.
    ///
    /// Images are composited onto the [background color](Picker::set_background_color), which drops
    /// the alpha channel, so with a background color nothing is erased. Images that have no alpha
    /// channel to begin with, like JPEG, are not erased either.
    #[default]
    Alpha,
    /// Never erase the cells behind the image, only emit the image data, without the erase
    /// sequences.
    ///
    /// Only use this if the area is known to be clear, for example when appending to the output,
    /// or after clearing the terminal. Otherwise transparent pixels will show what was in the
    /// cells before.
    ///
    /// iTerm2 images also stop being sent with `doNotMoveCursor`, so the cursor moves past the
    /// image like it does for sixels, which suits appending to the output.
    Never,
}

impl ClearArea {
    /// Whether the cells behind this image need to be erased.
    pub(crate) fn needed(self, image: &DynamicImage) -> bool {
        match self {
            Self::Always => true,
            Self::Alpha => image.color().has_alpha(),
            Self::Never => false,
        }
    }
}

/// Kitty settings of a [Picker], the basis for the [KittyOptions] of each new image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize), serde(default))]
struct KittyConfig {
    /// Detected by query, see [KittyOptions::compress].
    compress: bool,
    /// Detected by query, see [KittyOptions::shared_memory].
    shared_memory: bool,
    /// Set by the user, see [KittyOptions::alternate_ids].
    alternate_ids: bool,
}

/// Serde-friendly protocol-type enum for [Picker].
#[derive(PartialEq, Eq, Clone, Debug, Copy)]
#[cfg_attr(
    feature = "serde",
    derive(Deserialize, Serialize),
    serde(rename_all = "lowercase")
)]
pub enum ProtocolType {
    Halfblocks,
    Sixel,
    Kitty,
    Iterm2,
}

/// Helper for building widgets
impl Picker {
    /// Query terminal stdio for graphics capabilities and font-size with some escape sequences.
    ///
    /// # Important
    ///
    /// Must be called before reading events from stdin.
    ///
    /// Sends several queries as escape sequences to stdout, reads back the terminal's reply from
    /// stdin. Common input reading like `ratatui::event::read()` (or e.g. crossterm's) also reads
    /// from stdin, so those get garbage input events and prevent [Picker] from parsing the reply.
    ///
    /// Use [Picker::from_query_stdio_with_options] to also get the detected [Capability]s.
    ///
    /// # Example
    /// ```rust
    /// use ratatui_image::picker::Picker;
    /// let mut picker = Picker::from_query_stdio();
    /// ```
    ///
    pub fn from_query_stdio() -> Result<Self> {
        Picker::from_query_stdio_with_options(QueryStdioOptions::default())
            .map(|(picker, _)| picker)
    }

    /// Like [Picker::from_query_stdio], but with extra options.
    ///
    /// See [QueryStdioOptions] for documentation of the exact options.
    ///
    /// Returns the [Capability]s that the terminal reported along with the [Picker], including
    /// the replies to [QueryStdioOptions::extra_queries].
    pub fn from_query_stdio_with_options(
        options: QueryStdioOptions,
    ) -> Result<(Self, Vec<Capability>)> {
        // Kitty SMO drop guard, unlinks the SMO file if not cleared by terminal.
        #[cfg(not(windows))]
        let _kitty_smo_drop_guard = options
            .kitty_shared_memory_object
            .as_ref()
            .map(|smo_filename| KittySmoProbeGuard(smo_filename.clone()));

        // Write and read to stdin to query protocol capabilities and font-size.
        //
        // Outside of tmux this is the one and only round. Inside tmux, the queries are answered by
        // tmux itself, or dropped, instead of reaching the terminal. But tmux can be recognized by
        // its answer to one of the queries, and in that case the queries are repeated, wrapped in
        // tmux's passthrough escape, so that the terminal gets them.
        let mut is_tmux = false;
        let mut result = query_with_timeout(false, &options);
        if let Ok((_, _, caps)) = &result
            && caps.contains(&Capability::Tmux)
        {
            is_tmux = true;
            enable_tmux_passthrough();
            result = query_with_timeout(true, &options).map(|(proto, font_size, mut caps)| {
                caps.push(Capability::Tmux);
                (proto, font_size, caps)
            });
        }

        match result {
            Ok((capability_proto, Some(font_size), caps)) => {
                // IO-based detection is authoritative; env-based hints are fallbacks
                // (env vars like KITTY_WINDOW_ID can be stale in tmux sessions).
                let protocol_type = capability_proto.unwrap_or(ProtocolType::Halfblocks);

                let kitty_config = KittyConfig {
                    compress: caps.contains(&Capability::KittyCompression),
                    shared_memory: caps.contains(&Capability::KittySharedMemory),
                    alternate_ids: false,
                };
                let picker = Self {
                    font_size,
                    background_color: None,
                    protocol_type,
                    is_tmux,
                    kitty_config,
                    clear_area: ClearArea::default(),
                    sixel_cursor: cursor_after_sixel(&caps),
                    sixel_overshoot: false,
                };
                Ok((picker, caps))
            }
            // The terminal did not answer the query, or it was not possible to get a font-size in
            // pixels.
            // There is no way to get the font-size from ioctl / tcgetattr with enough reliability.
            // Without font-size, we cannot proceed with any graphics protocol, except ASCII art.
            Ok((_, None, caps)) => Ok((Self::fallback(is_tmux), caps)),
            Err(Errors::NoCap | Errors::NoStdinResponse) => {
                Ok((Self::fallback(is_tmux), Vec::new()))
            }
            Err(err) => Err(err),
        }
    }

    /// Halfblocks picker for when the font-size could not be queried.
    fn fallback(is_tmux: bool) -> Self {
        let mut picker = DEFAULT_PICKER.clone();
        picker.is_tmux = is_tmux;
        // We can only allow ioctl tcgetwinsize for font-size for halfblocks, where it
        // doesn't matter if it's not precise. The font-size is only used to infer an
        // approximate mapping of pixels to ASCII art.
        #[cfg(not(windows))]
        if let Some(ioctl_fontsize) = font_size_fallback() {
            picker.font_size = ioctl_fontsize;
        }
        picker
    }

    /// Create a picker that is guaranteed to only work with Halfblocks.
    ///
    /// Nothing is queried, so tmux is not detected: [Picker::tmux_detected] is `false`. Use
    /// [Picker::from_query_stdio] instead if another protocol is going to be set later on.
    ///
    /// # Example
    /// ```rust
    /// use ratatui_image::picker::Picker;
    ///
    /// let mut picker = Picker::halfblocks();
    /// ```
    pub fn halfblocks() -> Self {
        // Nothing is queried here, so there is no way to detect tmux. Halfblocks are plain text,
        // which does not need to know.
        Self {
            font_size: FontSize::new(10, 20),
            background_color: None,
            protocol_type: ProtocolType::Halfblocks,
            is_tmux: false,
            kitty_config: KittyConfig::default(),
            clear_area: ClearArea::default(),
            sixel_cursor: CursorAfterSixel::default(),
            sixel_overshoot: false,
        }
    }

    /// Returns the current protocol type.
    pub fn protocol_type(&self) -> ProtocolType {
        self.protocol_type
    }

    /// Force a protocol type, for tests of a specific protocol without a terminal.
    #[cfg(test)]
    pub(crate) fn set_protocol_type(&mut self, protocol_type: ProtocolType) {
        self.protocol_type = protocol_type;
    }

    /// A copy of this picker that makes halfblocks, with the same font size and settings.
    ///
    /// Halfblocks work in any terminal, so this is a way to turn graphics off, for example for an
    /// option in the app. Unlike [Picker::halfblocks], the font size is the detected one. Keep the
    /// original around to switch back to.
    pub fn to_halfblocks(&self) -> Self {
        Self {
            protocol_type: ProtocolType::Halfblocks,
            ..self.clone()
        }
    }

    /// Returns the [FontSize] detected by [Picker::from_query_stdio].
    pub fn font_size(&self) -> FontSize {
        self.font_size
    }

    /// Whether the terminal query found this app to be running inside tmux, which answers one of
    /// the queries itself.
    ///
    /// Always `false` for [Picker::halfblocks], which queries nothing, and for a
    /// [Picker::from_query_stdio] where the terminal did not answer at all.
    pub fn tmux_detected(&self) -> bool {
        self.is_tmux
    }

    /// Set the background color, as an opaque RGB color. `None` is the default, transparent black.
    ///
    /// With any protocol, this is the fill for the padding around an image that is resized to fit
    /// an area. Images are also composited onto it, which replaces their transparency with the
    /// color.
    ///
    /// For sixels, this also fixes the look of images with an alpha channel, since sixels only have
    /// binary transparency. The image has to be composited onto the color that it is displayed on.
    ///
    /// Since the images are then opaque, sixel and iTerm2 do not erase the cells behind them by
    /// default, and emit only the image data, without the erase sequences (`ECH`, `CUD`, `CUU`).
    /// See [Picker::set_clear_area].
    ///
    /// Only images created after this call are affected.
    ///
    /// What color that is depends on the application and specific desired placement.
    /// For example, if the image is placed inside some block that already has a background color,
    /// also using that color as background would be desireable.
    /// If there is no specific background color around the image, it is possible to query the
    /// terminal for the default background color with
    /// [`QueryStdioOptions::terminal_background_color_osc`], the reply will be found in
    /// [`Capability::Background`].
    pub fn set_background_color(&mut self, background_color: Option<(u8, u8, u8)>) {
        self.background_color = background_color.map(|(r, g, b)| Rgba([r, g, b, 255]));
    }

    /// Set whether sixel and iTerm2 images erase the cells behind them first. The default is
    /// [`ClearArea::Alpha`]: only if the image has an alpha channel, which is not the case after
    /// [Picker::set_background_color]. Kitty and halfblocks never erase.
    ///
    /// [`ClearArea::Never`] makes the data of the images only the image sequence, which is for
    /// when the area is known to be clear anyway, regardless of any transparency.
    /// [`ClearArea::Always`] erases even opaque images.
    ///
    /// Only images created after this call are affected.
    pub fn set_clear_area(&mut self, clear_area: ClearArea) {
        self.clear_area = clear_area;
    }

    /// Sixel only: allow the last 6-pixel band to "overshoot" the cells it covers. Off by default.
    ///
    /// In no case will an image *visibly* render outside of the target [`ratatui::layout::Size`],
    /// but with overshoot, the last band is allowed to extend into a row below the area in terms of
    /// sixel data (but never actually rendering beyond the area).
    ///
    /// The behavior regarding cursor movement and clearing is not well defined, and terminals
    /// implement this with great variation.
    ///
    /// The tradeoff is that sixel images get allocated up to 5 pixels **less** height than the
    /// provided [`ratatui::layout::Size`]. With [`Resize::Fit`] the whole image is made smaller, and
    /// with [`Resize::Crop`] and [`Resize::Scale`] up to 5 pixels at the bottom are cut off.
    ///
    /// If "overshoot" is explicitly set to true, then sixel images are guaranteed the same height
    /// (and size, since [`Resize::Fit`]'s width is dependent on height) as the other protocols.
    ///
    /// Here is an example of a 20px tall source image, with a font height of 10px.
    /// A sixel image can be either 3 bands / 18px to ensure that no pixel data "touches" anything
    /// outside of 20px, or it can be 4 bands / 24px but with no data for the bottom 4 pixels of the
    /// last band.
    ///
    /// ```text
    ///  px  cells         default         overshoot=true
    ///
    ///   0  ┌──────────┐  ┌──────────────┐  ┌──────────────┐
    ///   1  │  row 0   │  │    band 0    │  │    band 0    │
    ///   2  │          │  │              │  │              │
    ///   3  │          │  │              │  │              │
    ///   4  │          │  │              │  │              │
    ///   5  │          │  │              │  │              │
    ///   6  │          │  ├──────────────┤  ├──────────────┤
    ///   7  │          │  │    band 1    │  │    band 1    │
    ///   8  │          │  │              │  │              │
    ///   9  │          │  │              │  │              │
    ///  10  ├──────────┤  │              │  │              │
    ///  11  │  row 1   │  │              │  │              │
    ///  12  │          │  ├──────────────┤  ├──────────────┤
    ///  13  │          │  │    band 2    │  │    band 2    │
    ///  14  │          │  │              │  │              │
    ///  15  │          │  │              │  │              │
    ///  16  │          │  │              │  │              │
    ///  17  │          │  │              │  │              │
    ///  18  │          │  └──────────────┘  ├──────────────┤
    ///  19  │          │                    │    band 3    │
    ///  20  └──────────┘                    │░░░░░░░░░░░░░░│
    ///  21                                  │░░ no data ░░░│
    ///  22                                  │░░░░░░░░░░░░░░│
    ///  23                                  │░░░░░░░░░░░░░░│
    ///  24                                  └──────────────┘
    /// ```
    ///
    /// Only images created after this call are affected.
    pub fn set_sixel_overshoot(&mut self, overshoot: bool) {
        self.sixel_overshoot = overshoot;
    }

    /// Whether sixel images can be drawn below their cells, see [`Picker::set_sixel_overshoot`].
    pub fn sixel_overshoot(&self) -> bool {
        self.sixel_overshoot
    }

    /// Kitty only: transmit a replacement image under a different ID than the displayed one.
    /// Off by default.
    ///
    /// Unlike [`QueryStdioOptions::kitty_compression`] and
    /// [`QueryStdioOptions::kitty_shared_memory_object`], this needs no support from the terminal,
    /// so it can be set at any time.
    ///
    /// When not using [`QueryStdioOptions::kitty_shared_memory_object`], and over a slow link, when
    /// an image is resized / re-encoded, the previous image may briefly disappear while the new
    /// image is being transmitted in base64 chunks.
    ///
    /// Using an alternate ID fixes this, ping-ponging between two IDs, at the cost of the
    /// terminal keeping a second copy of the image.
    ///
    /// Only images created after this call are affected.
    pub fn set_kitty_alternate_ids(&mut self, alternate_ids: bool) {
        self.kitty_config.alternate_ids = alternate_ids;
    }

    /// A random kitty ID. Alternating IDs flip the lowest bit, so then 1 would become 0, which is
    /// invalid.
    fn kitty_id(&self) -> u32 {
        random::<u32>().max(if self.kitty_config.alternate_ids {
            2
        } else {
            1
        })
    }

    fn kitty_options(&self) -> KittyOptions {
        KittyOptions {
            is_tmux: self.is_tmux,
            compress: self.kitty_config.compress,
            shared_memory: self.kitty_config.shared_memory,
            alternate_ids: self.kitty_config.alternate_ids,
        }
    }

    /// Returns a new protocol.
    ///
    /// The image must match the given area at the terminal's current font size.
    pub(crate) fn new_protocol_raw(&self, image: DynamicImage, size: Size) -> Result<Protocol> {
        let image = composite_background(image, self.background_color);
        match self.protocol_type {
            ProtocolType::Halfblocks => Ok(Protocol::Halfblocks(Halfblocks::new(image, size)?)),
            ProtocolType::Sixel => Ok(Protocol::Sixel(Sixel::with_options(
                image,
                size,
                self.sixel_options(),
            )?)),
            ProtocolType::Kitty => Ok(Protocol::Kitty(Kitty::new(
                image,
                size,
                self.kitty_id(),
                self.kitty_options(),
            )?)),
            ProtocolType::Iterm2 => Ok(Protocol::ITerm2(Iterm2::with_clear_area(
                image,
                size,
                self.is_tmux,
                self.clear_area,
            )?)),
        }
    }

    /// Returns a new protocol for [`crate::Image`] widgets that fits into the given size.
    pub fn new_protocol(
        &self,
        image: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<Protocol> {
        let (image, area) = self.resize_to_area(image, size, resize);
        self.new_protocol_raw(image, area)
    }

    /// Resizes the image as [`Picker::new_protocol`] does, returning the image together with the
    /// area it occupies, in cells.
    pub(crate) fn resize_to_area(
        &self,
        image: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> (DynamicImage, Size) {
        let desired =
            Resize::round_pixel_size_to_cells(image.width(), image.height(), self.font_size);
        // A sixel image is drawn in whole bands of 6 pixels, which must stay in its cells.
        let whole_bands = self.protocol_type == ProtocolType::Sixel && !self.sixel_overshoot;
        match resize.needs_resize(
            &image,
            Some(desired),
            self.font_size,
            None,
            size,
            false,
            whole_bands,
        ) {
            Some(area) => {
                let image = resize.resize_bands(
                    &image,
                    self.font_size,
                    area,
                    self.background_color,
                    whole_bands,
                );
                (image, area)
            }
            None => (image, desired),
        }
    }

    /// Composites the image onto the background color, if any.
    pub(crate) fn composite(&self, image: DynamicImage) -> DynamicImage {
        composite_background(image, self.background_color)
    }

    pub(crate) fn clear_mode(&self) -> ClearArea {
        self.clear_area
    }

    pub(crate) fn sixel_options(&self) -> SixelOptions {
        SixelOptions {
            is_tmux: self.is_tmux,
            clear_area: self.clear_area,
            cursor: self.sixel_cursor,
            overshoot: self.sixel_overshoot,
        }
    }

    /// Returns a new *stateful* protocol for [`crate::StatefulImage`] widgets.
    pub fn new_resize_protocol(&self, image: DynamicImage) -> StatefulProtocol {
        let protocol_type = match self.protocol_type {
            ProtocolType::Halfblocks => StatefulProtocolType::Halfblocks(Halfblocks::default()),
            ProtocolType::Sixel => {
                StatefulProtocolType::Sixel(StatefulSixel::new(self.sixel_options()))
            }
            ProtocolType::Kitty => StatefulProtocolType::Kitty(StatefulKitty::new(
                self.kitty_id(),
                self.kitty_options(),
            )),
            ProtocolType::Iterm2 => {
                StatefulProtocolType::ITerm2(StatefulIterm2::new(Iterm2Options {
                    is_tmux: self.is_tmux,
                    clear_area: self.clear_area,
                }))
            }
        };
        StatefulProtocol::new(image, self.font_size, self.background_color, protocol_type)
    }
}

static DEFAULT_PICKER: Picker = Picker {
    // This is completely arbitrary. For halfblocks, it doesn't have to be precise
    // since we're not rendering pixels. It should be roughly 1:2 ratio, and some
    // reasonable size.
    font_size: FontSize::new(10, 20),
    background_color: None,
    protocol_type: ProtocolType::Halfblocks,
    is_tmux: false,
    kitty_config: KittyConfig {
        compress: false,
        shared_memory: false,
        alternate_ids: false,
    },
    clear_area: ClearArea::Alpha,
    sixel_cursor: CursorAfterSixel::Unknown,
    sixel_overshoot: false,
};

/// tmux only forwards the escape sequences wrapped by `\x1bPtmux;` if this option is on.
fn enable_tmux_passthrough() {
    let _ = std::process::Command::new("tmux")
        .args(["set", "-p", "allow-passthrough", "on"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| child.wait()); // wait(), for the option to be set before the query.
}

#[cfg(not(windows))]
fn enable_raw_mode(stdin: BorrowedFd) -> Result<impl FnOnce() -> Result<()>> {
    use rustix::termios::{self, LocalModes, OptionalActions};

    let mut termios = termios::tcgetattr(stdin)?;
    let termios_original = termios.clone();

    // Disable canonical mode to read without waiting for Enter, disable echoing.
    termios.local_modes &= !LocalModes::ICANON;
    termios.local_modes &= !LocalModes::ECHO;
    termios::tcsetattr(stdin, OptionalActions::Drain, &termios)?;

    Ok(move || {
        Ok(termios::tcsetattr(
            stdin,
            OptionalActions::Now,
            &termios_original,
        )?)
    })
}

#[cfg(windows)]
fn enable_raw_mode() -> Result<impl FnOnce() -> Result<()>> {
    use windows::{
        Win32::{
            Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE},
            Storage::FileSystem::{
                self, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
            },
            System::Console::{
                self, CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
            },
        },
        core::PCWSTR,
    };

    let utf16: Vec<u16> = "CONIN$\0".encode_utf16().collect();
    let utf16_ptr: *const u16 = utf16.as_ptr();

    let in_handle = unsafe {
        FileSystem::CreateFileW(
            PCWSTR(utf16_ptr),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            HANDLE::default(),
        )
    }?;

    let mut original_in_mode = CONSOLE_MODE::default();
    unsafe { Console::GetConsoleMode(in_handle, &mut original_in_mode) }?;

    let requested_in_modes = !ENABLE_ECHO_INPUT & !ENABLE_LINE_INPUT & !ENABLE_PROCESSED_INPUT;
    let in_mode = original_in_mode & requested_in_modes;
    unsafe { Console::SetConsoleMode(in_handle, in_mode) }?;

    Ok(move || {
        unsafe { Console::SetConsoleMode(in_handle, original_in_mode) }?;
        Ok(())
    })
}

#[cfg(not(windows))]
fn font_size_fallback() -> Option<FontSize> {
    use rustix::termios::{self, Winsize};

    let winsize = termios::tcgetwinsize(io::stdout()).ok()?;
    let Winsize {
        ws_xpixel: x,
        ws_ypixel: y,
        ws_col: cols,
        ws_row: rows,
    } = winsize;
    if x == 0 || y == 0 || cols == 0 || rows == 0 {
        return None;
    }

    Some(FontSize::new(x / cols, y / rows))
}

/// Where the terminal that answered XTVERSION leaves the cursor after a sixel image. Inside tmux
/// this is the terminal underneath, if the query got through.
fn cursor_after_sixel(caps: &[Capability]) -> CursorAfterSixel {
    caps.iter()
        .find_map(|cap| match cap {
            Capability::XtVersion(name)
                if name.starts_with("foot(") || name.starts_with("XTerm(") =>
            {
                Some(CursorAfterSixel::LastRow)
            }
            _ => None,
        })
        .unwrap_or_default()
}

/// The blacklist, plus the protocols that are known to be broken in the terminal that answered
/// XTVERSION. Inside tmux this is the name of the terminal underneath, if the query got through.
fn blacklisted_by_terminal(
    responses: &[Response],
    blacklist_protocols: &[ProtocolType],
) -> Vec<ProtocolType> {
    let mut blacklist_protocols = blacklist_protocols.to_vec();
    for response in responses {
        if let Response::XtVersion(name) = response {
            if name.starts_with("Konsole ") {
                // Two bugs that prevent us from rendering sixels or iTerm2:
                // Erases unrelated images to the right: https://bugs.kde.org/show_bug.cgi?id=529857
                // Erases extra cell to the right: https://bugs.kde.org/show_bug.cgi?id=529742
                blacklist_protocols.push(ProtocolType::Sixel);
                blacklist_protocols.push(ProtocolType::Iterm2);
            }
            // Zellij answers XTVERSION itself, hiding the terminal underneath. It drops the Kitty
            // and iTerm2 image data but still passes the unicode placeholders through, which
            // leaves colored blocks. It only supports sixel.
            if name.starts_with("Zellij(") {
                blacklist_protocols.push(ProtocolType::Kitty);
                blacklist_protocols.push(ProtocolType::Iterm2);
            }
            // These terminals do implement Kitty, but not the unicode-placeholders part.
            // iTerm2 also answers the Kitty query (since 3.6), but has no unicode placeholders,
            // and its native iTerm2 protocol works.
            if name.starts_with("WezTerm ")
                || name.starts_with("Konsole ")
                || name.starts_with("contour ")
                || name.starts_with("iTerm2 ")
            {
                blacklist_protocols.push(ProtocolType::Kitty);
            }
        }
    }
    blacklist_protocols
}

fn interpret_parser_responses(
    responses: Vec<Response>,
    blacklist_protocols: &[ProtocolType],
) -> Result<(Option<ProtocolType>, Option<FontSize>, Vec<Capability>)> {
    if responses.is_empty() {
        return Err(Errors::NoCap);
    }

    let blacklist_protocols = &blacklisted_by_terminal(&responses, blacklist_protocols);

    let mut proto = None;
    let mut font_size = None;
    let mut iterm2_font_size = None;
    let mut capabilities = Vec::new();

    for response in responses {
        if let Some(capability) = match response {
            Response::Kitty => {
                if !blacklist_protocols.contains(&ProtocolType::Kitty) {
                    // The terminal-specific blacklist comes from XTVERSION, which is only known after the
                    // Kitty query was sent, so the terminal can still report Kitty as a capability.
                    proto = Some(ProtocolType::Kitty);
                }
                Some(Capability::Kitty)
            }
            Response::Sixel => {
                if proto.is_none() && !blacklist_protocols.contains(&ProtocolType::Sixel) {
                    // Only if kitty is not supported and not blacklisted.
                    proto = Some(ProtocolType::Sixel);
                }
                Some(Capability::Sixel)
            }
            Response::Iterm2CellSize {
                width,
                height,
                scale,
            } => {
                if proto != Some(ProtocolType::Kitty)
                    && !blacklist_protocols.contains(&ProtocolType::Iterm2)
                {
                    proto = Some(ProtocolType::Iterm2);
                    // Store this to settle the font pixel size specifically for the iTerm2 terminal only.
                    iterm2_font_size = Some((width, height, scale));
                }
                Some(Capability::Iterm2CellSize(width, height, scale))
            }
            Response::Iterm2 => {
                // Only bobcat replies with this under DA1, and it does not send ReportCellSize,
                // like other terminals that do support iTerm2 images, so we must use this as signal
                // for iTerm2 protocol support just for bobcat.
                if proto != Some(ProtocolType::Kitty)
                    && !blacklist_protocols.contains(&ProtocolType::Iterm2)
                {
                    proto = Some(ProtocolType::Iterm2);
                }
                Some(Capability::Iterm2)
            }
            Response::Tmux => Some(Capability::Tmux),
            Response::XtVersion(name) => Some(Capability::XtVersion(name)),
            Response::RectangularOps => Some(Capability::RectangularOps),
            Response::KittyCompression => Some(Capability::KittyCompression),
            Response::KittySharedMemory => Some(Capability::KittySharedMemory),
            Response::CellSize { width, height } => {
                font_size = Some(FontSize { width, height });
                Some(Capability::CellSize(width, height))
            }
            Response::Unhandled(raw) => Some(Capability::Unhandled(raw)),
            Response::Background { r, g, b } => Some(Capability::Background(r, g, b)),
            Response::Status => None,
        } {
            capabilities.push(capability);
        }
    }

    if let Some((width_p, height_p, scale)) = iterm2_font_size {
        // We must settle the font size *only* in iTerm2 terminal, because iTerm2 either does not
        // reply [16t font size, or replies but instead values in pixel units as specified, it replies in point size units rounded to integer.
        //
        // The latter is useless, except that we know it also replies to ReportCellSize with the
        // precise point size (and scale), so we can use this as a signal.
        //
        // All other terminals reply to [16t in pixel units, so they must not be matched here.
        if font_size.is_none()
            && let Some(scale) = scale
        {
            // Old iTerm2: No [16t, but has ReportCellSize with a scale.
            // Use ReportCellSize, calculate pixels from points with scale.
            font_size = fontsize_from_points(width_p, height_p, scale);
        } else if let Some(FontSize { width, height }) = font_size
            && scale == Some(2.0)
            && width_p.round() as u16 == width
            && height_p.round() as u16 == height
        {
            // Newer iTerm2: scale is 2.0 and [16t is ReportCellSize rounded to integers.
            // Use ReportCellSize.
            if let Some(device_font_size) = fontsize_from_points(width_p, height_p, 2.0) {
                font_size = Some(device_font_size);
            }
        }
    }
    Ok((proto, font_size, capabilities))
}

/// Convert a cell size in points to device pixels, rounding down so that images never overflow
/// the cell. `None` if either side is not a usable size: zero, negative, NaN, or overflowing.
fn fontsize_from_points(width_p: f64, height_p: f64, scale: f64) -> Option<FontSize> {
    // `as u16` saturates: negative and NaN become 0, too large and infinite become `u16::MAX`.
    let to_pixels = |points: f64| match (points * scale).floor() as u16 {
        0 | u16::MAX => None,
        pixels => Some(pixels),
    };
    Some(FontSize {
        width: to_pixels(width_p)?,
        height: to_pixels(height_p)?,
    })
}

fn query_with_timeout(
    is_tmux: bool,
    options: &QueryStdioOptions,
) -> Result<(Option<ProtocolType>, Option<FontSize>, Vec<Capability>)> {
    // Send several control sequences at once, see `cap_parser::query`:
    // `_Gi=...`: Kitty graphics support, and optionally its compression and shared memory.
    // `[c`: Capabilities including sixels, and iTerm2 images for Bobcat.
    // `[>c`: Only to detect tmux, which answers it itself. See `from_query_stdio_with_options`.
    // `[>q`: XTVERSION, to avoid Kitty in WezTerm and Konsole. See `blacklisted_by_terminal`.
    // `[16t`: Cell-size in pixels (perhaps we should also do `[14t`).
    // `]1337;ReportCellSize`: iTerm2 support, and its cell size in points with scale.
    // `]11;?`: Optionally, the background color.
    // `extra_queries`.
    // `[5n`: Device Status Report, implemented by all terminals, ensure that there is some
    // response and we don't hang reading forever.
    let timeout_ms = options.timeout_ms;

    #[cfg(not(windows))]
    {
        let (stdin, stdout) = options
            .stdio
            .as_ref()
            .map(|(stdin, stdout)| (stdin.as_fd(), stdout.as_fd()))
            .unwrap_or_else(|| (rustix::stdio::stdin(), rustix::stdio::stdout()));

        let disable_raw_mode = enable_raw_mode(stdin)?;
        let query = cap_parser::query(is_tmux, options);
        let responses = rustix::io::write(stdout, query.as_bytes())
            .map_err(Errors::from)
            .and_then(|_| poll_and_parse(stdin, timeout_ms));

        disable_raw_mode()?;
        interpret_parser_responses(responses?, &options.blacklist_protocols)
    }
    #[cfg(windows)]
    {
        use std::io::Write as _;
        let disable_raw_mode = enable_raw_mode()?;
        let query = cap_parser::query(is_tmux, options);
        let mut stdout = io::stdout();
        let responses = stdout
            .write_all(query.as_bytes())
            .and_then(|_| stdout.flush())
            .map_err(Errors::from)
            .and_then(|_| poll_and_parse(timeout_ms));

        disable_raw_mode()?;
        interpret_parser_responses(responses?, &options.blacklist_protocols)
    }
}

// The important thing is that stdin reading must work with any size.
const STDIN_READ_SIZE: usize = 64;

fn poll_and_parse(
    #[cfg(not(windows))] stdin: BorrowedFd,
    timeout_ms: i32,
) -> Result<Vec<Response>> {
    let mut parser = Parser::new();
    let mut responses = vec![];
    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Errors::NoStdinResponse);
        }
        // Don't let poll() overshoot the deadline, however unlikely.
        let timeout_ms = remaining.as_millis() as i32;

        let mut charbuf: [u8; STDIN_READ_SIZE] = [0; STDIN_READ_SIZE];
        #[cfg(not(windows))]
        let read_count = poll_stdin(stdin, timeout_ms, &mut charbuf)?;
        #[cfg(windows)]
        let read_count = poll_stdin(timeout_ms, &mut charbuf)?;
        for ch in charbuf.iter().take(read_count) {
            let mut more_caps = parser.push(*ch);
            match more_caps[..] {
                [Response::Status] => return Ok(responses),
                _ => responses.append(&mut more_caps),
            }
        }
    }
}

#[cfg(feature = "serde")]
mod rgba {
    use image::Rgba;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S>(color: &Option<Rgba<u8>>, s: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        color.map(|c| c.0).serialize(s)
    }

    pub fn deserialize<'de, D>(d: D) -> Result<Option<Rgba<u8>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Ok(Option::deserialize(d)?.map(Rgba))
    }
}

#[cfg(not(windows))]
struct KittySmoProbeGuard(String);
#[cfg(not(windows))]
impl Drop for KittySmoProbeGuard {
    fn drop(&mut self) {
        let _ = rustix::shm::unlink(self.0.as_str());
    }
}

#[cfg(not(windows))]
fn poll_stdin(
    stdin_fd: BorrowedFd,
    timeout_ms: i32,
    charbuf: &mut [u8; STDIN_READ_SIZE],
) -> Result<usize> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::read;
    let timeout = Timespec {
        tv_sec: (timeout_ms / 1000).into(),
        tv_nsec: (timeout_ms % 1000 * 1_000_000).into(),
    };
    let mut pollfds = [PollFd::new(&stdin_fd, PollFlags::IN)];
    let ready = poll(&mut pollfds, Some(&timeout)).map_err(|_| Errors::NoStdinResponse)?;
    if ready == 0 {
        return Err(Errors::NoStdinResponse);
    }

    let revents = pollfds[0].revents();

    // https://man7.org/linux/man-pages/man2/poll.2.html
    // POLLIN - There is data to read.
    // POLLHUP - Hung up but there may still be data to read.
    // The remaining events mean that something's wrong.
    let readable = revents == PollFlags::IN || revents == (PollFlags::IN | PollFlags::HUP);

    if !readable {
        return Err(Errors::NoStdinResponse);
    }

    // Important to use rustix::io::read and not std::io::read, which can do its userspace
    // buffering, where poll() would return 0 on next read.
    Ok(read(stdin_fd, charbuf)?)
}

#[cfg(windows)]
fn poll_stdin(timeout_ms: i32, charbuf: &mut [u8; STDIN_READ_SIZE]) -> Result<usize> {
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{INPUT_RECORD, KEY_EVENT, ReadConsoleInputA};
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::PCWSTR;

    let utf16: Vec<u16> = "CONIN$\0".encode_utf16().collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(utf16.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )?
    };

    let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);

    loop {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        if remaining == 0 {
            return Err(Errors::NoStdinResponse);
        }
        if unsafe { WaitForSingleObject(handle, remaining) } == WAIT_TIMEOUT {
            return Err(Errors::NoStdinResponse);
        }
        let mut record = INPUT_RECORD::default();
        let mut count = 0u32;
        unsafe { ReadConsoleInputA(handle, std::slice::from_mut(&mut record), &mut count)? };
        if count == 0 {
            continue;
        }
        if record.EventType as u32 == KEY_EVENT
            && unsafe { record.Event.KeyEvent.bKeyDown.as_bool() }
        {
            charbuf[0] = unsafe { record.Event.KeyEvent.uChar.AsciiChar as u8 };
            return Ok(1);
        }
        // Non-key event or key-up: discard and loop with remaining timeout.
    }
}

#[cfg(test)]
mod tests {
    use crate::picker::cursor_after_sixel;
    use std::assert_eq;

    use crate::protocol::kitty::KittyOptions;
    use crate::protocol::sixel::CursorAfterSixel;
    #[cfg(not(windows))]
    use std::os::fd::OwnedFd;

    use crate::ResizeEncodeRender;
    use crate::{
        FontSize, Resize,
        picker::{
            Capability, ClearArea, KittyConfig, Picker, ProtocolType, cap_parser::QueryStdioOptions,
        },
        protocol::Protocol,
    };
    use image::DynamicImage;
    use ratatui::{
        buffer::Buffer,
        layout::{Rect, Size},
    };

    use super::{cap_parser::Response, interpret_parser_responses};

    /// Exercises the probe end to end: `cap_parser::query` writes a real object and
    /// names it in the escape, and `KittySmoProbeGuard` — which `Picker` uses to
    /// wrap the probe while waiting for replies — must clean it up on drop. The
    /// object has to actually exist while the guard is alive and actually be gone
    /// once it drops, not just the string plumbing between the two.
    #[test]
    #[cfg(not(windows))]
    fn test_shm_probe_round_trips() {
        use crate::picker::KittySmoProbeGuard;

        let name =
            QueryStdioOptions::probe_kitty_smo().expect("this platform writes shared memory");

        // cap_parser::query is what actually writes the SHM object with that name.
        let _ = super::cap_parser::query(
            false,
            &QueryStdioOptions {
                kitty_shared_memory_object: Some(name.clone()),
                ..Default::default()
            },
        );
        let _guard = KittySmoProbeGuard(name.clone());

        let fd = rustix::shm::open(
            name.as_str(),
            rustix::shm::OFlags::RDONLY,
            rustix::fs::Mode::empty(),
        )
        .expect("the object exists before the guard has dropped");
        // At least the one RGBA pixel `f=32,s=1,v=1` promises, since a terminal
        // rejects an object smaller than `s * v * bpp`. Not exactly: macOS rounds
        // a shared memory object up to a page, so this reads 16384 there and 4 on
        // Linux, and only the floor is a portable claim.
        let size = rustix::fs::fstat(&fd).expect("stat the object").st_size;
        assert!(
            size >= 4,
            "the probe object holds one RGBA pixel, got {size}"
        );
        drop(fd);

        drop(_guard);
        assert!(
            rustix::shm::open(
                name.as_str(),
                rustix::shm::OFlags::RDONLY,
                rustix::fs::Mode::empty(),
            )
            .is_err(),
            "the guard leaves nothing behind for a terminal that never read it"
        );
    }

    #[cfg(not(windows))]
    fn pty() -> (OwnedFd, OwnedFd) {
        use rustix::fs::{Mode, OFlags, open};
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("open a pty");
        grantpt(&master).expect("grant the pty");
        unlockpt(&master).expect("unlock the pty");
        let name = ptsname(&master, Vec::new()).expect("name the pty");
        let slave = open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY,
            Mode::empty(),
        )
        .expect("open the pty slave");
        (master, slave)
    }

    #[cfg(not(windows))]
    fn stdio(slave: &OwnedFd) -> Option<(OwnedFd, OwnedFd)> {
        Some((slave.try_clone().unwrap(), slave.try_clone().unwrap()))
    }

    #[test]
    #[cfg(not(windows))]
    fn test_query_timeout_restores_terminal() {
        use rustix::termios::{LocalModes, tcgetattr};

        use crate::errors::Errors;

        let (_master, slave) = pty();
        let modes = LocalModes::ICANON | LocalModes::ECHO;
        assert!(tcgetattr(&slave).unwrap().local_modes.contains(modes));

        let options = QueryStdioOptions {
            timeout_ms: 1,
            stdio: stdio(&slave),
            kitty_shared_memory_object: None,
            ..Default::default()
        };
        let result = super::query_with_timeout(false, &options);

        assert!(matches!(result, Err(Errors::NoStdinResponse)));
        assert!(tcgetattr(&slave).unwrap().local_modes.contains(modes));
    }

    /// A fake tmux on the other end of a pty: it answers the plain query by itself, as tmux does
    /// (DA2 and status, nothing else), and only answers the query for the terminal once it comes
    /// wrapped in tmux's passthrough escape.
    #[test]
    #[cfg(not(windows))]
    fn test_query_repeats_wrapped_inside_tmux() {
        use rustix::io::{read, write};

        let (master, slave) = pty();
        let fake_tmux = std::thread::spawn(move || {
            let mut received = String::new();
            let mut round = |reply: &str, end: &str| {
                let mut buf = [0u8; 1024];
                let mut data = String::new();
                while !data.ends_with(end) {
                    let n = read(&master, &mut buf).expect("read the query");
                    data.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
                write(&master, reply.as_bytes()).expect("write the reply");
                received.push_str(&data);
                data
            };
            let plain = round("\x1b[>84;0;0c\x1bP>|tmux 3.5a\x1b\\\x1b[0n", "\x1b[5n");
            // The terminal underneath is WezTerm, which has a Kitty reply that must not be used.
            let wrapped = round(
                "\x1b_Gi=31;OK\x1b\\\x1b[?62;4c\x1bP>|WezTerm 20240203\x1b\\\x1b[6;20;10t\x1b[0n",
                "\x1b[5n\x1b\\",
            );
            // The master must outlive the query, or the slave reads EIO.
            (plain, wrapped, master)
        });

        let options = QueryStdioOptions {
            timeout_ms: 5000,
            stdio: stdio(&slave),
            ..Default::default()
        };
        let (picker, caps) = Picker::from_query_stdio_with_options(options).unwrap();
        let (plain, wrapped, _master) = fake_tmux.join().unwrap();

        assert!(plain.contains("\x1b[>c"), "{plain:?}");
        assert!(plain.contains("\x1b[>q"), "{plain:?}");
        assert!(!plain.contains("\x1bPtmux;"), "{plain:?}");
        assert!(wrapped.starts_with("\x1bPtmux;"), "{wrapped:?}");
        assert!(!wrapped.contains("\x1b\x1b[>c"), "{wrapped:?}");
        assert!(wrapped.contains("\x1b\x1b[>q"), "{wrapped:?}");
        assert!(picker.tmux_detected());
        assert!(caps.contains(&Capability::Tmux));
        assert_eq!(picker.protocol_type(), ProtocolType::Sixel);
        assert_eq!(
            (picker.font_size().width, picker.font_size().height),
            (10, 20)
        );
    }

    /// Outside tmux there is one round only, even though DA2 is answered by any terminal.
    #[test]
    #[cfg(not(windows))]
    fn test_query_is_not_repeated_outside_tmux() {
        use rustix::io::{read, write};

        let (master, slave) = pty();
        let terminal = std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            let mut data = String::new();
            while !data.ends_with("\x1b[5n") {
                let n = read(&master, &mut buf).expect("read the query");
                data.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            // DA1 with sixel, DA2 as sent by any terminal, then the rest.
            write(
                &master,
                "\x1b[?62;4c\x1b[>1;4000;44c\x1b[6;20;10t\x1b[0n".as_bytes(),
            )
            .expect("write the reply");
            // The master must outlive the query, or the slave reads EIO.
            (data, master)
        });

        let options = QueryStdioOptions {
            timeout_ms: 5000,
            stdio: stdio(&slave),
            ..Default::default()
        };
        let (picker, caps) = Picker::from_query_stdio_with_options(options).unwrap();
        let (data, _master) = terminal.join().unwrap();

        assert!(!data.contains("\x1bPtmux;"), "{data:?}");
        assert!(!picker.tmux_detected());
        assert!(!caps.contains(&Capability::Tmux));
        assert_eq!(picker.protocol_type(), ProtocolType::Sixel);
        assert_eq!(
            (picker.font_size().width, picker.font_size().height),
            (10, 20)
        );
    }

    /// The data of a new sixel or iTerm2 image that fits exactly into 2x2 cells, of 8x18 pixels
    /// like those of a sixel, which are made of bands of 6 pixels.
    fn encoded(
        protocol_type: ProtocolType,
        background: Option<(u8, u8, u8)>,
        clear_area: ClearArea,
        image: DynamicImage,
    ) -> String {
        let mut picker = Picker {
            font_size: FontSize::new(8, 18),
            protocol_type,
            background_color: None,
            is_tmux: false,
            kitty_config: KittyConfig::default(),
            clear_area: ClearArea::default(),
            sixel_cursor: CursorAfterSixel::default(),
            sixel_overshoot: false,
        };
        picker.set_background_color(background);
        picker.set_clear_area(clear_area);
        match picker
            .new_protocol(image, Size::new(2, 2), Resize::Fit(None))
            .unwrap()
        {
            Protocol::Sixel(p) => p.data,
            Protocol::ITerm2(p) => p.data,
            _ => unreachable!(),
        }
    }

    /// Whether the data erases the cells before it draws the image. The cursor sequences after
    /// the image are no erase.
    fn erases(data: &str) -> bool {
        let image = data.find("\x1bP").or(data.find("\x1b]1337")).unwrap();
        data[..image].contains('X')
    }

    /// The dimensions that the image has after resizing in a size of 10x10 cells of 10x10 pixels,
    /// for each protocol.
    ///
    /// Sixel images are drawn in whole bands of 6 pixels, so they can not be higher than 96 pixels
    /// here: Fit makes the whole image smaller, and Crop and Scale cut off the bottom, to be the
    /// same as Crop for all the protocols. The other protocols use all of the 100 pixels.
    #[test]
    fn test_resized_dimensions_of_a_100x100_image_in_10x10_cells_of_10x10_pixels() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([255, 0, 0, 255]),
        ));
        let size = Size::new(10, 10);
        for (protocol_type, fit, crop, scale) in [
            (ProtocolType::Sixel, (96, 96), (100, 96), (100, 96)),
            (ProtocolType::Iterm2, (100, 100), (100, 100), (100, 100)),
            (ProtocolType::Kitty, (100, 100), (100, 100), (100, 100)),
            (ProtocolType::Halfblocks, (100, 100), (100, 100), (100, 100)),
        ] {
            let mut picker = Picker::halfblocks();
            picker.font_size = FontSize::new(10, 10);
            picker.protocol_type = protocol_type;
            for (resize, expected) in [
                (Resize::Fit(None), fit),
                (Resize::Crop(None), crop),
                (Resize::Scale(None), scale),
            ] {
                let (resized, area) = picker.resize_to_area(image.clone(), size, resize.clone());
                assert_eq!(
                    (resized.width(), resized.height()),
                    expected,
                    "{protocol_type:?} {resize:?}"
                );
                assert_eq!(area, size, "{protocol_type:?} {resize:?}");
            }
        }
    }

    #[test]
    fn test_clear_only_if_transparent() {
        let transparent = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            36,
            image::Rgba([255, 0, 0, 0]),
        ));
        let opaque =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 36, image::Rgb([0, 255, 0])));
        for protocol_type in [ProtocolType::Sixel, ProtocolType::Iterm2] {
            let data = encoded(
                protocol_type,
                None,
                ClearArea::default(),
                transparent.clone(),
            );
            assert!(data.starts_with("\x1b[2X"), "{protocol_type:?}");

            // With a background color the image is composited, and only the image remains.
            let data = encoded(
                protocol_type,
                Some((1, 2, 3)),
                ClearArea::default(),
                transparent.clone(),
            );
            assert!(!erases(&data), "{protocol_type:?}");
            assert!(data.starts_with("\x1bP") || data.starts_with("\x1b]1337"));

            let data = encoded(protocol_type, None, ClearArea::default(), opaque.clone());
            assert!(!erases(&data), "{protocol_type:?}");
        }
    }

    #[test]
    fn test_alpha_is_dropped_only_by_an_opaque_background() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            32,
            image::Rgba([255, 0, 0, 100]),
        ));
        let has_alpha = |background: Option<image::Rgba<u8>>, size: Size| {
            let resized = Resize::Fit(None).resize(&image, FontSize::new(8, 16), size, background);
            let composited = crate::protocol::composite_background(resized, background);
            composited.color().has_alpha()
        };
        let opaque = Some(image::Rgba([1, 2, 3, 255]));
        let translucent = Some(image::Rgba([1, 2, 3, 128]));
        // Exact fit and padded.
        for size in [Size::new(2, 2), Size::new(4, 4)] {
            assert!(has_alpha(None, size));
            assert!(has_alpha(translucent, size));
            assert!(!has_alpha(opaque, size));
        }
    }

    #[test]
    fn test_clear_area_modes() {
        let transparent = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            36,
            image::Rgba([255, 0, 0, 0]),
        ));
        let opaque =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 36, image::Rgb([0, 255, 0])));
        for protocol_type in [ProtocolType::Sixel, ProtocolType::Iterm2] {
            for (mode, image, background, clears) in [
                (ClearArea::Always, &opaque, None, true),
                (ClearArea::Always, &transparent, Some((1, 2, 3)), true),
                (ClearArea::Alpha, &opaque, None, false),
                (ClearArea::Alpha, &transparent, None, true),
                (ClearArea::Alpha, &transparent, Some((1, 2, 3)), false),
                (ClearArea::Never, &opaque, None, false),
                (ClearArea::Never, &transparent, None, false),
            ] {
                let data = encoded(protocol_type, background, mode, image.clone());
                assert_eq!(
                    erases(&data),
                    clears,
                    "{protocol_type:?} {mode:?} {background:?}"
                );
            }
        }
    }

    #[test]
    fn test_iterm2_moves_the_cursor_only_if_never_clearing() {
        let image =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(16, 32, image::Rgb([0, 255, 0])));
        for (mode, fixed) in [
            (ClearArea::Always, true),
            (ClearArea::Alpha, true),
            (ClearArea::Never, false),
        ] {
            let data = encoded(ProtocolType::Iterm2, None, mode, image.clone());
            assert_eq!(data.contains("doNotMoveCursor=1"), fixed, "{mode:?}");
        }
    }

    #[test]
    fn test_clear_area_mode_reaches_the_stateful_protocol() {
        let transparent = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            32,
            image::Rgba([255, 0, 0, 0]),
        ));
        let mut picker = Picker::halfblocks();
        picker.set_protocol_type(ProtocolType::Sixel);
        for (mode, clears) in [
            (ClearArea::Always, true),
            (ClearArea::Alpha, true),
            (ClearArea::Never, false),
        ] {
            picker.set_clear_area(mode);
            let mut protocol = picker.new_resize_protocol(transparent.clone());
            protocol.resize_encode(&Resize::Fit(None), Size::new(2, 2));
            // What is written into the first cell begins with the erase sequences, or else with
            // the sixel itself.
            let mut buf = Buffer::empty(Rect::new(0, 0, 2, 2));
            protocol.render(Rect::new(0, 0, 2, 2), &mut buf);
            assert_eq!(
                buf[(0u16, 0u16)].symbol().starts_with("\x1b["),
                clears,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn test_no_clear_if_resized_to_exact_fit() {
        // 4x4 cells of image, resized down to exactly 2x2 cells: no padding needed.
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            32,
            64,
            image::Rgba([255, 0, 0, 0]),
        ));
        for protocol_type in [ProtocolType::Sixel, ProtocolType::Iterm2] {
            let data = encoded(
                protocol_type,
                Some((1, 2, 3)),
                ClearArea::default(),
                image.clone(),
            );
            assert!(!erases(&data), "{protocol_type:?}");
            let data = encoded(protocol_type, None, ClearArea::default(), image.clone());
            assert!(data.starts_with("\x1b[2X"), "{protocol_type:?}");
        }
    }

    #[test]
    fn test_to_halfblocks_keeps_the_rest_of_the_picker() {
        let mut picker = Picker {
            font_size: FontSize::new(9, 18),
            protocol_type: ProtocolType::Kitty,
            background_color: None,
            is_tmux: true,
            kitty_config: KittyConfig::default(),
            clear_area: ClearArea::default(),
            sixel_cursor: CursorAfterSixel::default(),
            sixel_overshoot: false,
        };
        picker.set_background_color(Some((1, 2, 3)));

        let halfblocks = picker.to_halfblocks();
        assert_eq!(halfblocks.protocol_type(), ProtocolType::Halfblocks);
        assert_eq!(
            (halfblocks.font_size().width, halfblocks.font_size().height),
            (9, 18)
        );
        assert!(halfblocks.tmux_detected());
        assert_eq!(halfblocks.background_color, picker.background_color);
        // The original is untouched.
        assert_eq!(picker.protocol_type(), ProtocolType::Kitty);
    }

    #[test]
    fn test_kitty_options_follow_picker_state() {
        let mut picker = Picker::halfblocks();
        picker.is_tmux = true;
        assert_eq!(
            picker.kitty_options(),
            KittyOptions {
                is_tmux: true,
                ..KittyOptions::default()
            }
        );

        picker.kitty_config.compress = true;
        picker.kitty_config.shared_memory = true;
        picker.set_kitty_alternate_ids(true);
        assert_eq!(
            picker.kitty_options(),
            KittyOptions {
                is_tmux: true,
                compress: true,
                shared_memory: true,
                alternate_ids: true,
            }
        );

        picker.kitty_config.compress = false;
        picker.set_kitty_alternate_ids(false);
        assert_eq!(
            picker.kitty_options(),
            KittyOptions {
                is_tmux: true,
                compress: false,
                shared_memory: true,
                alternate_ids: false,
            }
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn test_serde_picker_without_kitty_config_still_loads() {
        let mut picker = Picker::halfblocks();
        picker.set_kitty_alternate_ids(true);
        let mut json = serde_json::to_value(&picker).unwrap();
        assert_eq!(json["kitty_config"]["alternate_ids"], true);

        // A picker serialized before the field existed.
        json.as_object_mut().unwrap().remove("kitty_config");
        let loaded: Picker = serde_json::from_value(json).unwrap();
        assert!(!loaded.kitty_options().alternate_ids);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn test_serde_picker_keeps_where_the_cursor_is_left_after_sixel() {
        let mut picker = Picker::halfblocks();
        picker.sixel_cursor = CursorAfterSixel::LastRow;
        let json = serde_json::to_value(&picker).unwrap();
        assert_eq!(json["sixel_cursor"], "lastrow");
        let loaded: Picker = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(loaded.sixel_cursor, CursorAfterSixel::LastRow);

        // A picker serialized before the field existed.
        let mut json = json;
        json.as_object_mut().unwrap().remove("sixel_cursor");
        let loaded: Picker = serde_json::from_value(json).unwrap();
        assert_eq!(loaded.sixel_cursor, CursorAfterSixel::Unknown);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn test_serde_picker_keeps_sixel_overshoot() {
        let mut picker = Picker::halfblocks();
        assert!(!picker.sixel_overshoot());
        picker.set_sixel_overshoot(true);
        let json = serde_json::to_value(&picker).unwrap();
        assert_eq!(json["sixel_overshoot"], true);
        let loaded: Picker = serde_json::from_value(json.clone()).unwrap();
        assert!(loaded.sixel_overshoot());

        // A picker serialized before the field existed.
        let mut json = json;
        json.as_object_mut().unwrap().remove("sixel_overshoot");
        let loaded: Picker = serde_json::from_value(json).unwrap();
        assert!(!loaded.sixel_overshoot());
    }

    /// With overshoot, sixel images are as big as for the other protocols, in every mode.
    #[test]
    fn test_sixel_overshoot_gives_the_size_of_the_other_protocols() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            100,
            100,
            image::Rgba([255, 0, 0, 255]),
        ));
        let mut picker = Picker::halfblocks();
        picker.font_size = FontSize::new(10, 10);
        picker.protocol_type = ProtocolType::Sixel;
        picker.set_sixel_overshoot(true);
        for resize in [Resize::Fit(None), Resize::Crop(None), Resize::Scale(None)] {
            let (resized, area) =
                picker.resize_to_area(image.clone(), Size::new(10, 10), resize.clone());
            assert_eq!(
                (resized.width(), resized.height()),
                (100, 100),
                "{resize:?}"
            );
            assert_eq!(area, Size::new(10, 10), "{resize:?}");
        }
    }

    /// The area that a stateful image takes also depends on overshoot: a tall image is narrower if
    /// it must keep its whole bands in its cells.
    #[test]
    fn test_sixel_overshoot_changes_the_area_of_a_stateful_protocol() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::new(102, 200));
        let mut picker = Picker::halfblocks();
        picker.font_size = FontSize::new(10, 10);
        picker.protocol_type = ProtocolType::Sixel;
        let size_of = |picker: &Picker| {
            picker
                .new_resize_protocol(image.clone())
                .size_for(Resize::Fit(None), Size::new(10, 10))
        };
        assert_eq!(size_of(&picker), Size::new(5, 10));
        picker.set_sixel_overshoot(true);
        assert_eq!(size_of(&picker), Size::new(6, 10));
    }

    #[test]
    fn test_new_protocol_fits_sixel_bands_in_its_cells() {
        let mut picker = Picker::halfblocks();
        picker.font_size = FontSize::new(10, 28);
        picker.protocol_type = ProtocolType::Sixel;
        let image = DynamicImage::ImageRgba8(image::RgbaImage::new(100, 448));
        let Protocol::Sixel(sixel) = picker
            .new_protocol(image, Size::new(10, 16), Resize::Fit(None))
            .unwrap()
        else {
            panic!("not sixel");
        };
        assert_eq!(sixel.size, Size::new(10, 16));
        assert!(sixel.data.contains("\"1;1;99;444"), "{}", &sixel.data[..40]);
    }

    #[test]
    fn test_cursor_goes_up_the_rows_of_a_fitted_sixel_image() {
        let mut picker = Picker::halfblocks();
        picker.font_size = FontSize::new(10, 28);
        picker.protocol_type = ProtocolType::Sixel;
        picker.sixel_cursor = CursorAfterSixel::LastRow;
        let image = DynamicImage::ImageRgba8(image::RgbaImage::new(10, 448));
        let Protocol::Sixel(sixel) = picker
            .new_protocol(image, Size::new(1, 16), Resize::Fit(None))
            .unwrap()
        else {
            panic!("not sixel");
        };
        assert!(sixel.data.ends_with("\x1b[15A\x1b[C"));
    }

    #[test]
    fn test_cursor_after_sixel_from_xtversion() {
        let cursor = |name: &str| cursor_after_sixel(&[Capability::XtVersion(name.into())]);
        assert_eq!(cursor("foot(1.28.0)"), CursorAfterSixel::LastRow);
        assert_eq!(cursor("XTerm(397)"), CursorAfterSixel::LastRow);
        for name in [
            "tmux 3.5a",
            "Konsole 26.08.3",
            "mlterm(3.9.4)",
            "contour 0.8.0",
        ] {
            assert_eq!(cursor(name), CursorAfterSixel::Unknown, "{name}");
        }
        assert_eq!(
            cursor_after_sixel(&[Capability::Sixel]),
            CursorAfterSixel::Unknown
        );
    }

    #[test]
    fn test_tmux_detected_reflects_is_tmux() {
        let mut picker = Picker {
            font_size: FontSize::new(10, 20),
            protocol_type: ProtocolType::Kitty,
            background_color: None,
            is_tmux: true,
            kitty_config: KittyConfig::default(),
            clear_area: ClearArea::default(),
            sixel_cursor: CursorAfterSixel::default(),
            sixel_overshoot: false,
        };
        assert!(picker.tmux_detected());

        picker.is_tmux = false;
        assert!(!picker.tmux_detected());
    }

    #[test]
    fn test_from_query_stdio_no_hang() {
        #[cfg(not(windows))]
        let (_master, slave) = pty();
        let options = QueryStdioOptions {
            timeout_ms: 1,
            #[cfg(not(windows))]
            stdio: stdio(&slave),
            ..Default::default()
        };
        let _ = Picker::from_query_stdio_with_options(options);
    }

    fn font_size_of(responses: Vec<Response>) -> (u16, u16) {
        let (_, font_size, _) = interpret_parser_responses(responses, &[]).unwrap();
        let font_size = font_size.unwrap();
        (font_size.width, font_size.height)
    }

    #[test]
    fn test_font_size_iterm2_retina_uses_device_pixels() {
        // `[16t` is in points, `ReportCellSize` has scale 2 and the same points.
        let size = font_size_of(vec![
            Response::CellSize {
                width: 8,
                height: 17,
            },
            Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (16, 34));
    }

    #[test]
    fn test_font_size_iterm2_retina_fractional_points_floor() {
        // 8.25pt * 2 = 16.5 device pixels: floor, so that images never overflow the cells.
        let size = font_size_of(vec![
            Response::CellSize {
                width: 8,
                height: 18,
            },
            Response::Iterm2CellSize {
                width: 8.25,
                height: 17.5,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (16, 35));
    }

    #[test]
    fn test_font_size_wezterm_keeps_csi_16t() {
        // WezTerm at 96 dpi: `[16t` is exact device pixels, `ReportCellSize` is lossy (one decimal).
        let size = font_size_of(vec![
            Response::CellSize {
                width: 10,
                height: 20,
            },
            Response::Iterm2CellSize {
                width: 7.5,
                height: 15.0,
                scale: Some(1.3),
            },
            Response::Status,
        ]);
        assert_eq!(size, (10, 20));
    }

    #[test]
    fn test_font_size_scale_2_csi_16t_not_matching_points_is_kept() {
        // Any terminal reporting scale 2 with `[16t` in device pixels, i.e. twice the reported
        // points: WezTerm on a 2x display, or xterm.js once its `[16t` is in device pixels.
        let size = font_size_of(vec![
            Response::CellSize {
                width: 16,
                height: 34,
            },
            Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (16, 34));
    }

    #[test]
    fn test_font_size_without_scale_keeps_csi_16t() {
        let size = font_size_of(vec![
            Response::CellSize {
                width: 9,
                height: 18,
            },
            Response::Iterm2CellSize {
                width: 9.0,
                height: 18.0,
                scale: None,
            },
            Response::Status,
        ]);
        assert_eq!(size, (9, 18));
    }

    fn proto_of(responses: Vec<Response>, blacklist: &[ProtocolType]) -> Option<ProtocolType> {
        let (proto, _, _) = interpret_parser_responses(responses, blacklist).unwrap();
        proto
    }

    #[test]
    fn test_protocol_iterm2_beats_sixel_in_either_order() {
        // Bobcat: `4` (sixel) and `1337` (iTerm2 images) in the same DA1 reply.
        for responses in [
            vec![Response::Sixel, Response::Iterm2, Response::Status],
            vec![Response::Iterm2, Response::Sixel, Response::Status],
        ] {
            assert_eq!(proto_of(responses, &[]), Some(ProtocolType::Iterm2));
        }
    }

    #[test]
    fn test_protocol_kitty_beats_iterm2_in_either_order() {
        for responses in [
            vec![Response::Kitty, Response::Iterm2, Response::Status],
            vec![Response::Iterm2, Response::Kitty, Response::Status],
            vec![
                Response::Kitty,
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: Some(2.0),
                },
                Response::Status,
            ],
        ] {
            assert_eq!(proto_of(responses, &[]), Some(ProtocolType::Kitty));
        }
    }

    #[test]
    fn test_protocol_report_cell_size_alone_means_iterm2() {
        let responses = vec![
            Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(1.0),
            },
            Response::Status,
        ];
        assert_eq!(proto_of(responses, &[]), Some(ProtocolType::Iterm2));
    }

    #[test]
    fn test_bobcat_da1_flag_is_a_capability() {
        let (proto, _, caps) =
            interpret_parser_responses(vec![Response::Iterm2, Response::Status], &[]).unwrap();
        assert_eq!(proto, Some(ProtocolType::Iterm2));
        assert!(caps.contains(&Capability::Iterm2));
    }

    #[test]
    fn test_xtversion_is_a_capability() {
        let name = "WezTerm 20240203-110809-5046fc22".to_string();
        let (_, _, caps) = interpret_parser_responses(
            vec![Response::XtVersion(name.clone()), Response::Status],
            &[],
        )
        .unwrap();
        assert!(caps.contains(&Capability::XtVersion(name)));
    }

    #[test]
    fn test_blacklisted_protocols_are_not_selected() {
        let (proto, _, caps) = interpret_parser_responses(
            vec![Response::Kitty, Response::Status],
            &[ProtocolType::Kitty],
        )
        .unwrap();
        assert_eq!(proto, None);
        assert!(caps.contains(&Capability::Kitty));

        let (proto, _, caps) = interpret_parser_responses(
            vec![Response::Sixel, Response::Status],
            &[ProtocolType::Sixel],
        )
        .unwrap();
        assert_eq!(proto, None);
        assert!(caps.contains(&Capability::Sixel));

        let responses = vec![
            Response::Iterm2,
            Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(1.0),
            },
            Response::Status,
        ];
        assert_eq!(proto_of(responses, &[ProtocolType::Iterm2]), None);
    }

    #[test]
    fn test_blacklisted_iterm2_does_not_rewrite_font_size() {
        // Blacklisted iTerm2 is not treated as iTerm2: `[16t` is used as-is, and without it there
        // is no font size.
        let (proto, font_size, _) = interpret_parser_responses(
            vec![
                Response::CellSize {
                    width: 8,
                    height: 17,
                },
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: Some(2.0),
                },
                Response::Status,
            ],
            &[ProtocolType::Iterm2],
        )
        .unwrap();
        assert_eq!(proto, None);
        let font_size = font_size.unwrap();
        assert_eq!((font_size.width, font_size.height), (8, 17));

        let (_, font_size, _) = interpret_parser_responses(
            vec![
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: Some(2.0),
                },
                Response::Status,
            ],
            &[ProtocolType::Iterm2],
        )
        .unwrap();
        assert!(font_size.is_none());
    }

    #[test]
    fn test_font_size_old_iterm2_without_csi_16t_uses_report_cell_size() {
        // iTerm2 before 3.7.5 does not answer `[16t`, only `ReportCellSize`.
        let size = font_size_of(vec![
            Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (16, 34));
    }

    #[test]
    fn test_font_size_without_csi_16t_and_without_scale_is_unknown() {
        let (_, font_size, _) = interpret_parser_responses(
            vec![
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: None,
                },
                Response::Status,
            ],
            &[],
        )
        .unwrap();
        assert!(font_size.is_none());
    }

    #[test]
    fn test_xtversion_of_wezterm_and_contour_blacklists_kitty() {
        for name in ["WezTerm 20240203-110809-5046fc22", "contour 0.6.2.8008"] {
            let responses = vec![
                Response::Kitty,
                Response::Sixel,
                Response::XtVersion(name.to_string()),
                Response::Status,
            ];
            assert_eq!(
                proto_of(responses, &[]),
                Some(ProtocolType::Sixel),
                "{name}"
            );
        }
    }

    #[test]
    fn test_xtversion_of_iterm2_blacklists_kitty() {
        let responses = vec![
            Response::Kitty,
            Response::Sixel,
            Response::Iterm2CellSize {
                width: 5.5,
                height: 12.0,
                scale: Some(2.0),
            },
            Response::XtVersion("iTerm2 3.7.9".to_string()),
            Response::Status,
        ];
        assert_eq!(proto_of(responses, &[]), Some(ProtocolType::Iterm2));
    }

    #[test]
    fn test_xtversion_of_zellij_blacklists_kitty_and_iterm2() {
        let xtversion = Response::XtVersion("Zellij(4600)".to_string());
        let with_sixel = vec![
            Response::Kitty,
            Response::Sixel,
            xtversion.clone(),
            Response::Status,
        ];
        assert_eq!(proto_of(with_sixel, &[]), Some(ProtocolType::Sixel));
        let without_sixel = vec![
            Response::Kitty,
            Response::Iterm2CellSize {
                width: 7.0,
                height: 14.0,
                scale: Some(1.0),
            },
            xtversion,
            Response::Status,
        ];
        assert_eq!(proto_of(without_sixel, &[]), None);
    }

    #[test]
    fn test_xtversion_of_konsole_blacklists_all_graphics_protocols() {
        let responses = vec![
            Response::Kitty,
            Response::Sixel,
            Response::CellSize {
                width: 7,
                height: 14,
            },
            Response::Iterm2CellSize {
                width: 7.0,
                height: 14.0,
                scale: Some(1.0),
            },
            Response::XtVersion("Konsole 24.12.3".to_string()),
            Response::Status,
        ];
        assert_eq!(proto_of(responses, &[]), None);
    }

    #[test]
    fn test_xtversion_of_other_terminals_keeps_kitty() {
        for name in ["kitty(0.35.2)", "ghostty 1.0.0", "tmux 3.5a", "WezTermish"] {
            let responses = vec![
                Response::Kitty,
                Response::Sixel,
                Response::XtVersion(name.to_string()),
                Response::Status,
            ];
            assert_eq!(
                proto_of(responses, &[]),
                Some(ProtocolType::Kitty),
                "{name}"
            );
        }
    }

    #[test]
    fn test_font_size_iterm2_rounding_boundary() {
        // 8.5pt: iTerm2 answers `[16t` with `round(8.5) = 9`, and 17.5pt with 18.
        let size = font_size_of(vec![
            Response::CellSize {
                width: 9,
                height: 18,
            },
            Response::Iterm2CellSize {
                width: 8.5,
                height: 17.5,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (17, 35));

        // `[16t` of 8 is not `round(8.5)`, so this is not iTerm2: keep `[16t`.
        let size = font_size_of(vec![
            Response::CellSize {
                width: 8,
                height: 18,
            },
            Response::Iterm2CellSize {
                width: 8.5,
                height: 17.5,
                scale: Some(2.0),
            },
            Response::Status,
        ]);
        assert_eq!(size, (8, 18));
    }
}
