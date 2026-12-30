//! Sizes and areas, in terminal cells.

/// A size in terminal cells.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

impl Size {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }
}

impl From<(u16, u16)> for Size {
    fn from((width, height): (u16, u16)) -> Self {
        Self::new(width, height)
    }
}

/// An area of terminal cells: the cell at `x`, `y` is its top left corner.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The area's size.
    pub const fn size(self) -> Size {
        Size::new(self.width, self.height)
    }

    /// The first column of the area.
    pub const fn left(self) -> u16 {
        self.x
    }

    /// The column after the last one of the area.
    pub const fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }

    /// The first row of the area.
    pub const fn top(self) -> u16 {
        self.y
    }

    /// The row after the last one of the area.
    pub const fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }
}

/// A position that may be outside of the area it is relative to, to put an image so that it is cut
/// off at the top or left.
///
/// See [`SlicedProtocol::render`](crate::sliced::SlicedProtocol::render).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SignedPosition {
    pub x: i16,
    pub y: i16,
}

impl From<(i16, i16)> for SignedPosition {
    fn from((x, y): (i16, i16)) -> Self {
        Self { x, y }
    }
}
