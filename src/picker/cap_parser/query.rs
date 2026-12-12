//! Writing the query.
use std::fmt::Write;
#[cfg(not(windows))]
use std::os::fd::OwnedFd;

use super::tmux_start_escape_end;
use crate::picker::{ProtocolType, STDIN_READ_TIMEOUT_MILLIS};

/// Options for [`crate::picker::Picker::from_query_stdio_with_options`]: what to ask the terminal,
/// and how.
///
/// Features that depend on terminal support are requested here. They only take effect if the
/// terminal confirms them, and the confirmation is among the returned
/// [`crate::picker::Capability`]s. Settings that work on any terminal are setters on
/// [`crate::picker::Picker`].
pub struct QueryStdioOptions {
    /// Timeout for the stdio query in milliseconds.
    pub timeout_ms: i32,
    /// Extra queries, as escape sequences, sent between the other built-in queries and the final
    /// "status" query (DSR, "CSI 5 n").
    ///
    /// Any replies that are not recognized as one of the built-in ones, are returned as raw bytes
    /// in [`super::Response::Unhandled`], in the order received. Parsing stops after receiving the
    /// final status reply (DSR "CSI 0 n").
    ///
    /// Note that this could also include any other unrelated input from the terminal, although
    /// this should normally not be a problem. Matching this input to the queries is up to the
    /// caller.
    ///
    /// [`crate::picker::Picker`] maps this to [`crate::picker::Capability::Unhandled`]. Picker may
    /// send all queries twice if the response to the first contains [`super::Response::Tmux`]. In
    /// that case, tmux answers some of the queries itself (DA2, XTVERSION...) and drops the rest.
    /// Picker also drops everything and queries again, but with passthrough escaping, including
    /// `extra_queries`.
    pub extra_queries: Vec<String>,
    /// Query the terminal's default background color. The result will be
    /// [`crate::picker::Capability::Background`], with the RGB value, in the capabilities.
    ///
    /// Nothing is applied automatically. The color can be passed on to
    /// [`crate::picker::Picker::set_background_color`], which uses it for the padding around
    /// resized images with any protocol, and which also fixes sixels: they only have binary
    /// transparency, which makes PNG images with an alpha channel look quite bad.
    ///
    /// Whether the terminal's default background is the right color is up to the application,
    /// which may draw any background around the image, or have a transparent terminal.
    ///
    /// This example only sets it for sixels, because other protocols have real transparency, which
    /// the color replaces with an opaque fill.
    ///
    /// ```no_run
    /// use ratatui_image::picker::{Capability, Picker, ProtocolType, cap_parser::QueryStdioOptions};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let (mut picker, capabilities) = Picker::from_query_stdio_with_options(QueryStdioOptions {
    ///     terminal_background_color_osc: true,
    ///     ..Default::default()
    /// })?;
    ///
    /// // Assuming that the app draws the images directly on the terminal's background.
    /// if picker.protocol_type() == ProtocolType::Sixel {
    ///     for capability in &capabilities {
    ///         if let Capability::Background(r, g, b) = *capability {
    ///             picker.set_background_color(Some((r, g, b)));
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub terminal_background_color_osc: bool,
    /// Protocols that must not be selected, even if the terminal supports them.
    ///
    /// Among the supported protocols that are not listed here, the
    /// [`crate::picker::Picker`] has a built-in order of priority: [ProtocolType::Kitty],
    /// [ProtocolType::Iterm2], [ProtocolType::Sixel], and [ProtocolType::Halfblocks] if none is
    /// supported. So this can only exclude protocols, it cannot make a lower priority protocol win
    /// without listing the higher ones too.
    ///
    /// Blacklisting [ProtocolType::Kitty] also skips its queries: graphics support,
    /// [`QueryStdioOptions::kitty_compression`] and
    /// [`QueryStdioOptions::kitty_shared_memory_object`]. The other protocols are only left out
    /// when interpreting the replies.
    ///
    /// Protocols that are known to be broken in some terminals, according to XTVERSION, are
    /// left out in addition to this list.
    pub blacklist_protocols: Vec<ProtocolType>,
    /// Probe for, and use, kitty's `o=z` zlib transmission compression, if the terminal confirms
    /// it with [`crate::picker::Capability::KittyCompression`].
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
    /// and use it if the terminal confirms it with
    /// [`crate::picker::Capability::KittySharedMemory`].
    ///
    /// On by default, except on Windows, where it has no effect anyway. Set to `None` to opt out.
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
    ///
    /// Always returns `None` on Windows, as it would have no effect.
    pub fn probe_kitty_smo() -> Option<String> {
        #[cfg(not(windows))]
        {
            let filename = crate::protocol::kitty::generate_shm_name();
            Some(filename)
        }
        #[cfg(windows)]
        None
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
            extra_queries: Vec::new(),
            terminal_background_color_osc: false,
            blacklist_protocols: Vec::new(),
            kitty_compression: false,
            kitty_shared_memory_object: Self::probe_kitty_smo(),
            #[cfg(not(windows))]
            stdio: None,
        }
    }
}

/// Build the query escape sequences to write to the terminal.
///
/// If [`QueryStdioOptions::kitty_shared_memory_object`] is `Some` (the default, except on
/// Windows), this also creates a shared memory object with that name, and leaves it behind.
///
/// To avoid that, set it to `None`. Otherwise, unlink the object after reading the replies
/// with `rustix::shm::unlink`.
/// [`crate::picker::Picker::from_query_stdio_with_options`] already does this.
pub fn query(is_tmux: bool, options: &QueryStdioOptions) -> String {
    let (start, escape, end) = tmux_start_escape_end(is_tmux);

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
        // The caller then repeats the query wrapped for tmux. We must then not query this again.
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
    // replying to [16t in point size, in some versions.
    // https://gitlab.com/gnachman/iterm2/-/work_items/13267#note_4407254710
    write!(buf, "{escape}]1337;ReportCellSize{BEL}").unwrap();

    if options.terminal_background_color_osc {
        // Background color
        write!(buf, "{escape}]11;?{BEL}").unwrap();
    }

    for extra in &options.extra_queries {
        buf.push_str(&extra.replace('\x1b', escape));
    }

    // End with Device Status Report, implemented by all terminals, ensure that there is some
    // response and we don't hang reading forever.
    write!(buf, "{escape}[5n").unwrap();

    write!(buf, "{end}").unwrap();
    buf
}

#[cfg(test)]
mod tests {
    use super::{QueryStdioOptions, query};
    use crate::picker::ProtocolType;

    #[test]
    fn test_query_asks_for_iterm2_cell_size() {
        let q = query(false, &QueryStdioOptions::default());
        assert!(q.contains("\x1b]1337;ReportCellSize\x07"), "{q:?}");
    }

    #[test]
    fn test_query_asks_xtversion_inside_and_outside_tmux() {
        let options = QueryStdioOptions::default();
        assert!(query(false, &options).contains("\x1b[>q"));
        assert!(query(true, &options).contains("\x1b\x1b[>q"));
    }

    #[test]
    fn test_query_asks_da2_only_outside_tmux() {
        let options = QueryStdioOptions::default();
        assert!(query(false, &options).contains("\x1b[>c"));
        assert!(!query(true, &options).contains("[>c"));
    }

    #[test]
    fn test_query_extra_queries_come_last_and_are_escaped_for_tmux() {
        let options = QueryStdioOptions {
            extra_queries: vec!["\x1b[?u".into()],
            ..Default::default()
        };
        assert!(query(false, &options).ends_with("\x1b[?u\x1b[5n"));
        assert!(query(true, &options).ends_with("\x1b\x1b[?u\x1b\x1b[5n\x1b\\"));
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
            assert!(query(false, &options).contains("\x1b[c"));
        }
    }

    /// The compression probe is off by default: it costs nothing when the
    /// caller never asked for it, and `Capability::KittyCompression` can only
    /// ever appear where the probe was sent.
    #[test]
    fn test_query_omits_compression_probe_by_default() {
        let q = query(
            false,
            &QueryStdioOptions {
                kitty_shared_memory_object: None,
                ..Default::default()
            },
        );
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
        let q = query(
            false,
            &QueryStdioOptions {
                kitty_compression: true,
                kitty_shared_memory_object: None,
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

    /// The shared memory probe is on by default where the platform supports it (not on Windows).
    #[test]
    fn test_default_enables_shared_memory_probe_where_supported() {
        let default = QueryStdioOptions::default().kitty_shared_memory_object;
        assert_eq!(default.is_some(), cfg!(not(windows)));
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

        let q = query(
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
}
