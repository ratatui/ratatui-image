//! State that separates resize+encode from rendering.
//! This allows for rendering to be non-blocking, offloading resize+encode into another thread.
//! At least one worker thread for resize+encode is required, the example shows how to combine
//! the needs-resize-polling with other events into one event loop.

/// The channel that [`ThreadProtocol`] sends its [`ResizeRequest`]s through: `std`'s without the
/// `tokio` feature, and tokio's unbounded one with it.
#[cfg(not(feature = "tokio"))]
pub type Sender<T> = std::sync::mpsc::Sender<T>;
/// The channel that [`ThreadProtocol`] sends its [`ResizeRequest`]s through: `std`'s without the
/// `tokio` feature, and tokio's unbounded one with it.
#[cfg(feature = "tokio")]
pub type Sender<T> = tokio::sync::mpsc::UnboundedSender<T>;

use image::Rgba;

use crate::{
    Rect, Resize, Size,
    errors::Errors,
    protocol::{StatefulProtocol, StatefulProtocolType},
    surface::Surface,
};

/// The only usage of this struct is to call `perform()` on it and pass the completed resize to `ThreadProtocols` `update_protocol()`
pub struct ResizeRequest {
    protocol: StatefulProtocol,
    resize: Resize,
    size: Size,
    id: u64,
}

impl ResizeRequest {
    pub fn resize_encode(mut self) -> Result<ResizeResponse, Errors> {
        self.protocol.resize_encode(&self.resize, self.size);
        self.protocol
            .last_encoding_result()
            .expect("The resize has just been performed")?;
        Ok(ResizeResponse {
            protocol: self.protocol,
            id: self.id,
        })
    }
}

/// The only usage of this struct is to pass it to `ThreadProtocols` `update_resize_protocol()`
pub struct ResizeResponse {
    protocol: StatefulProtocol,
    id: u64,
}

/// The state for a threaded image.
///
/// Has an inner [StatefulProtocol] and sends requests through the channel to do the
/// `resize_encode()` work.
///
/// ```rust
/// # #[cfg(not(feature = "tokio"))]
/// # {
/// # use std::{sync::mpsc, thread};
/// # use telepixel::{
/// #     Rect, Resize, Size,
/// #     picker::Picker,
/// #     surface::CellGrid,
/// #     thread::{ResizeRequest, ThreadProtocol},
/// # };
/// # let picker = Picker::halfblocks();
/// # let dyn_img = image::DynamicImage::new_rgb8(400, 300);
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
/// // If a resize is needed, this sends a request and returns without blocking.
/// let area = Rect::new(0, 0, 80, 24);
/// if let Some(size) = state.needs_resize(&Resize::Fit(None), area.size()) {
///     state.resize_encode(&Resize::Fit(None), size);
/// }
/// // Nothing is drawn until the response has been applied, in some later iteration of the loop.
/// let mut surface = CellGrid::new(area);
/// state.render(area, &mut surface);
/// # }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ThreadProtocol {
    inner: Option<StatefulProtocol>,
    tx: Sender<ResizeRequest>,
    id: u64,
}

impl ThreadProtocol {
    pub fn new(tx: Sender<ResizeRequest>, inner: Option<StatefulProtocol>) -> ThreadProtocol {
        Self { inner, tx, id: 0 }
    }

    pub fn replace_protocol(&mut self, proto: StatefulProtocol) {
        self.inner = Some(proto);
        self.increment_id();
    }

    pub fn protocol_type(&self) -> Option<&StatefulProtocolType> {
        self.inner.as_ref().map(|inner| inner.protocol_type())
    }

    pub fn protocol_type_owned(self) -> Option<StatefulProtocolType> {
        self.inner.map(|inner| inner.protocol_type_owned())
    }

    /// Get the background color that fills in when resizing.
    pub fn background_color(&self) -> Option<Rgba<u8>> {
        self.inner
            .as_ref()
            .and_then(|inner| inner.background_color())
    }

    /// This function should be used when an image should be updated but the updated image is not yet available
    pub fn empty_protocol(&mut self) {
        self.inner = None;
        self.increment_id();
    }

    pub fn update_resized_protocol(&mut self, completed: ResizeResponse) -> bool {
        let equal = self.id == completed.id;
        if equal {
            self.inner = Some(completed.protocol)
        }
        equal
    }

    pub fn size_for(&self, resize: Resize, size: Size) -> Option<Size> {
        self.inner
            .as_ref()
            .map(|protocol| protocol.size_for(resize, size))
    }

    fn increment_id(&mut self) {
        self.id = self.id.wrapping_add(1);
    }
}

impl ThreadProtocol {
    /// Check if the current image state would need resizing (grow or shrink) for the given area.
    ///
    /// Always `None` while a [`ResizeRequest`] is pending.
    pub fn needs_resize(&self, resize: &Resize, size: Size) -> Option<Size> {
        self.inner
            .as_ref()
            .and_then(|protocol| protocol.needs_resize(resize, size))
    }

    /// Sends a `ResizeRequest` through the channel if there already isn't a pending `ResizeRequest`
    pub fn resize_encode(&mut self, resize: &Resize, size: Size) {
        let _ = self.inner.take().map(|protocol| {
            self.increment_id();
            _ = self.tx.send(ResizeRequest {
                protocol,
                resize: resize.clone(),
                size,
                id: self.id,
            });
        });
    }

    /// Render the currently resized and encoded data to the surface, if there isn't a pending
    /// `ResizeRequest`
    pub fn render(&mut self, area: Rect, surface: &mut dyn Surface) {
        let _ = self
            .inner
            .as_mut()
            .map(|protocol| protocol.render(area, surface));
    }
}
