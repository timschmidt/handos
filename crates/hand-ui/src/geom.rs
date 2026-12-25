//! Points and rectangles in whole pixels.

/// A pixel position.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// A rectangle: `x..x + w`, `y..y + h`. Empty when `w` or `h` is not positive.
///
/// Layouts are cut from a larger rectangle: `take_top` and its siblings
/// remove a strip and return it, never more than there is.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// First column to the right.
    #[must_use]
    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    /// First row below.
    #[must_use]
    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    #[must_use]
    pub const fn centre(&self) -> Point {
        Point::new(self.x + self.w / 2, self.y + self.h / 2)
    }

    #[must_use]
    pub const fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.right() && p.y < self.bottom()
    }

    /// Smaller by `d` on every side; larger when `d` is negative.
    #[must_use]
    pub const fn inset(&self, d: i32) -> Self {
        Self::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d)
    }

    #[must_use]
    pub const fn moved(&self, dx: i32, dy: i32) -> Self {
        Self::new(self.x.saturating_add(dx), self.y.saturating_add(dy), self.w, self.h)
    }

    #[must_use]
    pub fn intersect(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = (self.right().min(o.right()), self.bottom().min(o.bottom()));
        Rect::new(x, y, r.saturating_sub(x).max(0), b.saturating_sub(y).max(0))
    }

    /// Cuts `h` rows off the top.
    pub fn take_top(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        self.h -= h;
        r
    }

    /// Cuts `h` rows off the bottom.
    pub fn take_bottom(&mut self, h: i32) -> Rect {
        let h = h.clamp(0, self.h.max(0));
        self.h -= h;
        Rect::new(self.x, self.y + self.h, self.w, h)
    }

    /// Cuts `w` columns off the left.
    pub fn take_left(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        let r = Rect::new(self.x, self.y, w, self.h);
        self.x += w;
        self.w -= w;
        r
    }

    /// Cuts `w` columns off the right.
    pub fn take_right(&mut self, w: i32) -> Rect {
        let w = w.clamp(0, self.w.max(0));
        self.w -= w;
        Rect::new(self.x + self.w, self.y, w, self.h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutting_never_takes_more_than_there_is() {
        let mut r = Rect::new(0, 0, 10, 20);
        assert_eq!(r.take_top(5), Rect::new(0, 0, 10, 5));
        assert_eq!(r.take_bottom(5), Rect::new(0, 15, 10, 5));
        assert_eq!(r.take_right(4), Rect::new(6, 5, 4, 10));
        assert_eq!(r.take_left(60), Rect::new(0, 5, 6, 10));
        assert!(r.is_empty());
        assert_eq!(r.take_left(-3).w, 0);
    }

    #[test]
    fn extreme_values_do_not_overflow() {
        let r = Rect::new(i32::MAX - 1, i32::MIN, i32::MAX, i32::MAX);
        assert!(r.intersect(&Rect::new(0, 0, 240, 320)).is_empty());
        assert!(!r.contains(Point::new(0, 0)));
    }
}
