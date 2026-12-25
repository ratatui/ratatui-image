//! Images that are one, two and three columns wide, for looking at where the cursor ends up after
//! a sixel (or an iTerm2 image, which does not move the cursor at all, and under tmux, which
//! passes the image through before it draws what came before it).
//!
//! Each image has a colored bar right of it. A bar is written after the image, and ratatui's
//! backends do not move the cursor to it if the image is only one column wide: the cell
//! of the bar directly follows the first cell of the image. If the terminal left the cursor
//! somewhere else after the image, which is up to the terminal, the bar is drawn in the wrong
//! place.
//!
//! The rows are the same images made by [`Image`], [`SlicedImage`] and [`GridImage`]. They are
//! rendered into a buffer of their own, which is then copied into the terminal at an offset, like
//! `Terminal::insert_before` or any widget that is not drawn at the origin of the screen would.
//!
//! Press any key to exit. This is used for the screenshots of the terminals, which pass
//! `--tmp-ready` to create `/tmp/cursor-ready` once the images are drawn. It needs `./assets`.

use std::{env, error::Error, time::Duration};

use image::{DynamicImage, imageops::FilterType};
use ratatui::{
    buffer::Buffer,
    crossterm::event::{self, Event, KeyEventKind},
    layout::{Position, Rect, Size},
    style::{Color, Modifier, Style},
    widgets::Widget,
};
use ratatui_image::{
    Image, Resize,
    grid::{GridImage, GridProtocol},
    picker::Picker,
    sliced::{SignedPosition, SlicedImage, SlicedProtocol},
};

const PICTURES: [&str; 3] = [
    "./assets/Ada.png",
    "./assets/Jenkins.png",
    "./assets/NixOS.png",
];
const WIDTHS: [u16; 3] = [1, 2, 3];
/// How far the buffer with the images is moved when it is copied into the terminal.
const OFFSET: Position = Position::new(7, 3);
/// How tall the images should be at most, in pixels. They are less tall if the terminal is small.
const IMAGE_HEIGHT_PX: u16 = 320;
/// The width of the bar that follows each image, and of the gap after the bar.
const BAR: u16 = 2;
const GAP: u16 = 3;

/// One image at one width.
struct Case {
    image: DynamicImage,
    cols: u16,
}

/// The widgets that render images.
#[derive(Clone, Copy)]
enum Kind {
    Image,
    Sliced,
    Grid,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Image => "Image",
            Kind::Sliced => "SlicedImage",
            Kind::Grid => "GridImage",
        }
    }

    /// Render the image of `case` into `area`, which is as big as the image.
    fn render(
        self,
        picker: &Picker,
        case: &Case,
        area: Rect,
        buf: &mut Buffer,
    ) -> Result<(), Box<dyn Error>> {
        let size = Size::new(area.width, area.height);
        // Stretched to fill the cells exactly, so that even one column of an image is visible.
        let font = picker.font_size();
        let image = case.image.resize_exact(
            u32::from(font.width) * u32::from(size.width),
            u32::from(font.height) * u32::from(size.height),
            FilterType::Triangle,
        );
        let position = SignedPosition::from((0, 0));
        match self {
            Kind::Image => {
                let protocol = picker.new_protocol(image, size, Resize::Fit(None))?;
                Image::new(&protocol).render(area, buf);
            }
            Kind::Sliced => {
                let protocol =
                    SlicedProtocol::new_with_resize(picker, image, size, Resize::Fit(None))?;
                SlicedImage::new(&protocol, position).render(area, buf);
            }
            Kind::Grid => {
                let protocol =
                    GridProtocol::new_with_resize(picker, image, size, Resize::Fit(None))?;
                GridImage::new(&protocol, position).render(area, buf);
            }
        }
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut terminal = ratatui::init();
    let result = run(&mut terminal);
    ratatui::restore();
    result
}

fn run(terminal: &mut ratatui::DefaultTerminal) -> Result<(), Box<dyn Error>> {
    let picker = Picker::from_query_stdio()?;
    // Three sections, each with a label and the numbers of columns above the images.
    let fitting_rows = (terminal.size()?.height.saturating_sub(OFFSET.y) / 3).saturating_sub(3);
    let rows = (IMAGE_HEIGHT_PX / picker.font_size().height)
        .min(fitting_rows)
        .max(3);

    let pictures = PICTURES
        .iter()
        .map(|path| Ok(image::ImageReader::open(path)?.decode()?))
        .collect::<Result<Vec<DynamicImage>, Box<dyn Error>>>()?;
    let cases: Vec<Case> = WIDTHS
        .iter()
        .flat_map(|&cols| {
            pictures.iter().map(move |image| Case {
                image: image.clone(),
                cols,
            })
        })
        .collect();

    let mut offscreen = Buffer::empty(Rect::new(
        0,
        0,
        cases.iter().map(|case| case.cols + BAR + GAP).sum(),
        3 * (rows + 3),
    ));
    for (section, kind) in [Kind::Image, Kind::Sliced, Kind::Grid]
        .into_iter()
        .enumerate()
    {
        let top = section as u16 * (rows + 3);
        offscreen.set_string(
            0,
            top,
            kind.label(),
            Style::new().add_modifier(Modifier::BOLD),
        );
        let mut x = 0;
        for case in &cases {
            let area = Rect::new(x, top + 2, case.cols, rows);
            offscreen.set_string(x, top + 1, case.cols.to_string(), Style::new());
            kind.render(&picker, case, area, &mut offscreen)?;
            // Right of the image. For an image that is one column wide, this is the cell that the
            // backend writes without moving the cursor.
            let color = [Color::Red, Color::Green, Color::Blue][usize::from(case.cols - 1) % 3];
            for y in area.top()..area.bottom() {
                offscreen.set_string(
                    area.right(),
                    y,
                    "█".repeat(usize::from(BAR)),
                    Style::new().fg(color),
                );
            }
            x += case.cols + BAR + GAP;
        }
    }

    terminal.draw(|frame| {
        let frame_area = frame.area();
        let buf = frame.buffer_mut();
        for y in 0..offscreen.area.height {
            for x in 0..offscreen.area.width {
                let position = Position::new(x + OFFSET.x, y + OFFSET.y);
                if frame_area.contains(position) {
                    buf[position] = offscreen[(x, y)].clone();
                }
            }
        }
    })?;

    // Only set by the screenshot tests.
    if env::args().any(|arg| arg == "--tmp-ready") {
        std::fs::File::create("/tmp/cursor-ready")?;
    }

    loop {
        if event::poll(Duration::from_millis(250))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    return Ok(());
                }
            }
        }
    }
}
