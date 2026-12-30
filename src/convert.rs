//! Conversions between ratatui's geometry and telepixel's.
//!
//! The types are the same shape, but they are different types, and neither crate can implement
//! `From` for the other's.

use ratatui::layout::{Rect, Size};

pub(crate) fn size(size: Size) -> telepixel::Size {
    telepixel::Size::new(size.width, size.height)
}

pub(crate) fn rect(rect: Rect) -> telepixel::Rect {
    telepixel::Rect::new(rect.x, rect.y, rect.width, rect.height)
}

pub(crate) fn from_size(size: telepixel::Size) -> Size {
    Size::new(size.width, size.height)
}

pub(crate) fn from_rect(rect: telepixel::Rect) -> Rect {
    Rect::new(rect.x, rect.y, rect.width, rect.height)
}
