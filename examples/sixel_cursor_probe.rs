//! Measures where the terminal that runs this leaves the cursor after a sixel, and checks that
//! [`Image`] puts it back where ratatui expects it.
//!
//! A sixel image is the symbol of one cell, and ratatui assumes that the cursor is one cell to the
//! right after writing it. The terminals move the cursor in their own way while drawing the image,
//! so the symbol takes it back.
//!
//! One line is printed for each measurement:
//!
//! - `INFO`: the terminal, its font size, the protocol that the Picker chose, and the
//!   capabilities that it reported.
//! - `OBS`: where the cursor ended up after writing a raw sixel image at a known position, as the
//!   number of columns and rows that it moved. Images are written with the height they declare in
//!   their raster attributes being the exact height they paint, and rounded up to a multiple of 6,
//!   which is the height of a sixel band. This is only a measurement.
//! - `CHECK`: `PASS` or `FAIL`. Writes the symbol that [`Image`] renders for an image from the
//!   Picker, one column wide and from one to five cells high, and asks where the cursor is. It is
//!   expected to be one cell right of where the image was started. This needs the Picker to choose
//!   sixel.
//! - `SKIP`: the terminal does not report sixel, or is behind tmux, so nothing is measured.
//!
//! The exit code is 1 if there is a `FAIL` or an `ERROR`.
//!
//! The lines go to stdout, or to the file given with `--out`, which is useful when the terminal
//! closes with the program: `sixel_cursor_probe --out /tmp/sixel-probe`.

use std::{
    error::Error,
    fmt::Write as _,
    io::{Write, stdout},
};

use image::{DynamicImage, Rgb, RgbImage};
use ratatui::{
    buffer::Buffer,
    crossterm::{
        cursor::{MoveTo, position},
        execute,
        terminal::{
            Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
            enable_raw_mode,
        },
    },
    layout::{Rect, Size},
    widgets::Widget,
};
use ratatui_image::{
    Image, Resize,
    picker::{Capability, Picker, ProtocolType},
    protocol::Protocol,
};

/// Where the images are drawn, as (column, row).
const START: (u16, u16) = (10, 5);

fn main() {
    let out_path = std::env::args().skip_while(|arg| arg != "--out").nth(1);

    let mut report = String::new();
    let failed = match run(&mut report) {
        Ok(failed) => failed,
        Err(err) => {
            // For example, the terminal does not answer the queries.
            let _ = writeln!(report, "ERROR {err}");
            true
        }
    };

    match out_path {
        Some(path) => std::fs::write(path, &report).expect("write the report"),
        None => print!("{report}"),
    }
    std::process::exit(i32::from(failed));
}

/// Writes the report, and returns whether there was a failure.
fn run(report: &mut String) -> Result<bool, Box<dyn Error>> {
    let (picker, caps) = Picker::from_query_stdio_with_options(Default::default())?;
    let term = std::env::var("TERM").unwrap_or_else(|_| "unknown".into());
    let font = picker.font_size();
    writeln!(
        report,
        "INFO term={term} font={}x{} protocol={:?} caps={caps:?}",
        font.width,
        font.height,
        picker.protocol_type()
    )?;

    if caps.contains(&Capability::Tmux) {
        // tmux answers where the cursor is from what it knows, and it knows nothing about an image
        // that passes through it.
        writeln!(
            report,
            "SKIP term={term} (the cursor position is answered by tmux)"
        )?;
        return Ok(false);
    }

    let reports_sixel = caps.iter().any(|cap| matches!(cap, Capability::Sixel));
    let chose_sixel = picker.protocol_type() == ProtocolType::Sixel;
    if !reports_sixel && !chose_sixel {
        writeln!(report, "SKIP term={term} (sixel is not reported)")?;
        return Ok(false);
    }

    let mut failed = false;
    enable_raw_mode()?;
    let mut stdout = stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let result = (|| -> Result<(), Box<dyn Error>> {
        observe(&picker, &term, report)?;
        if chose_sixel {
            failed = check(&picker, &term, report)?;
        } else {
            writeln!(
                report,
                "SKIP term={term} check (the Picker chose {:?})",
                picker.protocol_type()
            )?;
        }
        Ok(())
    })();
    execute!(stdout, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    result?;
    Ok(failed)
}

/// Heights that fill their cells exactly, are one pixel off, or end in the middle of a cell.
fn heights(fh: u32) -> Vec<u32> {
    let mut heights = vec![
        fh,
        fh + 1,
        2 * fh - 1,
        2 * fh,
        2 * fh + 1,
        3 * fh - 5,
        3 * fh,
        4 * fh + fh / 2,
    ];
    heights.sort_unstable();
    heights.dedup();
    heights
}

/// A sixel image of a red rectangle: `painted` pixels high, with the height `declared` in the
/// raster attributes. The last band is only partially painted.
fn raw_sixel(width: u32, painted: u32, declared: u32) -> String {
    let (full, rest) = (painted / 6, painted % 6);
    let mut sixel = format!("\x1bP9;1;0q\"1;1;{width};{declared}#0;2;100;0;0");
    for _ in 0..full {
        let _ = write!(sixel, "#0!{width}~$-");
    }
    if rest > 0 {
        let mask = char::from(63 + ((1u32 << rest) - 1) as u8);
        let _ = write!(sixel, "#0!{width}{mask}$-");
    }
    sixel.push_str("\x1b\\");
    sixel
}

/// Writes `data` at [`START`], and returns how far the cursor moved as (columns, rows).
fn write_and_measure(data: &str) -> Result<(i32, i32), Box<dyn Error>> {
    let mut stdout = stdout();
    execute!(stdout, Clear(ClearType::All), MoveTo(START.0, START.1))?;
    stdout.write_all(data.as_bytes())?;
    stdout.flush()?;
    let (col, row) = position()?;
    Ok((
        i32::from(col) - i32::from(START.0),
        i32::from(row) - i32::from(START.1),
    ))
}

fn observe(picker: &Picker, term: &str, report: &mut String) -> Result<(), Box<dyn Error>> {
    let font = picker.font_size();
    let (fw, fh) = (u32::from(font.width), u32::from(font.height));

    // The columns that are moved are measured too, for an image of one cell and of a few.
    for width in [fw, fw * 2 + fw / 2] {
        for height in heights(fh) {
            let padded = height.div_ceil(6) * 6;
            for (declared_name, declared) in [("exact", height), ("padded", padded)] {
                let (cols, rows) = write_and_measure(&raw_sixel(width, height, declared))?;
                writeln!(
                    report,
                    "OBS term={term} font={}x{} width={width} painted={height} \
                     declared={declared}({declared_name}) -> rows={rows} cols={cols} | \
                     ceil(exact/ch)={} ceil(padded/ch)={}",
                    font.width,
                    font.height,
                    height.div_ceil(fh),
                    padded.div_ceil(fh),
                )?;
            }
        }
    }
    Ok(())
}

/// Writes what [`Image`] renders, and returns whether the cursor was not where it is expected.
fn check(picker: &Picker, term: &str, report: &mut String) -> Result<bool, Box<dyn Error>> {
    let font = picker.font_size();
    let (fw, fh) = (u32::from(font.width), u32::from(font.height));
    let mut failed = false;
    // The images are as big as the cells they cover, at the terminal's font size.
    for cells in 1..=5u16 {
        let height = fh * u32::from(cells);
        let image = DynamicImage::from(RgbImage::from_pixel(fw, height, Rgb([255, 0, 0])));
        let protocol = picker.new_protocol(image, Size::new(1, cells), Resize::Fit(None))?;
        let Protocol::Sixel(_) = protocol else {
            writeln!(report, "SKIP term={term} check (the protocol is not sixel)")?;
            break;
        };

        // The same thing that a render into the terminal's buffer would write, in the first cell.
        let mut buffer = Buffer::empty(Rect::new(0, 0, 3, cells + 1));
        Image::new(&protocol).render(Rect::new(0, 0, 1, cells), &mut buffer);
        let symbol = buffer[(0u16, 0u16)].symbol().to_string();

        let (cols, rows) = write_and_measure(&symbol)?;
        let case = format!(
            "term={term} font={}x{} height={height} cells={cells}",
            font.width, font.height
        );
        // One cell to the right of the first cell, in the same row.
        if (cols, rows) == (1, 0) {
            writeln!(report, "CHECK PASS {case}")?;
        } else {
            failed = true;
            writeln!(
                report,
                "CHECK FAIL {case} moved=(cols {cols}, rows {rows}) expected=(cols 1, rows 0)"
            )?;
        }
    }
    Ok(failed)
}
