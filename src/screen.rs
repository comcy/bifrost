//! Screen geometry for the way back: the server says where the pointer entered,
//! the client says where it left.

/// Pushing this many pixels against the wall counts as leaving, so jitter does not.
const WALL_PUSH: f32 = 15.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Bounds {
    /// Bounding box of all monitors, each given as (x, y, width, height).
    pub fn union(rects: impl IntoIterator<Item = (i32, i32, u32, u32)>) -> Option<Bounds> {
        rects
            .into_iter()
            .map(|(x, y, w, h)| {
                (
                    x as f32,
                    y as f32,
                    (x + w as i32) as f32,
                    (y + h as i32) as f32,
                )
            })
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)))
            .map(|(l, t, r, b)| Bounds {
                left: l,
                top: t,
                width: r - l,
                height: b - t,
            })
    }

    /// Vertical position as a fraction, 0 = top, 1 = bottom.
    pub fn ratio_y(&self, y: f32) -> f32 {
        ((y - self.top) / (self.height - 1.0)).clamp(0.0, 1.0)
    }

    pub fn y_at(&self, ratio: f32) -> f32 {
        self.top + ratio.clamp(0.0, 1.0) * (self.height - 1.0)
    }
}

/// Wayland never tells a client where its pointer is, so the client follows it itself.
pub struct Tracker {
    bounds: Bounds,
    x: f32,
    y: f32,
    active: bool,
    pushed: f32,
}

impl Tracker {
    pub fn new(bounds: Bounds) -> Self {
        Tracker {
            bounds,
            x: bounds.left,
            y: bounds.top,
            active: false,
            pushed: 0.0,
        }
    }

    /// The server's pointer arrives at the left edge. Returns where to put the pointer.
    pub fn enter(&mut self, ratio: f32) -> (f32, f32) {
        self.x = self.bounds.left;
        self.y = self.bounds.y_at(ratio);
        self.active = true;
        self.pushed = 0.0;
        (self.x, self.y)
    }

    pub fn leave(&mut self) {
        self.active = false;
    }

    /// Follows a motion. Returns the height (0..1) once the pointer is pushed out of the left edge.
    pub fn moved(&mut self, dx: f32, dy: f32) -> Option<f32> {
        let b = self.bounds;
        self.y = (self.y + dy).clamp(b.top, b.top + b.height - 1.0);
        let x = self.x + dx;
        if x < b.left {
            self.pushed += b.left - x;
        } else {
            self.pushed = 0.0;
        }
        self.x = x.clamp(b.left, b.left + b.width - 1.0);
        if self.active && self.pushed > WALL_PUSH {
            self.active = false;
            return Some(b.ratio_y(self.y));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker() -> Tracker {
        // Two monitors side by side, the left one is taller.
        let b = Bounds::union([(0, 0, 1920, 1080), (1920, 0, 1920, 1200)]).unwrap();
        assert_eq!((b.width, b.height), (3840.0, 1200.0));
        Tracker::new(b)
    }

    #[test]
    fn leaves_only_after_a_real_push_against_the_left_wall() {
        let mut t = tracker();
        assert_eq!(t.enter(0.5), (0.0, 599.5));
        // Jitter at the wall does not count.
        assert_eq!(t.moved(-5.0, 0.0), None);
        assert_eq!(t.moved(3.0, 0.0), None);
        // Moving into the screen and back out again.
        assert_eq!(t.moved(200.0, 100.0), None);
        assert_eq!(t.moved(-100.0, 0.0), None);
        assert_eq!(t.moved(-100.0, 0.0), None);
        let ratio = t.moved(-20.0, 0.0).expect("pushed out");
        assert!((ratio - (699.5 / 1199.0)).abs() < 1e-4);
        // Once out, it stays quiet until the next entry.
        assert_eq!(t.moved(-50.0, 0.0), None);
    }
}
