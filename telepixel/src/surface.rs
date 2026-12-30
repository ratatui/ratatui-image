//! Where the protocols draw: a grid of terminal cells.
//!
//! A TUI library (or any program that has a grid of cells that it later writes to the terminal)
//! implements [`Surface`], and passes it to the `render` methods of the protocols. They set a
//! [`Cell`] for each cell that the image covers.
//!
//! [`CellGrid`] is a plain in-memory [`Surface`].

use image::Rgb;

use crate::geometry::Rect;

/// What a protocol puts into one cell of the screen.
///
/// How this maps to the host's own cells depends on how it writes them to the terminal. Hosts
/// usually diff cells against the previous frame, then print only what changed, and move the
/// cursor from the width of what was printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell<'a> {
    /// A visible character, drawn with the given colors. It is one column wide.
    ///
    /// Only halfblocks produce these.
    Text {
        symbol: char,
        fg: Rgb<u8>,
        bg: Rgb<u8>,
    },
    /// A terminal control sequence: it is written to the terminal as it is. It draws the image,
    /// or part of it, and takes up exactly **one column** on screen, however long it is. The host
    /// must not measure its width from the text, or its characters would count as columns.
    ///
    /// If `fg` is set, the cell is also drawn with that foreground color, which is how Kitty
    /// tells which image a placeholder character belongs to.
    Sequence { data: &'a str, fg: Option<Rgb<u8>> },
    /// The cell is covered by an image, which was drawn through the first cell of the image. The
    /// host must not write anything into it, or it would draw over the image, but it must still
    /// account for it being there.
    Skip,
}

/// A grid of cells that the protocols render into.
pub trait Surface {
    /// Set the cell at the column `x` and row `y`.
    ///
    /// Positions outside of the surface are ignored.
    fn set_cell(&mut self, x: u16, y: u16, cell: Cell<'_>);
}

/// A [`Cell`] that has been written to a [`CellGrid`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GridCell {
    /// Nothing has been written to the cell.
    #[default]
    Empty,
    /// See [`Cell::Text`].
    Text {
        symbol: char,
        fg: Rgb<u8>,
        bg: Rgb<u8>,
    },
    /// See [`Cell::Sequence`].
    Sequence { data: String, fg: Option<Rgb<u8>> },
    /// See [`Cell::Skip`].
    Skip,
}

impl GridCell {
    /// The text that goes into the terminal for this cell: the character or the control sequence,
    /// and an empty string if nothing is written.
    pub fn symbol(&self) -> String {
        match self {
            Self::Empty | Self::Skip => String::new(),
            Self::Text { symbol, .. } => symbol.to_string(),
            Self::Sequence { data, .. } => data.clone(),
        }
    }

    /// The foreground color, if the cell has one.
    pub fn fg(&self) -> Option<Rgb<u8>> {
        match self {
            Self::Text { fg, .. } => Some(*fg),
            Self::Sequence { fg, .. } => *fg,
            Self::Empty | Self::Skip => None,
        }
    }
}

/// An in-memory [`Surface`], with every cell of an area.
///
/// Useful in tests, to look at what a protocol rendered, and for hosts that want to look at the
/// cells before they put them into their own screen.
///
/// ```
/// use telepixel::{Picker, Resize, Size, Rect, surface::{CellGrid, GridCell}};
///
/// let picker = Picker::halfblocks();
/// let image = image::DynamicImage::new_rgb8(40, 40);
/// let protocol = picker.new_protocol(image, Size::new(4, 2), Resize::Fit(None))?;
///
/// let mut grid = CellGrid::new(Rect::new(0, 0, 4, 2));
/// protocol.render(Rect::new(0, 0, 4, 2), &mut grid);
/// assert!(matches!(grid.get(0, 0), Some(GridCell::Text { .. })));
/// # Ok::<(), telepixel::errors::Errors>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellGrid {
    area: Rect,
    cells: Vec<GridCell>,
}

impl CellGrid {
    /// A grid of empty cells that covers `area`. Cells are addressed with the coordinates of the
    /// area, so a grid that does not start at 0, 0 is addressed from where it starts.
    pub fn new(area: Rect) -> Self {
        let cells = usize::from(area.width) * usize::from(area.height);
        Self {
            area,
            cells: vec![GridCell::Empty; cells],
        }
    }

    /// The area that the grid covers.
    pub fn area(&self) -> Rect {
        self.area
    }

    /// The cell at the column `x` and row `y`, or `None` outside of the grid.
    pub fn get(&self, x: u16, y: u16) -> Option<&GridCell> {
        self.index(x, y).map(|index| &self.cells[index])
    }

    fn index(&self, x: u16, y: u16) -> Option<usize> {
        if x < self.area.left() || x >= self.area.right() {
            return None;
        }
        if y < self.area.top() || y >= self.area.bottom() {
            return None;
        }
        let column = usize::from(x - self.area.x);
        let row = usize::from(y - self.area.y);
        Some(row * usize::from(self.area.width) + column)
    }
}

impl Surface for CellGrid {
    fn set_cell(&mut self, x: u16, y: u16, cell: Cell<'_>) {
        let Some(index) = self.index(x, y) else {
            return;
        };
        self.cells[index] = match cell {
            Cell::Text { symbol, fg, bg } => GridCell::Text { symbol, fg, bg },
            Cell::Sequence { data, fg } => GridCell::Sequence {
                data: data.to_owned(),
                fg,
            },
            Cell::Skip => GridCell::Skip,
        };
    }
}
