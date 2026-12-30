//! Deleting kitty images that are no longer shown, with a drop guard and a custom widget.
//!
//! Every 2 seconds the image changes between Ada and Jenkins. The old image is dropped, and
//! kitty would keep its data until it is evicted. See [`Kitty::delete_sequence`].
//!
//! - [`ImageGuard`] owns a [`Protocol`]. When it is dropped, it takes the delete sequence and
//!   queues it. Nothing else in the app has to remember to delete anything. The queue is a
//!   channel, because `drop` can't take arguments, and so that images can be dropped on any thread.
//! - [`StatusBar`] is rendered into the last row, every frame. It drains the queue and puts
//!   the sequences into its own first cell, the way a widget that only has a [`Buffer`] can.
//! - On exit no frame will be drawn anymore, so the remaining sequences are written directly.
//!
//! [`Kitty::delete_sequence`]: ratatui_image::protocol::kitty::Kitty::delete_sequence

use std::{
    io::Write,
    num::NonZeroU16,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

use image::DynamicImage;
use ratatui::{
    Frame,
    buffer::{Buffer, CellDiffOption, CellWidth},
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
    layout::{Constraint, Layout, Rect, Size},
    style::{Modifier, Style},
    widgets::{Block, Paragraph, Widget},
};
use ratatui_image::{
    Image, Resize, picker::Picker, protocol::Protocol,
    telepixel::protocol::Protocol as ProtocolKind,
};

const SWITCH_EVERY: Duration = Duration::from_secs(2);
const PICTURES: [&str; 2] = ["./assets/Ada.png", "./assets/Jenkins.png"];

/// Owns an image, and queues the sequence that deletes it from the terminal when dropped.
struct ImageGuard {
    protocol: Protocol,
    deletions: Sender<String>,
}

impl ImageGuard {
    fn new(protocol: Protocol, deletions: Sender<String>) -> Self {
        Self {
            protocol,
            deletions,
        }
    }
}

impl Drop for ImageGuard {
    fn drop(&mut self) {
        // Only kitty images need deleting. For other protocols this does nothing.
        if let ProtocolKind::Kitty(kitty) = self.protocol.inner() {
            if let Some(seq) = kitty.delete_sequence() {
                // The receiver is gone only when the app is shutting down.
                let _ = self.deletions.send(seq);
            }
        }
    }
}

/// A status line, that also writes out the queued delete sequences.
///
/// The sequences go into the first cell of the widget's area, which no other widget draws to.
struct StatusBar<'a> {
    text: String,
    deletions: &'a Receiver<String>,
    deleted: &'a mut usize,
}

impl Widget for StatusBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Paragraph::new(self.text)
            .style(Style::new().add_modifier(Modifier::REVERSED))
            .render(area, buf);

        let Some(cell) = buf.cell_mut(area.as_position()) else {
            return;
        };
        for seq in self.deletions.try_iter() {
            // Append to what the cell shows, and keep the width ratatui counts for it, since
            // the sequence has characters that ratatui would count as part of the width.
            let width = NonZeroU16::new(cell.cell_width()).unwrap_or(NonZeroU16::MIN);
            cell.set_symbol(&format!("{}{seq}", cell.symbol()))
                .set_diff_option(CellDiffOption::ForcedWidth(width));
            *self.deleted += 1;
        }
    }
}

struct App {
    picker: Picker,
    pictures: [DynamicImage; 2],
    shown: usize,
    image: ImageGuard,
    deletions: Sender<String>,
    deleted: usize,
}

impl App {
    /// The part of the terminal that is left for the image, inside of the block.
    fn image_size(terminal: Size) -> Size {
        Size::new(
            terminal.width.saturating_sub(2),
            terminal.height.saturating_sub(1 + 2),
        )
    }

    fn new_image(&self, terminal: Size) -> Result<ImageGuard, Box<dyn std::error::Error>> {
        let protocol = self.picker.new_protocol(
            self.pictures[self.shown].clone(),
            Self::image_size(terminal),
            Resize::Fit(None),
        )?;
        Ok(ImageGuard::new(protocol, self.deletions.clone()))
    }

    /// Show the picture at `shown`. The previous image is dropped here, which queues its deletion.
    fn show(&mut self, shown: usize, terminal: Size) -> Result<(), Box<dyn std::error::Error>> {
        self.shown = shown % self.pictures.len();
        self.image = self.new_image(terminal)?;
        Ok(())
    }
}

fn ui(f: &mut Frame<'_>, app: &mut App, deletions: &Receiver<String>) {
    let [main, bar] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(f.area());

    let block = Block::bordered().title(PICTURES[app.shown]);
    let inner = block.inner(main);
    f.render_widget(block, main);
    f.render_widget(Image::new(&app.image.protocol), inner);

    let text = format!(
        " {:?} | images deleted: {} | q: quit",
        app.picker.protocol_type(),
        app.deleted
    );
    f.render_widget(
        StatusBar {
            text,
            deletions,
            deleted: &mut app.deleted,
        },
        bar,
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut terminal = ratatui::init();
    let result = run(&mut terminal);
    ratatui::restore();
    result
}

fn load(path: &str) -> Result<DynamicImage, Box<dyn std::error::Error>> {
    Ok(image::ImageReader::open(path)?.decode()?)
}

fn run(terminal: &mut ratatui::DefaultTerminal) -> Result<(), Box<dyn std::error::Error>> {
    let picker = Picker::from_query_stdio()?;
    let pictures = [load(PICTURES[0])?, load(PICTURES[1])?];

    // Everything here is on one thread, so an `Rc<RefCell<Vec<String>>>` would do as well. A
    // channel is used to illustrate what works when images are dropped on other threads, or in
    // async tasks.
    let (tx, deletions) = mpsc::channel();
    let protocol = picker.new_protocol(
        pictures[0].clone(),
        App::image_size(terminal.size()?),
        Resize::Fit(None),
    )?;
    let mut app = App {
        picker,
        pictures,
        shown: 0,
        image: ImageGuard::new(protocol, tx.clone()),
        deletions: tx,
        deleted: 0,
    };

    let mut last_switch = Instant::now();
    loop {
        terminal.draw(|f| ui(f, &mut app, &deletions))?;

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    if matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                        break;
                    }
                }
                Event::Resize(..) => app.show(app.shown, terminal.size()?)?,
                _ => {}
            }
        }

        if last_switch.elapsed() >= SWITCH_EVERY {
            last_switch = Instant::now();
            app.show(app.shown + 1, terminal.size()?)?;
        }
    }

    // No frame will be drawn anymore, so write the remaining sequences to the terminal directly.
    drop(app);
    for seq in deletions.try_iter() {
        terminal.backend_mut().write_all(seq.as_bytes())?;
    }
    Write::flush(terminal.backend_mut())?;
    Ok(())
}
