# Telepixel

[![CI Badge]][CI]
[![Crate Badge]][Crate]
[![Docs Badge]][Docs]

[CI Badge]: https://img.shields.io/github/actions/workflow/status/ratatui/ratatui-image/ci.yaml?style=flat-square&logo=github
[CI]: https://github.com/ratatui/ratatui-image/actions?query=workflow%3A
[Crate Badge]: https://img.shields.io/crates/v/telepixel?logo=rust&style=flat-square
[Crate]: https://crates.io/crates/telepixel
[Docs Badge]: https://img.shields.io/docsrs/telepixel?logo=rust&style=flat-square
[Docs]: https://docs.rs/telepixel/latest/telepixel/index.html

## Terminal graphics for any TUI, or none

**Unify terminal image rendering across Sixels, Kitty, and iTerm2 protocols.**

telepixel does everything that is needed to show an image in a terminal, except drawing
it on a screen that a TUI library owns. That is left to the library, or to your program, which
only has to implement [`surface::Surface`]. The [ratatui-image] crate does so for [ratatui].

It tackles 3 general problems:

**Query the terminal for available graphics protocols and font-size**

Some terminals may implement one or more graphics protocols, such as Sixels, or the iTerm2 or
Kitty graphics protocols.
Fallback to "halfblocks" which uses some unicode half-block characters with fore- and
background colors.

If there is an actual graphics protocol available, it is necessary to know the font-size to
be able to map the image pixels to character cell area. The [`picker::Picker`] does all this
guessing.

**Resize the image to the area of cells that it is going to cover**

An image has to be a multiple of the font-size to cover cells exactly. [`Resize`] can fit,
crop or scale an image into an area, and tells how many cells that results in.

**Encode the image for the protocol**

The [`protocol::Protocol`] holds the image as data that a terminal understands: Sixel data,
Kitty data, iTerm2 base64 PNG data, or some kind of ASCII-art.

Some protocols, like Sixels, are essentially "immediate-mode", but we still need to avoid the
TUI from overwriting the image area, even with blank characters.
Other protocols, like Kitty, are essentially stateful, but at least provide a way to re-render
an image that has been loaded, at a different or same position.
Since we have the font-size in pixels, we can precisely map the characters/cells/rows-columns
that will be covered by the image and skip drawing over the image.
So a protocol is rendered into a [`surface::Surface`], where it puts a [`surface::Cell`] in each
cell that the image covers.

## Quick start

```rust
use telepixel::{Rect, Resize, picker::Picker, surface::CellGrid};

// Should use `Picker::from_query_stdio()?` to get the font size and protocol,
// but we can't put that here because that would break doctests!
let picker = Picker::halfblocks();

// Any image from the image crate, for example from `image::ImageReader::open(path)?.decode()?`.
let dyn_img = image::DynamicImage::new_rgb8(400, 300);

// Transform the image data to Sixels, Kitty data, iTerm2 base64 PNG data, or some kind of
// ASCII-art, fitting into 40 columns and 20 rows of terminal cells.
let protocol = picker.new_protocol(dyn_img, (40, 20).into(), Resize::Fit(None))?;

// The size is the area of cells that the image covers after fitting, which can be smaller.
let size = protocol.size();

// Render it into some area of the surface, which is where the host program's screen is. This
// is cheap, since the image was encoded already, and can be done in every frame.
let area = Rect::new(0, 0, size.width, size.height);
let mut surface = CellGrid::new(area);
protocol.render(area, &mut surface);
```

## Which protocol type to use

* [`protocol::Protocol`] is encoded once for a fixed size. It cannot possibly block rendering.
* [`protocol::StatefulProtocol`] adapts to an area that is only known when rendering, but
  resizing and encoding block: it must be offloaded to another thread or async task, which is
  what [`thread::ThreadProtocol`] is for.
* [`sliced::SlicedProtocol`] can be partially scrolled out of view at the top and bottom. It is
  as fast as a regular [`protocol::Protocol`] for most protocols, since it slices the already
  encoded data (or relies on the protocol's own slicing, like Kitty's).
* [`grid::GridProtocol`] can be cut off at any side, so it can also scroll horizontally. The
  price is that it is slower and uses more memory than [`sliced::SlicedProtocol`], except with
  Kitty, where both work the same way. Sixel is re-encoded for every visible region, and iTerm2
  is split into one image per cell.

## Features

#### Chafa library

* `chafa-dyn` (default) to use the amazing [chafa](https://hpjansson.org/chafa/) library for
  rendering without image protocols. Dynamically link against libchafa.so at compile time.
  Requires libchafa to be available at runtime in the same way, which is then something your
  users must know.
* `chafa-static` to statically link against libchafa.a at compile time. The library is embedded
  in the binary. It is up to you to get a statically linked libchafa.a that matches your
  program's static linking. See
  `chafaMuslStatic` in [mdfried's flake](https://github.com/benjajaja/mdfried/blob/master/flake.nix)
  to get an idea how complicated this is.
* If you absolutely don't want to deal with libchafa, then you should use
  `--no-default-features --features image-defaults`, or a variation thereof, which
  will then render with [`protocol::halfblocks`].

Note: The chafa features are mutually exclusive - enable only one at a time.
There is *NO* compiler error for enabling both features at the same time, because some tools
(like cargo-semver-checks) need to build with all features enabled. If both features are
enabled, then `chafa-dyn` takes precedence, because that one makes it easier for running such
tools in CI.

#### Others

* `image-defaults` (default) just enables `image/defaults` (`image` has `default-features =
  false`). To only support a selection of image formats and cut down dependencies, disable this
  feature, add `image` to your crate, and enable its features/formats as desired. See
  <https://doc.rust-lang.org/cargo/reference/features.html#feature-unification/>.
* `serde` adds `Serialize` and `Deserialize` implementations on [picker::ProtocolType] and
  [picker::Picker].
* `tokio` whether to use tokio's `UnboundedSender` in [`thread::ThreadProtocol`].

[ratatui]: https://github.com/ratatui-org/ratatui
[ratatui-image]: https://crates.io/crates/ratatui-image

The [ratatui-image](https://crates.io/crates/ratatui-image) crate adapts telepixel to
[ratatui](https://github.com/ratatui-org/ratatui), see there for terminal compatibility.
