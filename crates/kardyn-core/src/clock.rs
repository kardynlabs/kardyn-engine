//! Deterministic fixed-timestep simulation clock.

use serde::{Deserialize, Serialize};

/// Tracks discrete fixed simulation ticks and accumulated frame time.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SimClock {
    fixed_dt: f32,
    tick: u64,
    accumulator: f32,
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
        let clamped = frame_dt.min(self.fixed_dt * self.max_substeps as f32);
        self.accumulator += clamped;
        let mut steps = 0;
        while self.accumulator >= self.fixed_dt && steps < self.max_substeps {
            self.accumulator -= self.fixed_dt;
            steps += 1;
        }
        steps
    }

    /// Interpolation alpha in `[0, 1)` for rendering between ticks.
    pub fn alpha(&self) -> f32 {
        (self.accumulator / self.fixed_dt).clamp(0.0, 1.0)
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
}
