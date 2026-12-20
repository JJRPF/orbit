//! Whole-pixel wheel steps for Linux.
//!
//! CEF takes wheel deltas as whole pixels. A free-spinning wheel (a Logitech
//! MagSpeed one, say) sends many small `axis_value120` steps, and a touchpad
//! sends fractions once the scale is applied, so rounding each event on its
//! own makes the page move in uneven steps: 7.5 px becomes 8, 8, 8, 8, and
//! 2.5 becomes 3, 3, 3. This keeps what was rounded away and adds it to the
//! next event, so the page moves exactly as far as the wheel did.

#[derive(Default)]
pub(crate) struct Remainder {
    x: f32,
    y: f32,
}

impl Remainder {
    /// The whole pixels to send for a movement of `dx`, `dy`; the rest is kept.
    pub(crate) fn take(&mut self, dx: f32, dy: f32) -> (i32, i32) {
        let x = self.x + dx;
        let y = self.y + dy;
        let (whole_x, whole_y) = (x.trunc(), y.trunc());
        self.x = x - whole_x;
        self.y = y - whole_y;
        (whole_x as i32, whole_y as i32)
    }

    /// A different gesture starts: what was left over belongs to the last one.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_steps_add_up_to_the_distance_the_wheel_moved() {
        let mut remainder = Remainder::default();
        let total: i32 = (0..1000).map(|_| remainder.take(0., 2.5).1).sum();
        assert_eq!(total, 2500);
    }

    #[test]
    fn steps_are_even_where_rounding_makes_them_uneven() {
        let mut remainder = Remainder::default();
        let steps: Vec<i32> = (0..8).map(|_| remainder.take(0., 7.5).1).collect();
        assert!(steps.iter().all(|&s| s == 7 || s == 8), "{steps:?}");
        assert_eq!(steps.iter().sum::<i32>(), 60);
    }

    #[test]
    fn opposite_directions_cancel_and_clear_forgets() {
        let mut remainder = Remainder::default();
        assert_eq!(remainder.take(0., 0.6), (0, 0));
        assert_eq!(remainder.take(0., -0.6), (0, 0));
        assert_eq!(remainder.take(0., -1.7), (0, -1));
        remainder.clear();
        assert_eq!(remainder.take(0., 0.5), (0, 0));
    }
}
