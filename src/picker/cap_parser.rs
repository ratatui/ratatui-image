//! Terminal stdio query parser module.
use std::fmt::Write;
#[cfg(not(windows))]
use std::os::fd::OwnedFd;

use crate::picker::{ProtocolType, STDIN_READ_TIMEOUT_MILLIS};

/// Incremental parser for the terminal's replies to [`Parser::query`].
///
/// Feed it the raw bytes read from the terminal, one at a time, with [`Parser::push`]. It is a
/// small state machine in the style of the ECMA-48 / DEC ANSI parser, and recognizes exactly the
/// replies this crate asks for. Everything else is skipped without being buffered.
///
/// Two families of sequences are handled differently, because that's how the protocol is built:
///
/// - **CSI** (`ESC [ ...`): what the reply *is* is only known from its final byte (`c`, `t`,
///   `R`, `n`), so the parameters are buffered and dispatched once it arrives.
/// - **Strings** (OSC `ESC ]`, DCS `ESC P`, APC `ESC _`): what the reply *is* is known from the
///   first few bytes, so the header is recognized first, and only the payload of replies we
///   care about is buffered. They end with BEL (OSC only) or ST (`ESC \`).
///
/// An ESC byte always aborts whatever came before it, except inside a string, where it may be
/// the start of the ST terminator.
#[derive(Default)]
pub struct Parser {
    state: State,
    /// Bytes of the current sequence. In CSI: the marker and parameters. In a string header: the
    /// discriminating prefix. In a string body: the payload. Empty otherwise.
    buf: Vec<u8>,
}

/// Upper bound of buffered payload bytes. Anything longer is not a reply we asked for.
const MAX_BUF: usize = 512;
/// Upper bound of a string header (`Gi=31`, `1337`, `>|`), before the payload starts.
const MAX_HEADER: usize = 16;

const ESC_BYTE: u8 = 0x1b;
const BEL_BYTE: u8 = 0x07;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    /// Not in a sequence. Everything except ESC is ignored.
    #[default]
    Ground,
    /// Saw ESC. The next byte says which kind of sequence this is.
    Escape,
    /// Inside `ESC [`. Collecting parameters until a final byte.
    Csi,
    /// Inside a string sequence.
    Str(StrState),
    /// Inside a string sequence, and the last byte was ESC: `\` ends it, anything else aborts it.
    StrEsc(StrState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrState {
    /// Reading the prefix that says which reply this is.
    Header(Intro),
    /// The reply is one we asked for: collecting its payload.
    Body(Reply),
    /// Not a reply we care about: ignore until the terminator.
    Skip(Intro),
}

/// How a string sequence was introduced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Intro {
    /// `ESC ]`
    Osc,
    /// `ESC P`
    Dcs,
    /// `ESC _`
    Apc,
}

/// The string replies we ask for, and so the only ones whose payload is collected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    /// `OSC 11 ; rgb:RRRR/GGGG/BBBB`
    Background,
    /// `OSC 1337 ; ReportCellSize=height;width[;scale]`
    ITerm2CellSize,
    /// `DCS > | name version`
    XtVersion,
    /// `APC G i=<id> ; OK`
    Kitty(KittyProbe),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KittyProbe {
    Graphics,
    Compression,
    SharedMemory,
}

impl Reply {
    fn intro(self) -> Intro {
        match self {
            Reply::Background | Reply::ITerm2CellSize => Intro::Osc,
            Reply::XtVersion => Intro::Dcs,
            Reply::Kitty(_) => Intro::Apc,
        }
    }
}

impl StrState {
    fn intro(self) -> Intro {
        match self {
            StrState::Header(intro) | StrState::Skip(intro) => intro,
            StrState::Body(reply) => reply.intro(),
        }
    }
}

#[derive(Debug, PartialEq, Clone)]
pub enum Response {
    Kitty,
    Sixel,
    RectangularOps,
    KittyCompression,
    KittySharedMemory,
    CellSize(u16, u16),
    ITerm2CellSize(f64, f64, Option<f64>),
    CursorPositionReport(u16, u16),
    Background(u8, u8, u8),
    Status,
    ITerm2,
    /// The reply to Device Attributes 2 came from tmux itself.
    Tmux,
    /// XTVERSION: terminal name and version, like `WezTerm 20240203-110809-5046fc22`.
    XtVersion(String),
}

/// Extra query options
pub struct QueryStdioOptions {
    /// Timeout for the stdio query in milliseconds.
    pub timeout_ms: i32,
    /// Query for [Text Sizing Protocol]. The result can be checked by searching for
    /// [crate::picker::Capability::TextSizingProtocol] in [crate::picker::Picker::capabilities].
    ///
    /// [Text Sizing Protocol] <https://sw.kovidgoyal.net/kitty/text-sizing-protocol//>
    pub text_sizing_protocol: bool,
    /// Query the terminal background color. The result will be
    /// [`crate::picker::Capability::Background`], with the RGB value, in the capabilities.
    ///
    /// For example, sixels have binary transparency which can make PNG images with an alpha
    /// channel look quite bad. If the protocol is [`ProtocolType::Sixel`], and a
    /// [`crate::picker::Capability::Background`] has been found, then it is possible to overlay
    /// the [`image::RgbaImage`] over a flat rectangle with the background color before passing it
    /// to [`crate::picker::Picker`]. This gives the effect of the alpha channel without an actual
    /// alpha channel.
    pub terminal_background_color_osc: bool,
    /// Blacklist protocols from the detection query. Currently only [ProtocolType::Kitty] has any
    /// effect on the query, the rest must be done when interpreting the responses.
    pub blacklist_protocols: Vec<ProtocolType>,
    /// Probe for, and use, kitty's `o=z` zlib transmission compression.
    ///
    /// **Off by default, and you probably want it off.** It optimises for
    /// bandwidth at the cost of render latency: every transmit is deflated
    /// first, which on a large photographic image costs tens to hundreds of
    /// milliseconds of CPU per (re)transmit, and the terminal must inflate it
    /// before it can draw. Turn it on when the link to the terminal is the
    /// bottleneck, such as over SSH, and the images compress well (flat
    /// colour, UI, pixel art).
    pub kitty_compression: bool,
    /// Probe POSIX shared memory objects for kitty image transmission instead of inline base64,
    /// and use it if available.
    ///
    /// The SHM filename is a 128 bit random number, which fits in 22 Base64 characters.
    /// This is below macos' 31 byte filename limit.
    ///
    /// The stdio query writes a one-pixel object under that name and asks the terminal to read it
    /// back with the protocol's own query action (`a=q`).
    ///
    /// [`crate::picker::Capability::KittySharedMemory`] is reported only where the terminal
    /// answered `OK`. The [`crate::picker::Picker`] instance picks this up and will use it
    /// automatically.
    ///
    /// See <https://sw.kovidgoyal.net/kitty/graphics-protocol/#the-transmission-medium>.
    ///
    /// The probe's own object is unlinked with a drop guard once its replies are read, regardless
    /// of the terminal's answer or behaviour.
    /// For a successful transmit, this is a no-op. If the terminal didn't unlink it, then it also
    /// should not have read it back.
    ///
    /// The name is `/rtui-` and those 22 characters, in URL-safe Base64 without padding: a fresh
    /// one from [`QueryStdioOptions::probe_kitty_smo`].
    pub kitty_shared_memory_object: Option<String>,
    /// Use specific file descriptors instead of [`std::io::stdin()`] and [`std::io::stdout()`].
    ///
    /// Can be useful if stdio is already being used for piped data.
    ///
    /// Not supported on windows.
    ///
    /// ```rust
    /// # use ratatui_image::picker::cap_parser::QueryStdioOptions;
    /// let options = QueryStdioOptions {
    ///     #[cfg(not(windows))]
    ///     stdio: QueryStdioOptions::stdio_dev_tty().ok(),
    ///     ..Default::default()
    /// };
    /// ```
    ///
    /// See `examples/dump.rs` for a program that reads data from stdin, and directly writes the
    /// output to stdout, by using `/dev/tty`.
    #[cfg(not(windows))]
    pub stdio: Option<(OwnedFd, OwnedFd)>,
}

impl QueryStdioOptions {
    /// A fresh name for [`QueryStdioOptions::kitty_shared_memory_object`], in the scheme its
    /// transmits use.
    #[cfg(not(windows))]
    pub fn probe_kitty_smo() -> Option<String> {
        let filename = crate::protocol::kitty::generate_shm_name();
        Some(filename)
    }
    /// Helper for creating the stdin and stdout pair from `/dev/tty`.
    #[cfg(not(windows))]
    pub fn stdio_dev_tty() -> std::io::Result<(OwnedFd, OwnedFd)> {
        let fd = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map(OwnedFd::from)?;
        Ok((fd.try_clone()?, fd))
    }
}

impl Default for QueryStdioOptions {
    fn default() -> Self {
        Self {
            timeout_ms: STDIN_READ_TIMEOUT_MILLIS,
            text_sizing_protocol: false,
            terminal_background_color_osc: false,
            blacklist_protocols: Vec::new(),
            kitty_compression: false,
            kitty_shared_memory_object: None,
            #[cfg(not(windows))]
            stdio: None,
        }
    }
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tmux requires escapes to be escaped, and some special start/end sequences.
    ///
    /// Returns start, escape, and end for tmux wrapping.
    pub fn tmux_start_escape_end(is_tmux: bool) -> (&'static str, &'static str, &'static str) {
        match is_tmux {
            false => ("", "\x1b", ""),
            true => ("\x1bPtmux;", "\x1b\x1b", "\x1b\\"),
        }
    }

    pub fn query(is_tmux: bool, options: &QueryStdioOptions) -> String {
        let (start, escape, end) = Parser::tmux_start_escape_end(is_tmux);

        let mut buf = String::with_capacity(100);
        buf.push_str(start);

        if !options.blacklist_protocols.contains(&ProtocolType::Kitty) {
            // Kitty graphics
            write!(buf, "{escape}_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA{escape}\\").unwrap();

            if options.kitty_compression {
                // Kitty graphics transmission compression: the same one-pixel query
                // with the payload deflated and `o=z` set. Its own image id tells the
                // two replies apart. A successful reply will add `KittyCompression` to
                // the capabilities.
                const PROBE: &str = "eJxjYGAAAAADAAE="; // base64_simd::STANDARD.encode_to_string(zlib(&[0, 0, 0]))
                write!(
                    buf,
                    "{escape}_Gi=32,s=1,v=1,a=q,t=d,f=24,o=z;{PROBE}{escape}\\"
                )
                .unwrap();
            }

            // Kitty shared memory transmission: probed by writing the same one RGBA
            // pixel a real `t=s` transmit would, through the same two primitives
            // (`kitty::generate_shm_name` + `kitty::shm_write`) a real transmit uses - not
            // `kitty::transmit_shm` itself, since that builds a real `a=T` display
            // escape and this probe needs the protocol's own `a=q` query shape
            // wrapped around the same object instead.
            // A successful reply adds `KittySharedMemory` to the capabilities.
            // The SMO itself is unlinked by the caller or the terminal.
            #[cfg(not(windows))]
            if let Some(filename) = &options.kitty_shared_memory_object {
                const PIXEL: [u8; 4] = [0, 0, 0, 0];
                if crate::protocol::kitty::shm_write(filename, &PIXEL).is_ok() {
                    write!(buf, "{escape}_Gi=33,s=1,v=1,a=q,t=s,f=32;").unwrap();
                    base64_simd::STANDARD.encode_append(filename.as_bytes(), &mut buf);
                    write!(buf, "{escape}\\").unwrap();
                }
            }
        }

        // Device Attributes Report 1. Includes Sixel support, and in some cases iTerm2 support.
        write!(buf, "{escape}[c").unwrap();

        if !is_tmux {
            // Device Attributes Report 2. Only to find out if we are inside tmux, which answers
            // this itself (with `>84;0;0`, 84 being "T") instead of forwarding it to the terminal.
            // The caller then repeats the query wrapped for tmux, if so.
            write!(buf, "{escape}[>c").unwrap();
        }

        // XTVERSION: terminal name and version. Inside tmux only the wrapped copy of this query
        // reaches the terminal, tmux answers the plain one itself with its own name.
        write!(buf, "{escape}[>q").unwrap();

        // Font size in pixels
        write!(buf, "{escape}[16t").unwrap();

        const BEL: &str = "\u{7}";

        // Signal for iTerm2 protocol support.
        // The font size units of this reply is in points, with an optional scale (display) factor.
        // Ironically, we only need this information to work around iTerm2 *terminal* also wrongly
        // replying to [16t in point size.
        write!(buf, "{escape}]1337;ReportCellSize{BEL}").unwrap();

        if options.terminal_background_color_osc {
            // Background color
            write!(buf, "{escape}]11;?{BEL}").unwrap();
        }

        if options.text_sizing_protocol {
            // Send CPR (Cursor Position Report) and Text Sizing Protocol commands.
            // https://sw.kovidgoyal.net/kitty/text-sizing-protocol/#detecting-if-the-terminal-supports-this-protocol
            // We need to write a CPR, a resized space, and CPR again, to see if it moved the cursor
            // correctly with extra width.
            // Do it again for the scaling part of the protocol.
            // See [Picker::interpret_parser_responses] for how the responses are interpreted - it
            // differs slightly from the spec!
            write!(
                buf,
                "{escape}[6n{escape}]66;w=2; {BEL}{escape}[6n{escape}]66;s=2; {BEL}{escape}[6n"
            )
            .unwrap();
        }

        // End with Device Status Report, implemented by all terminals, ensure that there is some
        // response and we don't hang reading forever.
        write!(buf, "{escape}[5n").unwrap();

        write!(buf, "{end}").unwrap();
        buf
    }

    /// Feed the next byte read from the terminal. Returns the responses it completed, if any.
    pub fn push(&mut self, b: u8) -> Vec<Response> {
        match self.state {
            State::Ground => {
                if b == ESC_BYTE {
                    self.begin(State::Escape);
                }
            }
            State::Escape => match b {
                b'[' => self.begin(State::Csi),
                b']' => self.begin(State::Str(StrState::Header(Intro::Osc))),
                b'P' => self.begin(State::Str(StrState::Header(Intro::Dcs))),
                b'_' => self.begin(State::Str(StrState::Header(Intro::Apc))),
                ESC_BYTE => {}
                _ => self.begin(State::Ground),
            },
            State::Csi => match b {
                ESC_BYTE => self.begin(State::Escape),
                // Parameters, and the private markers `?` `>`, and intermediates.
                0x20..=0x3f => {
                    if !self.collect(b) {
                        self.begin(State::Ground);
                    }
                }
                // Final byte.
                0x40..=0x7e => {
                    let responses = self.dispatch_csi(b);
                    self.begin(State::Ground);
                    return responses;
                }
                _ => self.begin(State::Ground),
            },
            State::Str(s) => match b {
                ESC_BYTE => self.state = State::StrEsc(s),
                BEL_BYTE if s.intro() == Intro::Osc => return self.end_string(s),
                _ => self.string_byte(s, b),
            },
            State::StrEsc(s) => {
                if b == b'\\' {
                    return self.end_string(s);
                }
                // Not ST: the string was cut off, and this byte follows a new ESC.
                self.begin(State::Escape);
                return self.push(b);
            }
        }
        vec![]
    }

    /// Switch state and drop whatever was collected.
    fn begin(&mut self, state: State) {
        self.buf.clear();
        self.state = state;
    }

    /// Returns false if the buffer is full.
    fn collect(&mut self, b: u8) -> bool {
        if self.buf.len() >= MAX_BUF {
            return false;
        }
        self.buf.push(b);
        true
    }

    fn dispatch_csi(&self, final_byte: u8) -> Vec<Response> {
        // The buffer only holds bytes 0x20..=0x3f, so it is ASCII.
        let Ok(params) = std::str::from_utf8(&self.buf) else {
            return vec![];
        };
        match (final_byte, params) {
            // Device Status Report: "terminal OK".
            (b'n', "0") => vec![Response::Status],
            // Device Attributes 1: `?id;feature;feature...`
            (b'c', p) if p.starts_with('?') => p[1..]
                .split(';')
                .filter_map(|feature| match feature {
                    "4" => Some(Response::Sixel),
                    "28" => Some(Response::RectangularOps),
                    // Only bobcat terminal is known to send 1337.
                    "1337" => Some(Response::ITerm2),
                    _ => None,
                })
                .collect(),
            // Device Attributes 2: `>type;version;rom`. Only tmux's type, 84, matters.
            (b'c', p) if p.starts_with('>') => {
                if p[1..].split(';').next() == Some("84") {
                    vec![Response::Tmux]
                } else {
                    vec![]
                }
            }
            // Font size in pixels: `6;height;width`. Other `t` reports are not cell sizes.
            (b't', p) => {
                let mut fields = p.split(';');
                let (Some("6"), Some(h), Some(w), None) =
                    (fields.next(), fields.next(), fields.next(), fields.next())
                else {
                    return vec![];
                };
                match (h.parse::<u16>(), w.parse::<u16>()) {
                    (Ok(h), Ok(w)) if h > 0 && w > 0 => vec![Response::CellSize(w, h)],
                    _ => vec![],
                }
            }
            // Cursor Position Report: `row;column`. Reported as (column, row).
            (b'R', p) => {
                let mut fields = p.split(';');
                let (Some(row), Some(col), None) = (fields.next(), fields.next(), fields.next())
                else {
                    return vec![];
                };
                match (row.parse::<u16>(), col.parse::<u16>()) {
                    (Ok(row), Ok(col)) => vec![Response::CursorPositionReport(col, row)],
                    _ => vec![],
                }
            }
            _ => vec![],
        }
    }

    /// A byte inside a string sequence, that is neither ESC nor a terminator.
    fn string_byte(&mut self, s: StrState, b: u8) {
        match s {
            StrState::Skip(_) => {}
            StrState::Body(reply) => {
                // A reply that doesn't fit is dropped, except free text, where a prefix is still
                // useful: keep what fits and ignore the rest up to the terminator.
                if !self.collect(b) && reply != Reply::XtVersion {
                    self.begin(State::Str(StrState::Skip(reply.intro())));
                }
            }
            StrState::Header(intro) => self.header_byte(intro, b),
        }
    }

    /// Recognize which reply a string is from its first bytes.
    fn header_byte(&mut self, intro: Intro, b: u8) {
        let skip = State::Str(StrState::Skip(intro));
        match intro {
            // `OSC <number> ;`
            Intro::Osc => match b {
                b'0'..=b'9' if self.buf.len() < MAX_HEADER => self.buf.push(b),
                b';' => {
                    let next = match &self.buf[..] {
                        b"11" => StrState::Body(Reply::Background),
                        b"1337" => StrState::Body(Reply::ITerm2CellSize),
                        _ => StrState::Skip(intro),
                    };
                    self.begin(State::Str(next));
                }
                _ => self.begin(skip),
            },
            // `DCS > |`
            Intro::Dcs => {
                const XTVERSION: &[u8] = b">|";
                self.buf.push(b);
                if self.buf == XTVERSION {
                    self.begin(State::Str(StrState::Body(Reply::XtVersion)));
                } else if !XTVERSION.starts_with(&self.buf) {
                    self.begin(skip);
                }
            }
            // `APC G i=<id> ;`
            Intro::Apc => match b {
                b';' => {
                    let next = match &self.buf[..] {
                        b"Gi=31" => StrState::Body(Reply::Kitty(KittyProbe::Graphics)),
                        b"Gi=32" => StrState::Body(Reply::Kitty(KittyProbe::Compression)),
                        b"Gi=33" => StrState::Body(Reply::Kitty(KittyProbe::SharedMemory)),
                        _ => StrState::Skip(intro),
                    };
                    self.begin(State::Str(next));
                }
                _ if self.buf.len() < MAX_HEADER => self.buf.push(b),
                _ => self.begin(skip),
            },
        }
    }

    /// The terminator of a string arrived: parse its payload, if it was a reply we asked for.
    fn end_string(&mut self, s: StrState) -> Vec<Response> {
        let responses = match s {
            StrState::Body(reply) => self.parse_body(reply),
            StrState::Header(_) | StrState::Skip(_) => vec![],
        };
        self.begin(State::Ground);
        responses
    }

    fn parse_body(&self, reply: Reply) -> Vec<Response> {
        let body = match std::str::from_utf8(&self.buf) {
            Ok(body) => body,
            // The buffer was cut off in the middle of a character: keep the whole ones.
            Err(e) if e.error_len().is_none() && reply == Reply::XtVersion => {
                std::str::from_utf8(&self.buf[..e.valid_up_to()]).unwrap_or_default()
            }
            Err(_) => return vec![],
        };
        let response = match reply {
            Reply::Background => parse_rgb(body).map(|(r, g, b)| Response::Background(r, g, b)),
            Reply::ITerm2CellSize => body
                .strip_prefix("ReportCellSize=")
                .and_then(device_cell_size),
            Reply::XtVersion => (!body.is_empty()).then(|| Response::XtVersion(body.to_owned())),
            Reply::Kitty(probe) => (body == "OK").then_some(match probe {
                KittyProbe::Graphics => Response::Kitty,
                KittyProbe::Compression => Response::KittyCompression,
                KittyProbe::SharedMemory => Response::KittySharedMemory,
            }),
        };
        response.into_iter().collect()
    }
}

/// Parse `height;width[;scale]`, in points and scale, as floating point numbers.
/// Scale is optional. Picker later ignores everything but scale=2.0, but that's not the parser's concern.
fn device_cell_size(fields: &str) -> Option<Response> {
    let mut values = fields.split(';').map(|value| value.parse::<f64>().ok());
    let height = values.next()??;
    let width = values.next()??;
    let scale = values.next().flatten();
    Some(Response::ITerm2CellSize(width, height, scale))
}

/// Parse `rgb:R/G/B`, with 1 to 4 hex digits per channel (X11 color spec), scaled to 8 bits.
fn parse_rgb(body: &str) -> Option<(u8, u8, u8)> {
    let mut channels = body.strip_prefix("rgb:")?.split('/');
    let (r, g, b) = (channels.next()?, channels.next()?, channels.next()?);
    if channels.next().is_some() {
        return None;
    }
    fn channel(hex: &str) -> Option<u8> {
        if !(1..=4).contains(&hex.len()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        let max = (1u32 << (4 * hex.len())) - 1;
        Some(((value * 255 + max / 2) / max) as u8)
    }
    Some((channel(r)?, channel(g)?, channel(b)?))
}

#[cfg(test)]
mod tests {
    use std::assert_eq;

    use super::{Parser, QueryStdioOptions, Response};
    use crate::picker::ProtocolType;

    fn parse(response: &str) -> Vec<Response> {
        let mut parser = Parser::new();
        let mut caps: Vec<Response> = vec![];
        for b in response.bytes() {
            caps.append(&mut parser.push(b));
        }
        caps
    }

    #[test]
    fn test_parse_all() {
        let caps =
            parse("\x1b_Gi=31;OK\x1b\\\x1b[?64;4c\x1b[6;7;14t\x1b[6;6R\x1b[7;7R\x1b[6;6R\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::Kitty,
                Response::Sixel,
                Response::CellSize(14, 7),
                Response::CursorPositionReport(6, 6),
                Response::CursorPositionReport(7, 7),
                Response::CursorPositionReport(6, 6),
                Response::Status,
            ],
        );
    }

    #[test]
    fn test_parse_only_garbage() {
        let caps = parse("\x1bhonkey\x1btonkey\x1b[42\x1b\\");
        assert_eq!(caps, vec![]);
    }

    #[test]
    fn test_parse_preceding_garbage() {
        let caps = parse("\x1bgarbage...\x1b[?64;5c\x1b[0n");
        assert_eq!(caps, vec![Response::Status]);
    }

    #[test]
    fn test_parse_inner_garbage() {
        let caps = parse("\x1b[6;7;14t\x1bgarbage...\x1b[?64;5c\x1b[0n");
        assert_eq!(caps, vec![Response::CellSize(14, 7), Response::Status]);
    }

    #[test]
    fn test_parse_iterm2_report_cell_size() {
        let caps = parse("\x1b[6;17;8t\x1b]1337;ReportCellSize=17;8;2\x1b\\\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::CellSize(8, 17),
                Response::ITerm2CellSize(8.0, 17.0, Some(2.0)),
                Response::Status,
            ],
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_without_scale() {
        let caps = parse("\x1b]1337;ReportCellSize=17.5;8.25\x07\x1b[0n");
        assert_eq!(
            caps,
            vec![Response::ITerm2CellSize(8.25, 17.5, None), Response::Status]
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_garbage() {
        let caps = parse("\x1b]1337;ReportCellSize=0;x;2\x07\x1b[0n");
        assert_eq!(caps, vec![Response::Status]);
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_garbage_scale() {
        let caps = parse("\x1b]1337;ReportCellSize=17;8;x\x07\x1b[0n");
        assert_eq!(
            caps,
            vec![Response::ITerm2CellSize(8.0, 17.0, None), Response::Status]
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_bel_and_st_terminators() {
        let bel = parse("\x1b]1337;ReportCellSize=17;8;2\x07");
        let st = parse("\x1b]1337;ReportCellSize=17;8;2\x1b\\");
        assert_eq!(bel, vec![Response::ITerm2CellSize(8.0, 17.0, Some(2.0))]);
        assert_eq!(bel, st);
    }

    #[test]
    fn test_parse_da1_iterm2_flag() {
        // Bobcat advertises iTerm2 images as `1337` next to sixel `4`.
        let caps = parse("\x1b[?62;4;1337c\x1b[0n");
        assert_eq!(
            caps,
            vec![Response::Sixel, Response::ITerm2, Response::Status]
        );
    }

    #[test]
    fn test_parse_da1_iterm2_flag_matches_exactly() {
        assert_eq!(parse("\x1b[?62;13370;133c"), vec![]);
        assert_eq!(parse("\x1b[?65;22;52c"), vec![]);
    }

    #[test]
    fn test_query_asks_for_iterm2_cell_size() {
        let q = Parser::query(false, &QueryStdioOptions::default());
        assert!(q.contains("\x1b]1337;ReportCellSize\x07"), "{q:?}");
    }

    #[test]
    fn test_parse_xtversion() {
        let caps = parse("\x1bP>|WezTerm 20240203-110809\x1b\\\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::XtVersion("WezTerm 20240203-110809".to_string()),
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_xtversion_between_other_replies() {
        let caps = parse("\x1b[6;7;14t\x1bP>|kitty(0.35.2)\x1b\\\x1b[?64;4c\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::CellSize(14, 7),
                Response::XtVersion("kitty(0.35.2)".to_string()),
                Response::Sixel,
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_empty_xtversion_is_ignored() {
        assert_eq!(parse("\x1bP>|\x1b\\\x1b[0n"), vec![Response::Status]);
    }

    #[test]
    fn test_query_asks_xtversion_inside_and_outside_tmux() {
        let options = QueryStdioOptions::default();
        assert!(Parser::query(false, &options).contains("\x1b[>q"));
        assert!(Parser::query(true, &options).contains("\x1b\x1b[>q"));
    }

    #[test]
    fn test_parse_da2_from_tmux() {
        let caps = parse("\x1b[>84;0;0c\x1b[0n");
        assert_eq!(caps, vec![Response::Tmux, Response::Status]);
    }

    #[test]
    fn test_parse_da2_from_other_terminals_is_ignored_and_does_not_swallow_replies() {
        // Kitty, VTE, xterm.
        for da2 in ["\x1b[>1;4000;44c", "\x1b[>65;7600;1c", "\x1b[>41;388;0c"] {
            let caps = parse(&format!("{da2}\x1b[6;7;14t\x1b[0n"));
            assert_eq!(caps, vec![Response::CellSize(14, 7), Response::Status]);
        }
    }

    #[test]
    fn test_query_asks_da2_only_outside_tmux() {
        let options = QueryStdioOptions::default();
        assert!(Parser::query(false, &options).contains("\x1b[>c"));
        assert!(!Parser::query(true, &options).contains("[>c"));
    }

    #[test]
    fn test_query_always_asks_da1() {
        // DA1 carries both the sixel and the iTerm2 (Bobcat) flags.
        for blacklist in [
            vec![],
            vec![ProtocolType::Sixel],
            vec![ProtocolType::Sixel, ProtocolType::Iterm2],
        ] {
            let options = QueryStdioOptions {
                blacklist_protocols: blacklist,
                ..Default::default()
            };
            assert!(Parser::query(false, &options).contains("\x1b[c"));
        }
    }

    /// The compression probe is off by default: it costs nothing when the
    /// caller never asked for it, and `Capability::KittyCompression` can only
    /// ever appear where the probe was sent.
    #[test]
    fn test_query_omits_compression_probe_by_default() {
        let q = Parser::query(false, &QueryStdioOptions::default());
        assert!(
            !q.contains("_Gi=32"),
            "the compression probe must be opt-in: {q}"
        );
    }

    /// The compression probe is the kitty probe with a deflated payload, and the
    /// terminal is asked rather than assumed: one that answers the plain query
    /// but cannot inflate would drop every compressed image on the floor.
    #[test]
    fn test_query_carries_a_compressed_probe_when_opted_in() {
        let q = Parser::query(
            false,
            &QueryStdioOptions {
                kitty_compression: true,
                ..Default::default()
            },
        );
        let (_, rest) = q
            .split_once("\x1b_Gi=32,s=1,v=1,a=q,t=d,f=24,o=z;")
            .expect("the compressed probe is in the query");
        let (payload, _) = rest.split_once("\x1b\\").expect("the probe is terminated");

        // The payload has to be a real zlib stream of the one pixel `s=1,v=1`
        // and `f=24` promise, or the answer means nothing.
        let bytes = base64_simd::STANDARD
            .decode_to_vec(payload)
            .expect("the probe payload is base64");
        let mut raw = Vec::new();
        std::io::copy(&mut flate2::read::ZlibDecoder::new(&bytes[..]), &mut raw)
            .expect("the probe payload is one zlib stream");
        assert_eq!(raw, vec![0, 0, 0], "one RGB pixel, as f=24 s=1 v=1 says");
    }

    #[test]
    fn test_parse_compression_response() {
        assert_eq!(
            parse("\x1b_Gi=31;OK\x1b\\\x1b_Gi=32;OK\x1b\\\x1b[0n"),
            vec![
                Response::Kitty,
                Response::KittyCompression,
                Response::Status
            ],
        );
    }

    /// A terminal that does kitty graphics but not compression answers the
    /// second probe with an error code, and must yield no capability at all —
    /// this is the case the whole probe exists for.
    #[test]
    fn test_parse_compression_refused() {
        assert_eq!(
            parse("\x1b_Gi=31;OK\x1b\\\x1b_Gi=32;EINVAL:bad\x1b\\\x1b[0n"),
            vec![Response::Kitty, Response::Status],
        );
    }

    /// The shared memory probe is off by default, so
    /// `Capability::KittySharedMemory` can only ever appear where the probe was
    /// sent, and no object is created to clean up either.
    #[test]
    fn test_query_omits_shared_memory_probe_by_default() {
        let q = Parser::query(false, &QueryStdioOptions::default());
        assert!(
            !q.contains("_Gi=33"),
            "the shared memory probe must be opt-in: {q}"
        );
    }

    /// The shared memory probe is the kitty probe with `t=s`, and its payload is
    /// the NAME of a real object this call just wrote a pixel into — not a
    /// placeholder — rather than pixels: a terminal on another machine cannot
    /// open it, which is the whole point of asking. `query` hands the name back
    /// so the caller can clean it up once the replies are read (see
    /// `QueryStdioOptions::kitty_shared_memory_object`'s doc).
    #[test]
    #[cfg(not(windows))]
    fn test_query_shared_memory_probe_writes_a_real_object_for_cleanup() {
        let probe =
            QueryStdioOptions::probe_kitty_smo().expect("this platform writes shared memory");
        let name = probe.clone();

        let q = Parser::query(
            false,
            &QueryStdioOptions {
                kitty_shared_memory_object: Some(probe),
                ..Default::default()
            },
        );

        let (_, rest) = q
            .split_once("\x1b_Gi=33,s=1,v=1,a=q,t=s,f=32;")
            .expect("the shared memory probe is in the query");
        let (payload, _) = rest.split_once("\x1b\\").expect("the probe is terminated");
        let decoded = base64_simd::STANDARD
            .decode_to_vec(payload)
            .expect("the probe payload is base64");
        let decoded = String::from_utf8(decoded).expect("the probe payload is an object name");
        assert_eq!(
            decoded, name,
            "the escape names the exact object this call created"
        );
        assert!(
            name.starts_with("/rtui-"),
            "the same prefix a real transmit uses: {name}"
        );

        // The object is real, and holds the one RGBA pixel the probe promises
        // (`f=32,s=1,v=1`) — not merely a name nothing backs.
        let fd = rustix::shm::open(
            name.as_str(),
            rustix::shm::OFlags::RDONLY,
            rustix::fs::Mode::empty(),
        )
        .expect("the query wrote the object before naming it");
        let size = rustix::fs::fstat(&fd).expect("stat the object").st_size;
        assert!(size >= 4, "one RGBA pixel, got {size} bytes");
        drop(fd);

        // `query` only writes; cleanup is the caller's job (`Picker` unlinks it
        // once the query's replies are read). Play that part here.
        rustix::shm::unlink(name.as_str()).expect("the caller can unlink what query wrote");
    }

    #[test]
    fn test_parse_shared_memory_response() {
        assert_eq!(
            parse("\x1b_Gi=31;OK\x1b\\\x1b_Gi=33;OK\x1b\\\x1b[0n"),
            vec![
                Response::Kitty,
                Response::KittySharedMemory,
                Response::Status
            ],
        );
    }

    /// A terminal that cannot reach the object — anything remote — answers with
    /// an error, and must yield no capability: transmitting to it anyway would
    /// draw nothing at all.
    #[test]
    fn test_parse_shared_memory_refused() {
        assert_eq!(
            parse("\x1b_Gi=31;OK\x1b\\\x1b_Gi=33;EBADF:no such file\x1b\\\x1b[0n"),
            vec![Response::Kitty, Response::Status],
        );
    }

    #[test]
    fn test_parse_ignores_other_t_reports() {
        // Window pixel size (`4`) and text area size in characters (`8`) are not the cell size.
        assert_eq!(
            parse("\x1b[4;700;1400t\x1b[8;24;80t\x1b[0n"),
            vec![Response::Status]
        );
        assert_eq!(
            parse("\x1b[6;7;14;3t\x1b[6;7t\x1b[0n"),
            vec![Response::Status]
        );
    }

    #[test]
    fn test_parse_truncated_string_does_not_swallow_next_reply() {
        for truncated in [
            "\x1b_Gi=31;OK",
            "\x1bP>|kitty",
            "\x1b]11;rgb:ffff/0000/0000",
        ] {
            let caps = parse(&format!("{truncated}\x1b[6;7;14t\x1b[0n"));
            assert_eq!(caps, vec![Response::CellSize(14, 7), Response::Status]);
        }
    }

    #[test]
    fn test_parse_ignores_input_without_esc() {
        // Leftover typed input must not start a sequence.
        assert_eq!(parse("[0n"), vec![]);
        assert_eq!(parse("]11;rgb:ffff/ffff/ffff\x07"), vec![]);
        assert_eq!(parse("[6;7;14t_Gi=31;OK\\"), vec![]);
        assert_eq!(parse("typed[?4c\x1b[0n"), vec![Response::Status]);
    }

    #[test]
    fn test_parse_background() {
        assert_eq!(
            parse("\x1b]11;rgb:1818/2020/ffff\x07"),
            vec![Response::Background(0x18, 0x20, 0xff)]
        );
        assert_eq!(
            parse("\x1b]11;rgb:1818/2020/ffff\x1b\\"),
            vec![Response::Background(0x18, 0x20, 0xff)]
        );
    }

    #[test]
    fn test_parse_background_channel_widths() {
        let white = vec![Response::Background(255, 255, 255)];
        for rgb in ["f/f/f", "ff/ff/ff", "fff/fff/fff", "ffff/ffff/ffff"] {
            assert_eq!(parse(&format!("\x1b]11;rgb:{rgb}\x07")), white, "{rgb}");
        }
        assert_eq!(
            parse("\x1b]11;rgb:00/80/00\x07"),
            vec![Response::Background(0, 128, 0)]
        );
    }

    #[test]
    fn test_parse_background_malformed() {
        for body in [
            "rgb:ff/ff",
            "rgb:ff/ff/ff/ff",
            "rgb:fffff/00/00",
            "rgb:zz/00/00",
            "rgb://00/00",
            "#ffffff",
            "rgb:ff/ff/ff garbage",
        ] {
            assert_eq!(
                parse(&format!("\x1b]11;{body}\x07\x1b[0n")),
                vec![Response::Status],
                "{body}"
            );
        }
    }

    #[test]
    fn test_parse_other_osc_is_not_background() {
        // OSC 10 is the foreground color.
        assert_eq!(
            parse("\x1b]10;rgb:ffff/ffff/ffff\x07\x1b[0n"),
            vec![Response::Status]
        );
    }

    #[test]
    fn test_parse_unknown_strings_are_skipped() {
        assert_eq!(
            parse("\x1bP1$r0m\x1b\\\x1b]52;c;aGVsbG8=\x07\x1b_Gi=99;OK\x1b\\\x1b[0n"),
            vec![Response::Status]
        );
    }

    #[test]
    fn test_parse_kitty_other_id_and_garbage() {
        assert_eq!(parse("\x1b_Gi=34;OK\x1b\\\x1b[0n"), vec![Response::Status]);
        assert_eq!(
            parse("\x1b_Gi=31;OKAY\x1b\\\x1b[0n"),
            vec![Response::Status]
        );
        assert_eq!(parse("\x1b_Gi=31\x1b\\\x1b[0n"), vec![Response::Status]);
    }

    #[test]
    fn test_parse_stray_st_and_bel_are_harmless() {
        assert_eq!(parse("\x1b\\\x07\x1b[0n"), vec![Response::Status]);
        // BEL does not end a DCS.
        assert_eq!(
            parse("\x1bP>|a\x07b\x1b\\"),
            vec![Response::XtVersion("a\x07b".to_string())]
        );
    }

    #[test]
    fn test_parse_unterminated_garbage_is_bounded() {
        let mut parser = Parser::new();
        for b in std::iter::repeat_n(b'x', 10_000) {
            assert_eq!(parser.push(b), vec![]);
        }
        for b in "\x1b]11;".bytes().chain(std::iter::repeat_n(b'x', 10_000)) {
            assert_eq!(parser.push(b), vec![]);
        }
        for b in "\x1b[0n".bytes() {
            let r = parser.push(b);
            if b == b'n' {
                assert_eq!(r, vec![Response::Status]);
            }
        }
        assert!(parser.buf.len() <= super::MAX_BUF);
    }

    #[test]
    fn test_parse_overlong_xtversion_is_truncated_not_dropped() {
        // Ends in a two byte character that straddles the limit.
        let name = format!("{}é", "a".repeat(super::MAX_BUF - 1));
        let caps = parse(&format!("\x1bP>|{name}\x1b\\\x1b[0n"));
        assert_eq!(
            caps,
            vec![
                Response::XtVersion("a".repeat(super::MAX_BUF - 1)),
                Response::Status
            ]
        );
        let long = "a".repeat(super::MAX_BUF * 3);
        let caps = parse(&format!("\x1bP>|{long}\x1b\\\x1b[0n"));
        assert_eq!(
            caps,
            vec![
                Response::XtVersion("a".repeat(super::MAX_BUF)),
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_overlong_structured_replies_are_dropped() {
        let long = "0".repeat(super::MAX_BUF * 2);
        assert_eq!(
            parse(&format!("\x1b]11;rgb:{long}/00/00\x07\x1b[0n")),
            vec![Response::Status]
        );
    }

    #[test]
    fn test_parse_split_across_pushes_and_non_ascii() {
        // Non-UTF-8 bytes in a body must not panic or produce a response.
        let mut parser = Parser::new();
        let mut caps = vec![];
        for b in b"\x1bP>|\xff\xfe\x1b\\\x1b[?4c\xc3\x1b[0n" {
            caps.extend(parser.push(*b));
        }
        assert_eq!(caps, vec![Response::Sixel, Response::Status]);
    }
}
