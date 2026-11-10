//! Helper module to build a protocol, and swap protocols at runtime

#[cfg(not(windows))]
use std::os::fd::{AsFd, BorrowedFd};
use std::{
    env,
    io::{self},
    time::{Duration, Instant},
};

use crate::{
    FontSize, Resize, Result,
    errors::Errors,
    protocol::{
        Protocol, StatefulProtocol, StatefulProtocolType,
        halfblocks::Halfblocks,
        iterm2::Iterm2,
        kitty::{Kitty, KittyOptions, StatefulKitty},
        sixel::Sixel,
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
    /// Reports being able to inflate a zlib-compressed kitty transmission
    /// (`o=z`).
    ///
    /// Only probed for, and so only ever present, when
    /// [`cap_parser::QueryStdioOptions::kitty_compression`] is set: it
    /// optimises for bandwidth at the cost of render latency, so it is off
    /// by default and you probably want it off. See that field's doc for
    /// when it's worth turning on.
    KittyCompression,
    /// A kitty image has been transmitted as a POSIX shared-memory-object,
    /// and the terminal has unlinked it, signaling reception.
    KittySharedMemory,
    /// Reports font size in pixels.
    CellSize(Option<(u16, u16)>),
    /// Reports supporting text sizing protocol.
    TextSizingProtocol,
    /// Reports a background color.
    Background(u8, u8, u8),
}

const STDIN_READ_TIMEOUT_MILLIS: i32 = 2000;

#[derive(Clone, Debug)]
#[cfg_attr(feature = "serde", derive(Deserialize, Serialize))]
pub struct Picker {
    font_size: FontSize,
    protocol_type: ProtocolType,
    #[cfg_attr(feature = "serde", serde(with = "rgba"))]
    background_color: Option<Rgba<u8>>,
    pub(crate) is_tmux: bool,
    capabilities: Vec<Capability>,
    #[cfg_attr(feature = "serde", serde(default))]
    kitty_alternate_ids: bool,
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

impl ProtocolType {
    pub fn next(&self) -> ProtocolType {
        match self {
            ProtocolType::Halfblocks => ProtocolType::Sixel,
            ProtocolType::Sixel => ProtocolType::Kitty,
            ProtocolType::Kitty => ProtocolType::Iterm2,
            ProtocolType::Iterm2 => ProtocolType::Halfblocks,
        }
    }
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
    /// # Example
    /// ```rust
    /// use ratatui_image::picker::Picker;
    /// let mut picker = Picker::from_query_stdio();
    /// ```
    ///
    pub fn from_query_stdio() -> Result<Self> {
        Picker::from_query_stdio_with_options(QueryStdioOptions::default())
    }

    /// Like [Picker::from_query_stdio], but with extra options.
    ///
    /// See [QueryStdioOptions] for documentation the exact options. Generally,
    ///
    /// The specific results of some of the options can be inspected on [Picker::capabilities].
    pub fn from_query_stdio_with_options(mut options: QueryStdioOptions) -> Result<Self> {
        // Detect tmux, and only if positive then take some risky guess for iTerm2 support.
        let (is_tmux, tmux_proto) = detect_tmux_and_outer_protocol_from_env();

        // Kitty SMO drop guard, unlinks the SMO file if not cleared by terminal.
        #[cfg(not(windows))]
        let _kitty_smo_drop_guard = options
            .kitty_shared_memory_object
            .as_ref()
            .map(|smo_filename| KittySmoProbeGuard(smo_filename.clone()));

        let is_wezterm = env::var("WEZTERM_EXECUTABLE").is_ok_and(|s| !s.is_empty());
        let is_konsole = env::var("KONSOLE_VERSION").is_ok_and(|s| !s.is_empty());
        if is_wezterm || is_konsole {
            // WezTerm could use Sixel, but iTerm2 (detected later is better).
            // Konsole's Sixel implementation is buggy: https://github.com/ratatui/ratatui-image?tab=readme-ov-file#compatibility-matrix
            // Neither implement the placeholder part of kitty correctly.
            options.blacklist_protocols = vec![ProtocolType::Kitty, ProtocolType::Sixel];
        }

        // Write and read to stdin to query protocol capabilities and font-size.
        match query_with_timeout(is_tmux, options) {
            Ok((capability_proto, Some(font_size), caps)) => {
                let iterm2_proto = iterm2_from_env();

                // IO-based detection is authoritative; env-based hints are fallbacks
                // (env vars like KITTY_WINDOW_ID can be stale in tmux sessions).
                let protocol_type = capability_proto
                    .or(tmux_proto)
                    .or(iterm2_proto)
                    .unwrap_or(ProtocolType::Halfblocks);

                Ok(Self {
                    font_size,
                    background_color: None,
                    protocol_type,
                    is_tmux,
                    capabilities: caps,
                    kitty_alternate_ids: false,
                })
            }
            // The terminal did not answer the query, but it may still be possible to figure out
            // the font-size with an ioctl, and env vars may still hint at iTerm2 support. This
            // happens for example on Windows ConPTY, which does not reliably deliver the
            // responses to the child process.
            Ok((_, None, _)) // No font-size, cannot operate with any graphics protocol.
            | Err(Errors::NoCap | Errors::NoStdinResponse) => {
                let mut picker = DEFAULT_PICKER.clone();
                picker.is_tmux = is_tmux;
                // We can only allow ioctl tcgetwinsize for font-size for halfblocks, where it
                // doesn't matter if it's not precise.
                #[cfg(not(windows))]
                if let Some(ioctl_fontsize) = font_size_fallback() {
                    picker.font_size = ioctl_fontsize;
                }
                Ok(picker)
            }
            Err(err) => Err(err),
        }
    }

    /// Create a picker that is guaranteed to only work with Halfblocks.
    ///
    /// # Example
    /// ```rust
    /// use ratatui_image::picker::Picker;
    ///
    /// let mut picker = Picker::halfblocks();
    /// ```
    pub fn halfblocks() -> Self {
        // Detect tmux, ignore iTerm2 as we don't have font-size.
        let (is_tmux, _tmux_proto) = detect_tmux_and_outer_protocol_from_env();

        Self {
            font_size: FontSize::new(10, 20),
            background_color: None,
            protocol_type: ProtocolType::Halfblocks,
            is_tmux,
            capabilities: Vec::new(),
            kitty_alternate_ids: false,
        }
    }

    /// Create a picker from a given terminal [FontSize].
    #[deprecated(
        since = "9.0.0",
        note = "use `from_query_stdio` or `halfblocks` instead"
    )]
    pub fn from_fontsize(font_size: FontSize) -> Self {
        // Detect tmux, and if positive then take some risky guess for iTerm2 support.
        let (is_tmux, tmux_proto) = detect_tmux_and_outer_protocol_from_env();

        // Disregard protocol-from-capabilities if some env var says that we could try iTerm2.
        let iterm2_proto = iterm2_from_env();

        let protocol_type = tmux_proto
            .or(iterm2_proto)
            .unwrap_or(ProtocolType::Halfblocks);

        Self {
            font_size,
            background_color: None,
            protocol_type,
            is_tmux,
            capabilities: Vec::new(),
            kitty_alternate_ids: false,
        }
    }

    /// Returns the current protocol type.
    pub fn protocol_type(&self) -> ProtocolType {
        self.protocol_type
    }

    /// Force a protocol type.
    pub fn set_protocol_type(&mut self, protocol_type: ProtocolType) {
        self.protocol_type = protocol_type;
    }

    /// Returns the [FontSize] detected by [Picker::from_query_stdio].
    pub fn font_size(&self) -> FontSize {
        self.font_size
    }

    /// Whether launch-time detection (from `TERM`/`TERM_PROGRAM`) concluded this
    /// app is running inside tmux.
    ///
    /// This is a best-effort guess, not a guarantee — tmux does not announce
    /// itself unambiguously in every configuration.
    pub fn tmux_detected(&self) -> bool {
        self.is_tmux
    }

    /// Change the default background color (transparent black).
    pub fn set_background_color<T: Into<Rgba<u8>>>(&mut self, background_color: Option<T>) {
        self.background_color = background_color.map(Into::into);
    }

    /// Kitty only: transmit a replacement image under a different ID than the displayed one.
    /// Off by default.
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
        self.kitty_alternate_ids = alternate_ids;
    }

    /// A random kitty ID. Alternating IDs flip the lowest bit, so then 1 would become 0, which is
    /// invalid.
    fn kitty_id(&self) -> u32 {
        random::<u32>().max(if self.kitty_alternate_ids { 2 } else { 1 })
    }

    fn kitty_options(&self) -> KittyOptions {
        KittyOptions {
            is_tmux: self.is_tmux,
            compress: self.capabilities.contains(&Capability::KittyCompression),
            shared_memory: self.capabilities.contains(&Capability::KittySharedMemory),
            alternate_ids: self.kitty_alternate_ids,
        }
    }

    /// Returns the capabilities detected by [Picker::from_query_stdio].
    pub fn capabilities(&self) -> &Vec<Capability> {
        &self.capabilities
    }

    /// Returns a new protocol.
    ///
    /// The image must match the given area at the terminal's current font size.
    pub(crate) fn new_protocol_raw(&self, image: DynamicImage, size: Size) -> Result<Protocol> {
        match self.protocol_type {
            ProtocolType::Halfblocks => Ok(Protocol::Halfblocks(Halfblocks::new(image, size)?)),
            ProtocolType::Sixel => Ok(Protocol::Sixel(Sixel::new(image, size, self.is_tmux)?)),
            ProtocolType::Kitty => Ok(Protocol::Kitty(Kitty::new(
                image,
                size,
                self.kitty_id(),
                self.kitty_options(),
            )?)),
            ProtocolType::Iterm2 => Ok(Protocol::ITerm2(Iterm2::new(image, size, self.is_tmux)?)),
        }
    }

    /// Returns a new protocol for [`crate::Image`] widgets that fits into the given size.
    pub fn new_protocol(
        &self,
        image: DynamicImage,
        size: Size,
        resize: Resize,
    ) -> Result<Protocol> {
        let desired =
            Resize::round_pixel_size_to_cells(image.width(), image.height(), self.font_size);
        let (image, area) =
            match resize.needs_resize(&image, Some(desired), self.font_size, None, size, false) {
                Some(area) => {
                    let image = resize.resize(&image, self.font_size, area, self.background_color);
                    (image, area)
                }
                None => (image, desired),
            };

        self.new_protocol_raw(image, area)
    }

    /// Returns a new *stateful* protocol for [`crate::StatefulImage`] widgets.
    pub fn new_resize_protocol(&self, image: DynamicImage) -> StatefulProtocol {
        let protocol_type = match self.protocol_type {
            ProtocolType::Halfblocks => StatefulProtocolType::Halfblocks(Halfblocks::default()),
            ProtocolType::Sixel => StatefulProtocolType::Sixel(Sixel {
                is_tmux: self.is_tmux,
                ..Sixel::default()
            }),
            ProtocolType::Kitty => StatefulProtocolType::Kitty(StatefulKitty::new(
                self.kitty_id(),
                self.kitty_options(),
            )),
            ProtocolType::Iterm2 => StatefulProtocolType::ITerm2(Iterm2 {
                is_tmux: self.is_tmux,
                ..Iterm2::default()
            }),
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
    capabilities: Vec::new(),
    kitty_alternate_ids: false,
};

fn detect_tmux_and_outer_protocol_from_env() -> (bool, Option<ProtocolType>) {
    // Check if we're inside tmux.
    if !env::var("TERM").is_ok_and(|term| term.starts_with("tmux"))
        && !env::var("TERM_PROGRAM").is_ok_and(|term_program| term_program == "tmux")
    {
        return (false, None);
    }

    let _ = std::process::Command::new("tmux")
        .args(["set", "-p", "allow-passthrough", "on"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| child.wait()); // wait(), for check_device_attrs.

    // Crude guess based on the *existence* of some magic program specific env vars.
    // Note: kitty is detected via io query (which works through tmux passthrough),
    // not env vars, since KITTY_WINDOW_ID is often stale in tmux sessions.
    const OUTER_TERM_HINTS: [(&str, ProtocolType); 2] = [
        ("ITERM_SESSION_ID", ProtocolType::Iterm2),
        ("WEZTERM_EXECUTABLE", ProtocolType::Iterm2),
    ];
    for (hint, proto) in OUTER_TERM_HINTS {
        if env::var(hint).is_ok_and(|s| !s.is_empty()) {
            return (true, Some(proto));
        }
    }
    (true, None)
}

fn iterm2_from_env() -> Option<ProtocolType> {
    if env::var("TERM_PROGRAM").is_ok_and(|term_program| {
        term_program.contains("iTerm")
            || term_program.contains("WezTerm")
            || term_program.contains("mintty")
            || term_program.contains("vscode")
            || term_program.contains("Tabby")
            || term_program.contains("Hyper")
            || term_program.contains("rio")
            || term_program.contains("Bobcat")
            || term_program.contains("WarpTerminal")
    }) {
        return Some(ProtocolType::Iterm2);
    }
    if env::var("LC_TERMINAL").is_ok_and(|lc_term| lc_term.contains("iTerm")) {
        return Some(ProtocolType::Iterm2);
    }
    None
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

fn interpret_parser_responses(
    responses: Vec<Response>,
) -> Result<(Option<ProtocolType>, Option<FontSize>, Vec<Capability>)> {
    if responses.is_empty() {
        return Err(Errors::NoCap);
    }

    let mut capabilities = Vec::new();

    let mut proto = None;
    let mut font_size = None;
    let mut device_font_size = None;

    let mut cursor_position_reports = vec![];
    for response in &responses {
        if let Some(capability) = match response {
            Response::Kitty => {
                proto = Some(ProtocolType::Kitty);
                Some(Capability::Kitty)
            }
            Response::Sixel => {
                if proto.is_none() {
                    // Only if kitty is not supported.
                    proto = Some(ProtocolType::Sixel);
                }
                Some(Capability::Sixel)
            }
            Response::RectangularOps => Some(Capability::RectangularOps),
            Response::KittyCompression => Some(Capability::KittyCompression),
            Response::KittySharedMemory => Some(Capability::KittySharedMemory),
            Response::CellSize(cell_size) => {
                if let Some((w, h)) = cell_size {
                    font_size = Some((*w, *h).into());
                }
                Some(Capability::CellSize(*cell_size))
            }
            Response::DeviceCellSize(w, h) => {
                device_font_size = Some((*w, *h).into());
                Some(Capability::CellSize(Some((*w, *h))))
            }
            Response::CursorPositionReport(x, y) => {
                cursor_position_reports.push((x, y));
                None
            }
            Response::Background(r, g, b) => Some(Capability::Background(*r, *g, *b)),
            Response::Status => None,
        } {
            capabilities.push(capability);
        }
    }
    // Images are drawn in device pixels, so this wins over a `[16t` answer in points.
    font_size = device_font_size.or(font_size);

    if let [(x1, _y1), (x2, _y2), (x3, _y3)] = cursor_position_reports[..] {
        // Test if the cursor advanced exactly two columns (instead of one) on both the width and
        // scaling queries of the protocol.
        // The documentation is a bit ambiguous, as it only says the cursor positions "need to be
        // different from each other".
        // However from my testing on Kitty and other terminals that do not support the feature,
        // the cursor always advances at least one column since it is printing a space, so the CPRs
        // will always be different from each other (unless we would move the cursor to a known
        // position or something like that - and this also begs the question of needing to do this
        // anyway, for the edge case of the cursor being at the very end of a line).
        // My interpretation is that the cursor should advance 2 columns, instead of one, with both
        // queries, and only then can we interpret it as supported.
        // The Foot terminal notably reports a 2 column movement but fortunately only for the `w=2`
        // query.
        //
        // The row part can be ignored.
        if *x2 == x1 + 2 && *x3 == x2 + 2 {
            capabilities.push(Capability::TextSizingProtocol);
        }
    }

    Ok((proto, font_size, capabilities))
}

fn query_with_timeout(
    is_tmux: bool,
    mut options: QueryStdioOptions,
) -> Result<(Option<ProtocolType>, Option<FontSize>, Vec<Capability>)> {
    // Send several control sequences at once:
    // `_Gi=...`: Kitty graphics support.
    // `[c`: Capabilities including sixels.
    // `[16t`: Cell-size (perhaps we should also do `[14t`).
    // `[1337n`: iTerm2 (some terminals implement the protocol but sadly not this custom CSI)
    // `[5n`: Device Status Report, implemented by all terminals, ensure that there is some
    // response and we don't hang reading forever.
    let timeout_ms = options.timeout_ms;

    #[cfg(not(windows))]
    {
        let stdio = options.stdio.take();
        let (stdin, stdout) = stdio
            .as_ref()
            .map(|(stdin, stdout)| (stdin.as_fd(), stdout.as_fd()))
            .unwrap_or_else(|| (rustix::stdio::stdin(), rustix::stdio::stdout()));

        let disable_raw_mode = enable_raw_mode(stdin)?;
        let query = Parser::query(is_tmux, options);
        let responses = rustix::io::write(stdout, query.as_bytes())
            .map_err(Errors::from)
            .and_then(|_| poll_and_parse(stdin, timeout_ms));

        disable_raw_mode()?;
        interpret_parser_responses(responses?)
    }
    #[cfg(windows)]
    {
        use std::io::Write as _;
        let disable_raw_mode = enable_raw_mode()?;
        let query = Parser::query(is_tmux, options);
        let mut stdout = io::stdout();
        let responses = stdout
            .write_all(query.as_bytes())
            .and_then(|_| stdout.flush())
            .map_err(Errors::from)
            .and_then(|_| poll_and_parse(timeout_ms));

        disable_raw_mode()?;
        interpret_parser_responses(responses?)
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
            let mut more_caps = parser.push(char::from(*ch));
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
    use std::assert_eq;

    use crate::protocol::kitty::KittyOptions;
    #[cfg(not(windows))]
    use std::os::fd::OwnedFd;

    use crate::{
        FontSize,
        picker::{Capability, Picker, ProtocolType, cap_parser::QueryStdioOptions},
    };

    use super::{cap_parser::Response, interpret_parser_responses};

    /// Exercises the probe end to end: `Parser::query` writes a real object and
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

        // Parser::query is what actually writes the SHM object with that name.
        let _ = super::cap_parser::Parser::query(
            false,
            QueryStdioOptions {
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
        let result = super::query_with_timeout(false, options);

        assert!(matches!(result, Err(Errors::NoStdinResponse)));
        assert!(tcgetattr(&slave).unwrap().local_modes.contains(modes));
    }

    #[test]
    fn test_cycle_protocol() {
        let mut proto = ProtocolType::Halfblocks;
        proto = proto.next();
        assert_eq!(proto, ProtocolType::Sixel);
        proto = proto.next();
        assert_eq!(proto, ProtocolType::Kitty);
        proto = proto.next();
        assert_eq!(proto, ProtocolType::Iterm2);
        proto = proto.next();
        assert_eq!(proto, ProtocolType::Halfblocks);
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

        picker.capabilities = vec![Capability::KittyCompression, Capability::KittySharedMemory];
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

        picker.capabilities = vec![Capability::KittySharedMemory];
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
    fn test_serde_picker_without_kitty_alternate_ids_still_loads() {
        let mut picker = Picker::halfblocks();
        picker.set_kitty_alternate_ids(true);
        let mut json = serde_json::to_value(&picker).unwrap();
        assert_eq!(json["kitty_alternate_ids"], true);

        // A picker serialized before the field existed.
        json.as_object_mut().unwrap().remove("kitty_alternate_ids");
        let loaded: Picker = serde_json::from_value(json).unwrap();
        assert!(!loaded.kitty_options().alternate_ids);
    }

    #[test]
    fn test_tmux_detected_reflects_is_tmux() {
        let mut picker = Picker {
            font_size: FontSize::new(10, 20),
            protocol_type: ProtocolType::Kitty,
            background_color: None,
            is_tmux: true,
            capabilities: Vec::new(),
            kitty_alternate_ids: false,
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

    #[test]
    fn test_interpret_parser_responses_text_sizing_protocol() {
        let (_, _, caps) = interpret_parser_responses(vec![
            // Example response from Kitty.
            Response::CursorPositionReport(1, 1),
            Response::CursorPositionReport(3, 1),
            Response::CursorPositionReport(5, 1),
        ])
        .unwrap();
        assert!(caps.contains(&Capability::TextSizingProtocol));
    }

    #[test]
    fn test_interpret_parser_responses_text_sizing_protocol_incomplete() {
        let (_, _, caps) = interpret_parser_responses(vec![
            // Example response from Foot, notably moves 2 columns only on `w=2` query, but not
            // `s=2`.
            Response::CursorPositionReport(1, 22),
            Response::CursorPositionReport(3, 22),
            Response::CursorPositionReport(4, 22),
        ])
        .unwrap();
        assert!(!caps.contains(&Capability::TextSizingProtocol));
    }

    #[test]
    fn test_interpret_parser_responses_device_cell_size_wins() {
        let (_, font_size, _) = interpret_parser_responses(vec![
            // Example response from iTerm2 on a Retina display.
            Response::CellSize(Some((8, 17))),
            Response::DeviceCellSize(16, 34),
            Response::Status,
        ])
        .unwrap();
        let font_size = font_size.unwrap();
        assert_eq!((font_size.width, font_size.height), (16, 34));
    }
}
