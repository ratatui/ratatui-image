//! Widget that separates resize+encode from rendering.
//! This allows for rendering to be non-blocking, offloading resize+encode into another thread.
//! See examples/thread.rs and examples/tokio.rs for how to setup the threads and channels.
//! At least one worker thread for resize+encode is required, the example shows how to combine
//! the needs-resize-polling with other terminal events into one event loop.

use image::Rgba;
use ratatui::{
    layout::Size,
    prelude::{Buffer, Rect},
};
pub use telepixel::thread::{ResizeRequest, ResizeResponse, Sender};

use crate::{
    BufferSurface, Resize, ResizeEncodeRender, convert,
    protocol::{StatefulProtocol, StatefulProtocolType},
};

/// The state for a threaded [`crate::StatefulImage`].
///
/// Has an inner [StatefulProtocol] and sends requests through the mspc channel to do the
/// `resize_encode()` work.
///
/// ```rust
/// # #[cfg(not(feature = "tokio"))]
/// # {
/// # use std::{sync::mpsc, thread};
/// # use ratatui_image::{
/// #     StatefulImage,
/// #     picker::Picker,
/// #     thread::{ResizeRequest, ThreadProtocol},
/// # };
/// # let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24))?;
/// # let picker = Picker::halfblocks();
/// # let dyn_img = image::ImageReader::open("./assets/NixOS.png")?.decode()?;
/// // Worker thread: receives requests, does the blocking resize+encode, sends the response back.
/// let (tx_worker, rx_worker) = mpsc::channel::<ResizeRequest>();
/// let (tx_main, rx_main) = mpsc::channel();
/// thread::spawn(move || {
///     while let Ok(request) = rx_worker.recv() {
///         let _ = tx_main.send(request.resize_encode());
///     }
/// });
///
/// let mut state = ThreadProtocol::new(tx_worker, Some(picker.new_resize_protocol(dyn_img)));
///
/// // This would be your typical `loop {` in a real app:
/// // Apply completed responses, if any.
/// while let Ok(response) = rx_main.try_recv() {
///     state.update_resized_protocol(response?);
/// }
/// terminal.draw(|f| {
///     // If a resize is needed, this sends a request and returns without blocking. Nothing is
///     // drawn until the response has been applied, in some later iteration of the loop.
///     f.render_stateful_widget(StatefulImage::default(), f.area(), &mut state);
/// })?;
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ThreadProtocol(telepixel::thread::ThreadProtocol);

impl ThreadProtocol {
    pub fn new(tx: Sender<ResizeRequest>, inner: Option<StatefulProtocol>) -> ThreadProtocol {
        Self(telepixel::thread::ThreadProtocol::new(
            tx,
            inner.map(StatefulProtocol::into_inner),
        ))
    }

    /// The [`telepixel::thread::ThreadProtocol`] that this wraps.
    pub fn inner(&self) -> &telepixel::thread::ThreadProtocol {
        &self.0
    }

    pub fn replace_protocol(&mut self, proto: StatefulProtocol) {
        self.0.replace_protocol(proto.into_inner());
    }

    pub fn protocol_type(&self) -> Option<&StatefulProtocolType> {
        self.0.protocol_type()
    }

    pub fn protocol_type_owned(self) -> Option<StatefulProtocolType> {
        self.0.protocol_type_owned()
    }

    /// Get the background color that fills in when resizing.
    pub fn background_color(&self) -> Option<Rgba<u8>> {
        self.0.background_color()
    }

    /// This function should be used when an image should be updated but the updated image is not yet available
    pub fn empty_protocol(&mut self) {
        self.0.empty_protocol();
    }

    pub fn update_resized_protocol(&mut self, completed: ResizeResponse) -> bool {
        self.0.update_resized_protocol(completed)
    }

    pub fn size_for(&self, resize: Resize, size: Size) -> Option<Size> {
        self.0
            .size_for(resize, convert::size(size))
            .map(convert::from_size)
    }
}

impl ResizeEncodeRender for ThreadProtocol {
    fn needs_resize(&self, resize: &Resize, size: Size) -> Option<Size> {
        self.0
            .needs_resize(resize, convert::size(size))
            .map(convert::from_size)
    }

    /// Senda a `ResizeRequest` through the channel if there already isn't a pending `ResizeRequest`
    fn resize_encode(&mut self, resize: &Resize, size: Size) {
        self.0.resize_encode(resize, convert::size(size));
    }

    /// Render the currently resized and encoded data to the buffer, if there isn't a pending `ResizeRequest`
    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        self.0
            .render(convert::rect(area), &mut BufferSurface::new(buf));
    }
}
