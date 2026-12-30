//! Helper module to build a protocol, and swap protocols at runtime

use image::DynamicImage;
use ratatui::layout::Size;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
pub use telepixel::picker::{Capability, ClearArea, ProtocolType, cap_parser};

use crate::{
    FontSize, Resize, Result, convert,
    protocol::{Protocol, StatefulProtocol},
};
use cap_parser::QueryStdioOptions;

/// Creates image protocols that fit the terminal.
///
/// Build one with [Picker::from_query_stdio], which asks the terminal what it supports and how
/// large a cell is, then call [Picker::new_protocol] or [Picker::new_resize_protocol].
///
/// This is [`telepixel::Picker`] with the geometry of ratatui. Everything about how it works
/// is documented there: the settings that are requested up front with [QueryStdioOptions], the
/// setters that can be changed at any time, and what they do about transparency.
///
/// ```rust
/// use ratatui_image::picker::Picker;
///
/// let mut picker = Picker::from_query_stdio();
/// ```
#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize), serde(transparent))]
pub struct Picker(telepixel::Picker);

impl From<telepixel::Picker> for Picker {
    fn from(picker: telepixel::Picker) -> Self {
        Self(picker)
    }
}

impl Picker {
    /// The [`telepixel::Picker`] that this wraps.
    pub fn inner(&self) -> &telepixel::Picker {
        &self.0
    }

    /// The [`telepixel::Picker`] that this wraps.
    pub fn into_inner(self) -> telepixel::Picker {
        self.0
    }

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
    pub fn from_query_stdio() -> Result<Self> {
        telepixel::Picker::from_query_stdio().map(Self)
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
        telepixel::Picker::from_query_stdio_with_options(options)
            .map(|(picker, capabilities)| (Self(picker), capabilities))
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
        Self(telepixel::Picker::halfblocks())
    }

    /// Create a picker for a terminal that is already known, without querying anything.
    ///
    /// See [`telepixel::Picker::new`].
    pub fn new(font_size: FontSize, protocol_type: ProtocolType) -> Self {
        Self(telepixel::Picker::new(font_size, protocol_type))
    }

    /// Returns the current protocol type.
    pub fn protocol_type(&self) -> ProtocolType {
        self.0.protocol_type()
    }

    /// A copy of this picker that makes halfblocks, with the same font size and settings.
    ///
    /// Halfblocks work in any terminal, so this is a way to turn graphics off, for example for an
    /// option in the app. Unlike [Picker::halfblocks], the font size is the detected one. Keep the
    /// original around to switch back to.
    pub fn to_halfblocks(&self) -> Self {
        Self(self.0.to_halfblocks())
    }

    /// Returns the [FontSize] detected by [Picker::from_query_stdio].
    pub fn font_size(&self) -> FontSize {
        self.0.font_size()
    }

    /// Whether the terminal query found this app to be running inside tmux, which answers one of
    /// the queries itself.
    ///
    /// Always `false` for [Picker::halfblocks], which queries nothing, and for a
    /// [Picker::from_query_stdio] where the terminal did not answer at all.
    pub fn tmux_detected(&self) -> bool {
        self.0.tmux_detected()
    }

    /// Set whether the images are wrapped in tmux's passthrough escape, for a terminal that is
    /// known to be inside of tmux. [`Picker::from_query_stdio`] detects it.
    ///
    /// Only images created after this call are affected.
    pub fn set_tmux(&mut self, is_tmux: bool) {
        self.0.set_tmux(is_tmux);
    }

    /// Set where the terminal leaves the cursor after a sixel image.
    /// See [`telepixel::Picker::set_sixel_cursor`].
    pub fn set_sixel_cursor(&mut self, sixel_cursor: crate::protocol::sixel::CursorAfterSixel) {
        self.0.set_sixel_cursor(sixel_cursor);
    }

    /// Set the background color, as an opaque RGB color. `None` is the default, transparent black.
    ///
    /// See [`telepixel::Picker::set_background_color`]. Only images created after this call are
    /// affected.
    pub fn set_background_color(&mut self, background_color: Option<(u8, u8, u8)>) {
        self.0.set_background_color(background_color);
    }

    /// Set whether sixel and iTerm2 images erase the cells behind them first. The default is
    /// [`ClearArea::Alpha`]: only if the image has an alpha channel, which is not the case after
    /// [Picker::set_background_color]. Kitty and halfblocks never erase.
    ///
    /// See [`ClearArea`]. Only images created after this call are affected.
    pub fn set_clear_area(&mut self, clear_area: ClearArea) {
        self.0.set_clear_area(clear_area);
    }

    /// Kitty only: transmit a replacement image under a different ID than the displayed one.
    /// Off by default.
    ///
    /// See [`telepixel::Picker::set_kitty_alternate_ids`]. Only images created after this call
    /// are affected.
    pub fn set_kitty_alternate_ids(&mut self, alternate_ids: bool) {
        self.0.set_kitty_alternate_ids(alternate_ids);
    }

    /// Returns a new protocol for [`crate::Image`] widgets that fits into the given size.
    pub fn new_protocol(
        &self,
        image: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<Protocol> {
        self.0
            .new_protocol(image, convert::size(size), resize)
            .map(Protocol::from)
    }

    /// Returns a new *stateful* protocol for [`crate::StatefulImage`] widgets.
    pub fn new_resize_protocol(&self, image: DynamicImage) -> StatefulProtocol {
        StatefulProtocol::from(self.0.new_resize_protocol(image))
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    /// A saved picker of before there was telepixel still loads, and saves the same.
    #[test]
    fn serde_format_is_the_one_of_the_wrapped_picker() {
        let mut picker = Picker::new(FontSize::new(8, 16), ProtocolType::Kitty);
        picker.set_background_color(Some((1, 2, 3)));
        let json = serde_json::to_string(&picker).unwrap();
        assert_eq!(json, serde_json::to_string(picker.inner()).unwrap());

        let loaded: Picker = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.protocol_type(), ProtocolType::Kitty);
        assert_eq!(loaded.font_size().height, 16);
        assert!(json.contains("\"font_size\""), "{json}");
    }
}
