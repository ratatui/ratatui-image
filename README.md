# Ratatui-image

[![CI Badge]][CI]
[![Crate Badge]][Crate]
[![Docs Badge]][Docs]

[CI Badge]: https://img.shields.io/github/actions/workflow/status/ratatui/ratatui-image/ci.yaml?style=flat-square&logo=github
[CI]: https://github.com/ratatui/ratatui-image/actions?query=workflow%3A
[Crate Badge]: https://img.shields.io/crates/v/ratatui-image?logo=rust&style=flat-square
[Crate]: https://crates.io/crates/ratatui-image
[Docs Badge]: https://img.shields.io/docsrs/ratatui-image?logo=rust&style=flat-square
[Docs]: https://docs.rs/ratatui-image/latest/ratatui_image/index.html

### Showcase:

![Screen recording](./assets/showcase.gif)

[Link to screenshot test suite with array of terminals](https://benjajaja.github.io/ratatui-image-screenshots/) (xterm, foot, kitty, wezterm, ghostty, rio, mlterm...)

## Image widgets with multiple graphics protocol backends for [ratatui]

**Unify terminal image rendering across Sixels, Kitty, and iTerm2 protocols.**

[ratatui] is an immediate-mode TUI library.
ratatui-image tackles 3 general problems when rendering images with an immediate-mode TUI.
The work that does not depend on ratatui is done by the [telepixel] crate, which can also be
used on its own, or with another TUI library. ratatui-image adapts it to ratatui: it renders
into the [`ratatui::buffer::Buffer`], and provides the widgets.

**Query the terminal for available graphics protocols and font-size**

Some terminals may implement one or more graphics protocols, such as Sixels, or the iTerm2 or
Kitty graphics protocols.
Fallback to "halfblocks" which uses some unicode half-block characters with fore- and
background colors.

If there is an actual graphics protocol available, it is necessary to know the font-size to
be able to map the image pixels to character cell area.

**Render the image by the means of the guessed protocol.**

Some protocols, like Sixels, are essentially "immediate-mode", but we still need to avoid the
TUI from overwriting the image area, even with blank characters.
Other protocols, like Kitty, are essentially stateful, but at least provide a way to re-render
an image that has been loaded, at a different or same position.
Since we have the font-size in pixels, we can precisely map the characters/cells/rows-columns
that will be covered by the image and skip drawing over the image.

To cover the unique nuances of "render an image in a ratatui program", there are several widgets
and state types available in this crate.

## Quick start
```rust
use ratatui::{backend::TestBackend, layout::Size, Terminal, Frame};
use ratatui_image::{Image, picker::Picker, protocol::Protocol, Resize};

struct App {
    // We need to hold the image data somewhere.
    image: Protocol,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let backend = TestBackend::new(80, 30);
    let mut terminal = Terminal::new(backend)?;

    // Should use `Picker::from_query_stdio()?` to get the font size and protocol,
    // but we can't put that here because that would break doctests!
    let mut picker = Picker::halfblocks();

    // Load an image with the image crate.
    let dyn_img = image::ImageReader::open("./assets/Ada.png")?.decode()?;

    let font_size = picker.font_size();
    let size = Size::new(
        dyn_img.width().div_ceil(font_size.width as u32) as u16,
        dyn_img.height().div_ceil(font_size.height as u32) as u16,
    );

    // Create the Protocol once, or in other words, transform the image data to Sixels, Kitty
    // data, iTerm2 base64 PNG data, or some kind of ASCII-art.
    let image = picker.new_protocol(dyn_img, size, Resize::Fit(None))?;

    let mut app = App { image };

    // This would be your typical `loop {` in a real app:
    terminal.draw(|f| {
        let image = Image::new(&app.image);
        // Rendering the transformed data is now cheap.
        f.render_widget(image, f.area());
    });

    Ok(())
}
```
While this approach is usually sufficient, and leaves a lot of room for customizing where the
image actually gets transformed, for more advanced usage I really recommend using
[`thread::ThreadProtocol`] and looking at `excamples/thread.rs` to get an idea how to
dynamically resize images to fit into some area but without blocking the UI.

The [picker::Picker] helper is there to do all this font-size and graphics-protocol guessing,
and also to map character-cell-size to pixel size so that we can e.g. "fit" an image inside
a desired columns+rows bound, and so on.

## Widget choice
* The [`Image`] widget has a fixed size in rows/columns. If the image pixel size exceeds the
  pixel area of the rows/columns, the image is scaled down proportionally to "fit" once, at the
  creation time of the [`Protocol`].
  The big upside is that this widget is _stateless_ (in terms of ratatui, i.e. immediate-mode),
  and thus can never block the rendering thread/task. A lot of ratatui apps only use stateless
  widgets, so this factor is also important when chosing.
  What happens when the image does not fit into the render area can be controlled with
  [`Image::allow_clipping`].
* The [`StatefulImage`] widget adapts to its render area at render-time. It can be set to fit,
  crop, or scale to the available render area.
  This means the widget must be stateful, i.e. use `render_stateful_widget` which takes a
  mutable state parameter.
  The resizing and encoding is blocking, and since it happens at render-time, it should always
  be offloaded to another thread or async task, to keep the UI responsive (see
  `examples/thread.rs` and `examples/tokio.rs` on how to use [`thread::ThreadProtocol`]).
* The [`sliced::SlicedImage`] widget can be partially scrolled out of view at the top and bottom.
  It is as fast as a regular [`Image`] for most protocols, since it slices the already encoded
  data (or relies on the protocol's own slicing, like Kitty's).
  It can not be cut off at the left and right.
* The [`grid::GridImage`] widget can be cut off at any side, so it can also scroll horizontally.
  The price is that it is slower and uses more memory than [`sliced::SlicedImage`], except
  with Kitty, where both work the same way. Sixel is re-encoded for every visible region,
  and iTerm2 is split into one image per cell. Prefer [`sliced::SlicedImage`] if vertical
  scrolling is enough. [`grid::GridOptions::sliced_when_uncropped`] makes it keep both, to be as
  fast as [`sliced::SlicedImage`] while not cut off at the sides, for even more memory.

#### So which widget and state types should we use?

```
                                   ┌─────────────────────┐
                                   │   React to dynamic  │
                                   │ area during render? │
                                   └──────────┬──────────┘
                    ┌────────── no ───────────┴────────── yes ──────────┐
                    ▼                                                   ▼
          ┌────────────────────┐                                ┌────────────────┐
          │ Partially scrolled │                                │ Allow blocking │
          │    out of view?    │                                │ during render? │
          └─────────┬──────────┘                                └───────┬────────┘
       ┌──── no ────┴─── yes ────┐                            ┌── no ───┴ yes (bad)┐
       │                         ▼                            │                    │
       │               ┌───────────────────┐                  │                    │
       │               │ Horizontally too? │                  │                    │
       │               └─────────┬─────────┘                  │                    │
       │                ┌── no ──┴── yes ──┐                  │                    │
       ▼                ▼                  ▼                  ▼                    ▼
  ┌──────────┐  ┌────────────────┐  ┌──────────────┐  ┌────────────────┐  ┌──────────────────┐
  │  Image   │  │  SlicedImage   │  │  GridImage   │  │ StatefulImage  │  │  StatefulImage   │
  │    +     │  │       +        │  │      +       │  │       +        │  │        +         │
  │ Protocol │  │ SlicedProtocol │  │ GridProtocol │  │ ThreadProtocol │  │ StatefulProtocol │
  └──────────┘  └────────────────┘  └──────────────┘  └────────────────┘  └──────────────────┘
```

Rules of thumb (not hard rules):
* If the available area size is know, then [`Image`] + [`Protocol`] beats everything else in
  terms of performance.
  The image is encoded once, and it cannot possibly block rendering.
* If you need to scroll / offset the image out of some viewport, and sometimes render only a
  part of it, then [`sliced::SlicedImage`] or [`grid::GridImage`] are the solution.
  There is a higher cost in encoding, and a slightly higher cost during rendering, but it's not
  inherently blocking.
* If you need to crop, fit, or scale the image to some area size that is only known when you
  render the rest of TUI (dynamic layout, percentage sizes, etc.), then [`StatefulImage`] +
  [`thread::ThreadProtocol`] is what you need.
  When offloaded correctly, the TUI is not blocked at all. The cost is code complexity, and the
  necessity of an impure "view / render" function (state mutation during render).
  Alternatively, consider pre-adjusting the image size to some maximum, and then either accept
  not displaying at all with insufficient space, or the sliced or grid variants.
* [`StatefulImage`] + [`protocol::StatefulProtocol`] should almost always be **avoided**, unless
  for some reason it is acceptable to block during render (which should be **never**), or unless
  you are using it as a primitive for your own async handling to avoid blocking.
* "Block during render" here means that *image encoding* is running on the thread that also
  reads events, like keypresses. This means the TUI and the whole program "freezes up" during
  some time, most likely in an unpredictable and frustrating way.

## Examples

* `examples/demo.rs` is a fully fledged demo.
* `examples/thread.rs` shows how to offload resize and encoding to another thread, to avoid
  blocking the UI thread.
* `examples/tokio.rs` same as `thread.rs` but with tokio.
* `examples/sliced.rs` shows how to use an image that can have "rows" or "horizontal slices"
  for vertical scrolling, partially hidden at the top and bottom.
* `examples/grid.rs` is the same, but with an image that can be cut off at any side.

The lib also includes a binary that renders an image file, but it is focused on testing.

## Features

#### Backend

* `crossterm` (default) if this matches your ratatui backend (most likely).
* `termion` if this matches your ratatui backend.
* `termwiz` is available, but not working correctly with ratatui-image.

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
  `--no-default-features --features image-defaults,crossterm`, or a variation thereof, which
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
* `tokio` whether to use tokio's `UnboundedSender` in `ThreadProtocol`.

The chafa, `image-defaults`, `serde` and `tokio` features are the ones of [telepixel], which does
the work.

[sixel]: https://en.wikipedia.org/wiki/Sixel
[`render_stateful_widget`]: https://docs.rs/ratatui/latest/ratatui/terminal/struct.Frame.html#method.render_stateful_widget
[telepixel]: https://crates.io/crates/telepixel
[ratatui]: https://github.com/ratatui-org/ratatui

### Compatibility matrix

Compatibility and QA:

Terminal  | Protocol | OK | QA | Notes
----------|----------|----|----|------
Xterm     | `Sixel`  | ✔️ | ✔️ | Run with `-ti 340` to make sure sixel support is enabled.
Foot      | `Sixel`  | ✔️ | ✔️ | Wayland.
Kitty     | `Kitty`  | ✔️ | ✔️ | Reference for the `Kitty` protocol (requires Kitty 0.28.0 or later).
Ghostty   | `Kitty`  | ✔️ | ✔️ | Implements `Kitty` with unicode placeholders.
Wezterm   | `iTerm2` | ✔️ | ❌ | Does not implement the unicode placeholders of Kitty.
Rio       | `iTerm2` | ✔️ | ✔️ | Implements `Kitty` with unicode placeholders.
iTerm2    | `iTerm2` | ✔️ | -  | Sort of reference for the `iTerm2` protocol. Mac only.
mlterm    | `Sixel`  | ✔️ | ✔️ | Quite slow but no glitches.
Black Box | `Sixel`  | ✔️ | -  | Confirmed only with the flatpak version, most distro packages don't enable Sixel support.
Bobcat    | `iTerm2` | ✔️ | -  | Has a unique `1337` code in reply to `DA1` for iTerm2.
Konsole   | -        | ❌ | ❌ | Unsupported: [erases unrelated images to the right](https://bugs.kde.org/show_bug.cgi?id=529857) and [clears one extra column](https://bugs.kde.org/show_bug.cgi?id=529742) with `Sixel` and `iTerm2`, and no unicode placeholders for `Kitty`. Falls back to halfblocks.
Alacritty | `Sixel`  | ❌ | -  | Is probably never getting any graphics support by principle.
Contour   | `Sixel`  | ❌ | ❌ | Does not clear graphics.
ctx       | `Sixel`  | ❌ | ❌ | Buggy.
Warp      | `iTerm2` | ❌ | -  | iTerm2 does not clear, Kitty unicode-placeholders part not implemented, is propietary.

"QA" means that there is a flake VM test that runs the demo and takes a screenshot, posted as PR comment.
`-` means it's not possible or applicable to add a screenshot-test.

[Link to latest screenshot of the test-suite on `master`](https://benjajaja.github.io/ratatui-image-screenshots/)

Halfblocks should work in all terminals, even if the font size could not be detected, with a 4:8 pixel ratio.

### Known issues
Summary | Link
--------|---------
Termwiz backend does not work at all | [#1](https://github.com/ratatui/ratatui-image/issues/1)
Sixel image rendered on the last line of terminal causes a scroll | [#57](https://github.com/ratatui/ratatui-image/issues/57)

### Projects that use ratatui-image

* [mdfried](https://github.com/benjajaja/mdfried)
  A markdown viewer that renders headers bigger (as images), and regular images too.
* [iamb](https://github.com/ulyssa/iamb)
  A matrix client with vim keybindings.
* [joshuto](https://github.com/kamiyaa/joshuto)
  A terminal file manager that can preview images.
* [Aerostream](https://github.com/shigepon7/aerostream)
  A Bluesky client using EventStream.
* [Eilmeldung](https://github.com/christo-auer/eilmeldung)
  RSS reader
* [rvIRC](https://github.com/KaraZajac/rvIRC)
  An IRC client with vim keybindings.

### Comparison

* [viuer](https://crates.io/crates/viuer)
  Renders graphics in different terminals/protocols, but "dumps" the image, making it difficult to
  work for TUI programs.
  The terminal protocol guessing code has been adapted to rustix, thus the author of viuer is
  included in the copyright notice.
* [yazi-adapter](https://github.com/sxyazi/yazi/tree/main/yazi-adapter)
  A library part of [yazi](https://github.com/sxyazi/yazi) the terminal file manager that
  implements many graphics protocols and lets you preview image files.
* [Überzug++](https://github.com/jstkdng/ueberzugpp)
  CLI utility that draws images on terminals by using X11/wayland child windows, sixels, kitty,
  and/or iterm2 protocols (any means necessary). There exists several wrapper or bindings crates.
  More battle-tested but essentially stateful, which makes it hard to use with immediate-mode.

### Contributing

PRs and issues/discussions welcome!

There are some specific rules for a PR to be reviewed at all, please see [CONTRIBUTING.md](CONTRIBUTING.md) for reference.

License: MIT
