//! Sixel images that fill the whole terminal, from the top row to the last one, for looking at
//! what a terminal does when a sixel image reaches the last row of the screen.
//!
//! The screen is split in two halves, side by side:
//! - left, an image that is as high as the terminal, in pixels,
//! - right, an image that is 5 pixels less high than the terminal.
//!
//! Sixel images are drawn in bands of 6 pixels, and a terminal draws a whole last band, so an
//! image that does not end on a band (and cells are not a multiple of 6 pixels high in most
//! terminals) can be drawn below its cells. In the last row of the screen that scrolls the
//! screen, and then the magenta border at the top of an image is gone. Both images must have a
//! complete magenta border, and the red band must be right above the bottom border.
//!
//! This only means something in terminals that the picker uses sixel in. In the others, the images
//! are drawn with the protocol that it picks, and it says so on stderr after the program ended.
//!
//! Press any key to exit. This is used for the screenshots of the terminals, which pass
//! `--tmp-ready` to create `/tmp/fill-ready` once the images are drawn.

use std::{env, error::Error, time::Duration};

use image::{DynamicImage, Rgba, RgbaImage};
use ratatui::{
    crossterm::event::{self, Event, KeyEventKind},
    layout::{Rect, Size},
    widgets::Widget,
};
use ratatui_image::{Image, Resize, picker::Picker};

/// How much less high than the terminal the second image is.
const LESS: u32 = 5;
/// The width of the magenta border, in pixels.
const BORDER: u32 = 3;
/// The height of the red band above the bottom border, in pixels. It is a whole band.
const BAND: u32 = 6;

/// A gradient with a magenta border, and a red band above the bottom border.
fn picture(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgba8(RgbaImage::from_fn(width, height, |x, y| {
        let border = x < BORDER || y < BORDER || x >= width - BORDER || y >= height - BORDER;
        if border {
            Rgba([255, 0, 255, 255])
        } else if y >= height - BORDER - BAND {
            Rgba([230, 30, 30, 255])
        } else {
            Rgba([(x * 255 / width) as u8, (y * 255 / height) as u8, 120, 255])
        }
    }))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut terminal = ratatui::init();
    let result = run(&mut terminal);
    ratatui::restore();
    result
}

fn run(terminal: &mut ratatui::DefaultTerminal) -> Result<(), Box<dyn Error>> {
    let picker = Picker::from_query_stdio()?;
    let font = picker.font_size();

    let screen = terminal.size()?;
    let left_cols = screen.width / 2;
    let right_cols = screen.width - left_cols;
    let pixel_height = u32::from(screen.height) * u32::from(font.height);

    let mut halves = Vec::new();
    for (x, cols, height) in [
        (0, left_cols, pixel_height),
        (left_cols, right_cols, pixel_height - LESS),
    ] {
        let area = Rect::new(x, 0, cols, screen.height);
        let image = picture(u32::from(cols) * u32::from(font.width), height);
        let protocol =
            picker.new_protocol(image, Size::new(area.width, area.height), Resize::Fit(None))?;
        halves.push((area, protocol));
    }

    terminal.draw(|frame| {
        for (area, protocol) in &halves {
            Image::new(protocol).render(*area, frame.buffer_mut());
        }
    })?;

    // Only set by the screenshot tests.
    if env::args().any(|arg| arg == "--tmp-ready") {
        std::fs::File::create("/tmp/fill-ready")?;
    }

    loop {
        if event::poll(Duration::from_millis(250))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    eprintln!("protocol: {:?}", picker.protocol_type());
                    return Ok(());
                }
            }
        }
    }
}
