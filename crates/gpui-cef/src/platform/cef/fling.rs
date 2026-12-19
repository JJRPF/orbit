//! Kinetic scrolling for touchpads on Linux.
//!
//! macOS sends the momentum of a two-finger scroll as scroll events of its
//! own, after the fingers lift. Linux sends nothing once they lift, and an
//! off-screen Chromium page does no fling of its own, so a page would stop
//! dead. gpui marks a touchpad scroll with `TouchPhase::Started` when the
//! fingers go down and `TouchPhase::Ended` when they lift (see
//! `patches/gpui-touchpad-scroll-phases.patch`); between the two, this keeps
//! the last moments of the scroll, and from the speed they give, carries the
//! page on, slowing down as Firefox's flings do.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

/// How far back from the fingers lifting the speed is measured over.
const VELOCITY_WINDOW: Duration = Duration::from_millis(80);
/// Fingers that stood still this long before lifting fling nothing.
const RELEASE_PAUSE: Duration = Duration::from_millis(50);
/// Firefox's `apz.fling_friction`: the speed lost per millisecond.
const FRICTION_PER_MS: f64 = 0.002;
/// Slower than this, in pixels per second, a release does not fling.
const MIN_START_SPEED: f64 = 150.;
/// A fling slower than this, in pixels per second, is over.
const STOP_SPEED: f64 = 15.;
/// The longest a fling lasts, should it never get slow enough to stop.
const LONGEST: Duration = Duration::from_secs(6);
/// How often a fling moves the page.
pub(crate) const TICK: Duration = Duration::from_millis(8);

/// The scroll under the fingers, and the fling after it.
#[derive(Default)]
pub(crate) struct Fling {
    /// Fingers are down: a `Started` came and its `Ended` has not.
    touching: bool,
    /// The recent movements while touching, newest last.
    samples: VecDeque<(Instant, f64, f64)>,
    /// The fling under way.
    motion: Option<Motion>,
}

struct Motion {
    started: Instant,
    last: Instant,
    /// Pixels per second.
    velocity: (f64, f64),
    /// What has moved but not yet reached the page, which takes whole pixels.
    remainder: (f64, f64),
}

impl Fling {
    /// Fingers went down: whatever was flinging stops.
    pub(crate) fn touch(&mut self) {
        self.stop();
        self.touching = true;
        self.samples.clear();
    }

    /// The fingers moved the page this far.
    pub(crate) fn track(&mut self, now: Instant, dx: f64, dy: f64) {
        if !self.touching {
            return;
        }
        self.samples.push_back((now, dx, dy));
        while let Some((time, ..)) = self.samples.front() {
            if now.duration_since(*time) > VELOCITY_WINDOW {
                self.samples.pop_front();
            } else {
                break;
            }
        }
    }

    /// The fingers lifted. Whether a fling starts.
    pub(crate) fn release(&mut self, now: Instant) -> bool {
        if !std::mem::take(&mut self.touching) {
            return false;
        }
        let velocity = self.velocity(now);
        self.samples.clear();
        let Some(velocity) = velocity else {
            return false;
        };
        if velocity.0.hypot(velocity.1) < MIN_START_SPEED {
            return false;
        }
        self.motion = Some(Motion {
            started: now,
            last: now,
            velocity,
            remainder: (0., 0.),
        });
        true
    }

    /// The speed over the last moments before `now`, in pixels per second.
    fn velocity(&self, now: Instant) -> Option<(f64, f64)> {
        let &(last, ..) = self.samples.back()?;
        if now.duration_since(last) > RELEASE_PAUSE {
            return None;
        }
        let &(first, ..) = self.samples.front()?;
        let span = last.duration_since(first).as_secs_f64();
        // One event tells no speed; two in the same instant, none either.
        if self.samples.len() < 3 || span < 0.005 {
            return None;
        }
        // Each movement happened over the time since the one before it, so
        // the first one's falls outside the span.
        let (dx, dy) = self
            .samples
            .iter()
            .skip(1)
            .fold((0., 0.), |(x, y), &(_, dx, dy)| (x + dx, y + dy));
        Some((dx / span, dy / span))
    }

    /// A click, a key or a wheel: the fling stops where it is.
    pub(crate) fn stop(&mut self) {
        self.motion = None;
    }

    /// The whole pixels the page moves by at `now`, or `None` once the fling
    /// is over.
    pub(crate) fn step(&mut self, now: Instant) -> Option<(i32, i32)> {
        let motion = self.motion.as_mut()?;
        let elapsed_ms = now.duration_since(motion.last).as_secs_f64() * 1000.;
        motion.last = now;
        // v(t) = v₀·(1 − f)^t, so over Δt it moves v₀·(1 − (1 − f)^Δt)/k,
        // where k = −ln(1 − f), per millisecond.
        let rate = -(1. - FRICTION_PER_MS).ln();
        let decay = (-rate * elapsed_ms).exp();
        let travelled = (1. - decay) / rate / 1000.;
        let (vx, vy) = motion.velocity;
        let x = motion.remainder.0 + vx * travelled;
        let y = motion.remainder.1 + vy * travelled;
        let (whole_x, whole_y) = (x.trunc(), y.trunc());
        motion.remainder = (x - whole_x, y - whole_y);
        motion.velocity = (vx * decay, vy * decay);
        let speed = motion.velocity.0.hypot(motion.velocity.1);
        if speed < STOP_SPEED || now.duration_since(motion.started) > LONGEST {
            self.motion = None;
        }
        Some((whole_x as i32, whole_y as i32))
    }

    #[cfg(test)]
    pub(crate) fn is_flinging(&self) -> bool {
        self.motion.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fingers moving `per_event` pixels down every 8 ms, `events` times,
    /// then lifting right away.
    fn swipe(fling: &mut Fling, events: u32, per_event: f64) -> Instant {
        let start = Instant::now();
        fling.touch();
        let mut now = start;
        for _ in 0..events {
            now += Duration::from_millis(8);
            fling.track(now, 0., per_event);
        }
        now
    }

    fn run(fling: &mut Fling, mut now: Instant) -> (i64, Duration) {
        let start = now;
        let mut total = 0;
        while let Some((_, dy)) = fling.step(now) {
            total += dy as i64;
            now += TICK;
        }
        (total, now - start)
    }

    #[test]
    fn a_flick_carries_on_and_slows_down() {
        let mut fling = Fling::default();
        // 20 px every 8 ms: 2500 px/s.
        let now = swipe(&mut fling, 12, 20.);
        assert!(fling.release(now));
        let first = fling.step(now + TICK).unwrap().1;
        let mut later = 0;
        let mut t = now + TICK;
        for _ in 0..50 {
            t += TICK;
            later = fling.step(t).unwrap().1;
        }
        assert!(first >= 19 && first <= 20, "first step {first}");
        assert!(later < first, "{later} after {first}");
        let (total, lasted) = run(&mut fling, t);
        assert!(total > 0);
        assert!(lasted < LONGEST);
    }

    #[test]
    fn the_distance_matches_firefoxs_friction() {
        let mut fling = Fling::default();
        let now = swipe(&mut fling, 12, 20.);
        assert!(fling.release(now));
        let (total, _) = run(&mut fling, now);
        // ∫ v₀·e^(−kt) dt = v₀/k, less what is left once it is slow enough
        // to stop: 2500 px/s and k ≈ 2 per second give a little under 1250.
        assert!((1100..=1260).contains(&total), "travelled {total}");
    }

    #[test]
    fn a_slow_scroll_or_a_pause_before_lifting_does_not_fling() {
        let mut fling = Fling::default();
        let now = swipe(&mut fling, 12, 0.5);
        assert!(!fling.release(now));

        let now = swipe(&mut fling, 12, 20.);
        assert!(!fling.release(now + Duration::from_millis(120)));
    }

    #[test]
    fn touching_down_stops_a_fling() {
        let mut fling = Fling::default();
        let now = swipe(&mut fling, 12, 20.);
        assert!(fling.release(now));
        fling.touch();
        assert!(!fling.is_flinging());
        // Lifting again without moving starts nothing.
        assert!(!fling.release(now + TICK * 2));
        assert!(fling.step(now + TICK * 3).is_none());
    }

    #[test]
    fn an_end_with_no_start_flings_nothing() {
        let mut fling = Fling::default();
        fling.track(Instant::now(), 0., 40.);
        assert!(!fling.release(Instant::now()));
    }
}
