//! Deterministic fixed-timestep simulation clock.

use serde::{Deserialize, Serialize};

/// Tracks discrete fixed simulation ticks and accumulated frame time.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SimClock {
    fixed_dt: f32,
    tick: u64,
    accumulator: f64,
    max_substeps: u32,
}

impl SimClock {
    /// Create a clock with a fixed timestep in seconds (for example `1.0 / 60.0`).
    pub fn new(fixed_dt: f32) -> Self {
        assert!(
            fixed_dt.is_finite() && fixed_dt > 0.0,
            "fixed_dt must be positive and finite"
        );
        Self {
            fixed_dt,
            tick: 0,
            accumulator: 0.0,
            max_substeps: 8,
        }
    }

    /// Create a clock starting at a specific tick (used across continuous multi-scene transitions).
    pub fn new_at_tick(fixed_dt: f32, start_tick: u64) -> Self {
        let mut clock = Self::new(fixed_dt);
        clock.tick = start_tick;
        clock
    }

    pub fn with_max_substeps(mut self, max_substeps: u32) -> Self {
        self.max_substeps = max_substeps.max(1);
        self
    }

    pub fn max_substeps(&self) -> u32 {
        self.max_substeps
    }

    pub fn fixed_dt(&self) -> f32 {
        self.fixed_dt
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.tick as f64 * self.fixed_dt as f64
    }

    /// Advance by exactly one deterministic fixed tick.
    pub fn advance_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// Accumulate real frame delta and return how many fixed substeps should run.
    pub fn accumulate(&mut self, frame_dt: f32) -> u32 {
        if !frame_dt.is_finite() || frame_dt <= 0.0 {
            return 0;
        }
        let step = f64::from(self.fixed_dt);
        let max_dt = step * f64::from(self.max_substeps);
        let clamped = f64::from(frame_dt).min(max_dt);
        self.accumulator += clamped;
        let mut steps = 0;
        while self.accumulator >= step && steps < self.max_substeps {
            self.accumulator -= step;
            steps += 1;
        }
        if steps == self.max_substeps && self.accumulator >= step {
            self.accumulator %= step;
        }
        steps
    }

    /// Interpolation alpha in `[0, 1)` for rendering between ticks.
    pub fn alpha(&self) -> f32 {
        let ratio = (self.accumulator / f64::from(self.fixed_dt)) as f32;
        if !ratio.is_finite() || ratio <= 0.0 {
            0.0
        } else if ratio >= 1.0 {
            1.0 - f32::EPSILON
        } else {
            ratio
        }
    }

    /// Discard pending fractional frame time without altering the tick counter.
    pub fn clear_accumulator(&mut self) {
        self.accumulator = 0.0;
    }

    pub fn reset(&mut self) {
        self.tick = 0;
        self.accumulator = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_ticks_and_accumulator() {
        let mut clock = SimClock::new(1.0 / 60.0);
        assert_eq!(clock.tick(), 0);
        clock.advance_tick();
        assert_eq!(clock.tick(), 1);
        assert!((clock.elapsed_secs() - (1.0 / 60.0)).abs() < 1e-6);

        let steps = clock.accumulate(0.051);
        assert_eq!(steps, 3);
        assert!(clock.alpha() >= 0.0 && clock.alpha() < 1.0);
    }

    #[test]
    fn accumulator_tracks_wall_time_across_render_frame_rates() {
        let fixed_dt = 1.0 / 60.0;
        let duration_secs = 10.0_f64;
        for fps in [
            15, 24, 30, 48, 50, 60, 72, 75, 90, 120, 144, 165, 180, 240, 360,
        ] {
            let mut clock = SimClock::new(fixed_dt);
            let frame_dt = 1.0_f32 / fps as f32;
            let frames = fps * 10;
            let mut total_steps = 0_u64;
            for _ in 0..frames {
                let steps = clock.accumulate(frame_dt);
                assert!(steps <= clock.max_substeps(), "fps {fps}");
                let alpha = clock.alpha();
                assert!((0.0..1.0).contains(&alpha), "fps {fps} alpha={alpha}");
                total_steps += u64::from(steps);
            }
            let expected = (duration_secs / f64::from(fixed_dt)).floor() as u64;
            assert!(
                total_steps.abs_diff(expected) <= 1,
                "fps {fps}: got {total_steps} steps, expected ~{expected}"
            );
        }
    }

    #[test]
    fn hitch_clamping_keeps_accumulator_below_one_tick_and_ignores_bad_deltas() {
        let fixed_dt = 1.0 / 60.0;
        for max_substeps in 1..=8 {
            let mut clock = SimClock::new(fixed_dt).with_max_substeps(max_substeps);
            assert_eq!(clock.accumulate(0.0), 0);
            assert_eq!(clock.accumulate(-0.02), 0);
            assert_eq!(clock.accumulate(f32::NAN), 0);
            assert_eq!(clock.accumulate(f32::INFINITY), 0);
            // Bring accumulator right below one tick, then feed repeated long hitches.
            assert_eq!(clock.accumulate(fixed_dt - 1e-7), 0);
            for _ in 0..200 {
                let steps = clock.accumulate(0.5);
                assert_eq!(steps, max_substeps);
                assert!(
                    (0.0..1.0).contains(&clock.alpha()),
                    "max_substeps={max_substeps} alpha={}",
                    clock.alpha()
                );
            }
            // A tiny delta after clamped hitches must not leak an extra overflow tick.
            assert_eq!(clock.accumulate(1e-8), 0);
            clock.clear_accumulator();
            assert_eq!(clock.alpha(), 0.0);
        }
    }
}
