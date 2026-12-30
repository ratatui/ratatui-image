//! Reading the terminal's replies to the query.
use super::Response;

/// Incremental parser for the terminal's replies to [`query`](super::query).
///
/// Feed it the raw bytes read from the terminal, one at a time, with [`Parser::push`]. It is a
/// small state machine in the style of the ECMA-48 / DEC ANSI parser, and recognizes exactly the
/// replies this crate asks for. Any other complete CSI, OSC, DCS or APC sequence is returned as is
/// in [`Response::Unhandled`].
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

impl Parser {
    /// A parser in its initial state, outside of any sequence.
    pub fn new() -> Self {
        Self::default()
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
                BEL_BYTE if s.intro() == Intro::Osc => return self.end_string(s, &[BEL_BYTE]),
                _ => self.string_byte(s, b),
            },
            State::StrEsc(s) => {
                if b == b'\\' {
                    return self.end_string(s, &[ESC_BYTE, b'\\']);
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
                    // Only bobcat terminal is known to send 1337, and no other known iTerm2 signal.
                    "1337" => Some(Response::Iterm2),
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
                    (Ok(h), Ok(w)) if h > 0 && w > 0 => vec![Response::CellSize {
                        width: w,
                        height: h,
                    }],
                    _ => vec![],
                }
            }
            _ => {
                let mut raw = vec![ESC_BYTE, b'['];
                raw.extend_from_slice(&self.buf);
                raw.push(final_byte);
                vec![Response::Unhandled(raw)]
            }
        }
    }

    /// A byte inside a string sequence, that is neither ESC nor a terminator.
    fn string_byte(&mut self, s: StrState, b: u8) {
        match s {
            StrState::Skip(_) => {}
            StrState::Unhandled(intro) => {
                if !self.collect(b) {
                    self.begin(State::Str(StrState::Skip(intro)));
                }
            }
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

    /// The header is not one of ours: keep the whole string to return it as is.
    fn unhandled(&mut self, intro: Intro, b: u8) {
        self.buf.push(b);
        self.state = State::Str(StrState::Unhandled(intro));
    }

    /// Recognize which reply a string is from its first bytes.
    fn header_byte(&mut self, intro: Intro, b: u8) {
        match intro {
            // `OSC <number> ;`
            Intro::Osc => match b {
                b'0'..=b'9' if self.buf.len() < MAX_HEADER => self.buf.push(b),
                b';' => match &self.buf[..] {
                    b"11" => self.begin(State::Str(StrState::Body(Reply::Background))),
                    b"1337" => self.begin(State::Str(StrState::Body(Reply::Iterm2CellSize))),
                    _ => self.unhandled(intro, b),
                },
                _ => self.unhandled(intro, b),
            },
            // `DCS > |`
            Intro::Dcs => {
                const XTVERSION: &[u8] = b">|";
                self.buf.push(b);
                if self.buf == XTVERSION {
                    self.begin(State::Str(StrState::Body(Reply::XtVersion)));
                } else if !XTVERSION.starts_with(&self.buf) {
                    self.state = State::Str(StrState::Unhandled(intro));
                }
            }
            // `APC G i=<id> ;`
            Intro::Apc => match b {
                b';' => {
                    let next = match &self.buf[..] {
                        b"Gi=31" => StrState::Body(Reply::Kitty(KittyProbe::Graphics)),
                        b"Gi=32" => StrState::Body(Reply::Kitty(KittyProbe::Compression)),
                        b"Gi=33" => StrState::Body(Reply::Kitty(KittyProbe::SharedMemory)),
                        _ => return self.unhandled(intro, b),
                    };
                    self.begin(State::Str(next));
                }
                _ if self.buf.len() < MAX_HEADER => self.buf.push(b),
                _ => self.unhandled(intro, b),
            },
        }
    }

    /// The terminator of a string arrived: parse its payload, if it was a reply we asked for.
    fn end_string(&mut self, s: StrState, terminator: &[u8]) -> Vec<Response> {
        let responses = match s {
            StrState::Body(reply) => self.parse_body(reply),
            StrState::Header(intro) | StrState::Unhandled(intro) => {
                let mut raw = intro.introducer().to_vec();
                raw.extend_from_slice(&self.buf);
                raw.extend_from_slice(terminator);
                vec![Response::Unhandled(raw)]
            }
            StrState::Skip(_) => vec![],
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
            Reply::Background => parse_rgb(body).map(|(r, g, b)| Response::Background { r, g, b }),
            Reply::Iterm2CellSize => body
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
    /// Not a reply we recognize: collecting the whole string, to return it as is.
    Unhandled(Intro),
    /// Too long to keep: ignore until the terminator.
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
    Iterm2CellSize,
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
            Reply::Background | Reply::Iterm2CellSize => Intro::Osc,
            Reply::XtVersion => Intro::Dcs,
            Reply::Kitty(_) => Intro::Apc,
        }
    }
}

impl Intro {
    fn introducer(self) -> &'static [u8] {
        match self {
            Intro::Osc => b"\x1b]",
            Intro::Dcs => b"\x1bP",
            Intro::Apc => b"\x1b_",
        }
    }
}

impl StrState {
    fn intro(self) -> Intro {
        match self {
            StrState::Header(intro) | StrState::Unhandled(intro) | StrState::Skip(intro) => intro,
            StrState::Body(reply) => reply.intro(),
        }
    }
}

/// Parse `height;width[;scale]`, in points and scale, as floating point numbers.
/// Scale is optional. Picker later ignores everything but scale=2.0, but that's not the parser's concern.
fn device_cell_size(fields: &str) -> Option<Response> {
    let mut values = fields.split(';').map(|value| value.parse::<f64>().ok());
    let height = values.next()??;
    let width = values.next()??;
    let scale = values.next().flatten();
    Some(Response::Iterm2CellSize {
        width,
        height,
        scale,
    })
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

    use super::Parser;
    use crate::picker::cap_parser::Response;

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
                Response::CellSize {
                    width: 14,
                    height: 7
                },
                Response::Unhandled(b"\x1b[6;6R".to_vec()),
                Response::Unhandled(b"\x1b[7;7R".to_vec()),
                Response::Unhandled(b"\x1b[6;6R".to_vec()),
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
        assert_eq!(
            caps,
            vec![
                Response::CellSize {
                    width: 14,
                    height: 7
                },
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size() {
        let caps = parse("\x1b[6;17;8t\x1b]1337;ReportCellSize=17;8;2\x1b\\\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::CellSize {
                    width: 8,
                    height: 17
                },
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: Some(2.0)
                },
                Response::Status,
            ],
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_without_scale() {
        let caps = parse("\x1b]1337;ReportCellSize=17.5;8.25\x07\x1b[0n");
        assert_eq!(
            caps,
            vec![
                Response::Iterm2CellSize {
                    width: 8.25,
                    height: 17.5,
                    scale: None
                },
                Response::Status
            ]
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
            vec![
                Response::Iterm2CellSize {
                    width: 8.0,
                    height: 17.0,
                    scale: None
                },
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_iterm2_report_cell_size_bel_and_st_terminators() {
        let bel = parse("\x1b]1337;ReportCellSize=17;8;2\x07");
        let st = parse("\x1b]1337;ReportCellSize=17;8;2\x1b\\");
        assert_eq!(
            bel,
            vec![Response::Iterm2CellSize {
                width: 8.0,
                height: 17.0,
                scale: Some(2.0)
            }]
        );
        assert_eq!(bel, st);
    }

    #[test]
    fn test_parse_da1_iterm2_flag() {
        // Bobcat advertises iTerm2 images as `1337` next to sixel `4`.
        let caps = parse("\x1b[?62;4;1337c\x1b[0n");
        assert_eq!(
            caps,
            vec![Response::Sixel, Response::Iterm2, Response::Status]
        );
    }

    #[test]
    fn test_parse_da1_iterm2_flag_matches_exactly() {
        assert_eq!(parse("\x1b[?62;13370;133c"), vec![]);
        assert_eq!(parse("\x1b[?65;22;52c"), vec![]);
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
                Response::CellSize {
                    width: 14,
                    height: 7
                },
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
    fn test_parse_da2_from_tmux() {
        let caps = parse("\x1b[>84;0;0c\x1b[0n");
        assert_eq!(caps, vec![Response::Tmux, Response::Status]);
    }

    #[test]
    fn test_parse_da2_from_other_terminals_is_ignored_and_does_not_swallow_replies() {
        // Kitty, VTE, xterm.
        for da2 in ["\x1b[>1;4000;44c", "\x1b[>65;7600;1c", "\x1b[>41;388;0c"] {
            let caps = parse(&format!("{da2}\x1b[6;7;14t\x1b[0n"));
            assert_eq!(
                caps,
                vec![
                    Response::CellSize {
                        width: 14,
                        height: 7
                    },
                    Response::Status
                ]
            );
        }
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
            assert_eq!(
                caps,
                vec![
                    Response::CellSize {
                        width: 14,
                        height: 7
                    },
                    Response::Status
                ]
            );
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
            vec![Response::Background {
                r: 0x18,
                g: 0x20,
                b: 0xff
            }]
        );
        assert_eq!(
            parse("\x1b]11;rgb:1818/2020/ffff\x1b\\"),
            vec![Response::Background {
                r: 0x18,
                g: 0x20,
                b: 0xff
            }]
        );
    }

    #[test]
    fn test_parse_background_channel_widths() {
        let white = vec![Response::Background {
            r: 255,
            g: 255,
            b: 255,
        }];
        for rgb in ["f/f/f", "ff/ff/ff", "fff/fff/fff", "ffff/ffff/ffff"] {
            assert_eq!(parse(&format!("\x1b]11;rgb:{rgb}\x07")), white, "{rgb}");
        }
        assert_eq!(
            parse("\x1b]11;rgb:00/80/00\x07"),
            vec![Response::Background { r: 0, g: 128, b: 0 }]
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

    fn unhandled(raw: &str) -> Response {
        Response::Unhandled(raw.as_bytes().to_vec())
    }

    #[test]
    fn test_parse_other_osc_is_not_background() {
        // OSC 10 is the foreground color.
        assert_eq!(
            parse("\x1b]10;rgb:ffff/ffff/ffff\x07\x1b[0n"),
            vec![
                unhandled("\x1b]10;rgb:ffff/ffff/ffff\x07"),
                Response::Status
            ]
        );
    }

    #[test]
    fn test_parse_unknown_sequences_are_unhandled() {
        let sequences = [
            "\x1bP1$r0m\x1b\\",
            "\x1b]52;c;aGVsbG8=\x07",
            "\x1b]52;c;aGVsbG8=\x1b\\",
            "\x1b_Gi=99;OK\x1b\\",
            "\x1b[?2026;2$y",
            "\x1b[1;3R",
        ];
        let mut expected: Vec<_> = sequences.iter().map(|s| unhandled(s)).collect();
        expected.push(Response::Status);
        assert_eq!(parse(&format!("{}\x1b[0n", sequences.concat())), expected);
    }

    #[test]
    fn test_parse_unhandled_too_long_is_dropped() {
        let long = format!("\x1b]52;c;{}\x07\x1b[0n", "A".repeat(super::MAX_BUF));
        assert_eq!(parse(&long), vec![Response::Status]);
    }

    #[test]
    fn test_parse_kitty_other_id_and_garbage() {
        assert_eq!(
            parse("\x1b_Gi=34;OK\x1b\\\x1b[0n"),
            vec![unhandled("\x1b_Gi=34;OK\x1b\\"), Response::Status]
        );
        assert_eq!(
            parse("\x1b_Gi=31;OKAY\x1b\\\x1b[0n"),
            vec![Response::Status]
        );
        assert_eq!(
            parse("\x1b_Gi=31\x1b\\\x1b[0n"),
            vec![unhandled("\x1b_Gi=31\x1b\\"), Response::Status]
        );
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
