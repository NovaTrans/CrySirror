// SPDX-License-Identifier: MPL-2.0
use super::{
    Clock, Engine, R,
    assets::{Files, Source},
    host,
};
use anyhow::{Context, Result};

impl Clock {
    pub(super) fn from_player(files: &Files, index: usize) -> Result<Self> {
        let mut clock = Self {
            time_scale: 1.0,
            fixed_delta: 0.02,
            maximum_delta: 1.0 / 3.0,
            ..Default::default()
        };
        let Some(info) = files.files[index]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 5)
        else {
            return Ok(clock);
        };
        let src = Source {
            file: index,
            path_id: info.path_id,
        };
        if files.tree(src).is_none() {
            return Ok(clock);
        }
        let data = files.decode(src)?;
        let read = |key| {
            data.float(key)
                .filter(|v| v.is_finite())
                .map(|v| v as f32)
                .with_context(|| format!("TimeManager {key}"))
        };
        clock.fixed_delta = read("Fixed Timestep")?;
        clock.maximum_delta = read("Maximum Allowed Timestep")?;
        clock.time_scale = read("m_TimeScale")?;
        anyhow::ensure!(
            clock.fixed_delta > 0.0
                && clock.maximum_delta >= clock.fixed_delta
                && clock.time_scale >= 0.0,
            "invalid TimeManager clock settings"
        );
        Ok(clock)
    }

    pub(super) fn advance_frame(&mut self, elapsed_ms: u64, realtime_ms: u64) {
        self.realtime = realtime_ms as f64 / 1000.0;
        self.frame += 1;
        self.unscaled_delta = if self.capture_delta > 0.0 {
            self.capture_delta
        } else if self.capture_rate > 0 {
            1.0 / self.capture_rate as f32
        } else {
            elapsed_ms as f32 / 1000.0
        };
        self.unscaled_time += f64::from(self.unscaled_delta);
        self.delta = (self.unscaled_delta * self.time_scale).min(self.maximum_delta);
        self.time += f64::from(self.delta);
        self.accumulator += f64::from(self.delta);
    }

    pub(super) fn current_time(&self) -> f64 {
        if self.in_fixed {
            self.fixed_time
        } else {
            self.time
        }
    }
    pub(super) fn current_unscaled_time(&self) -> f64 {
        if self.in_fixed {
            self.fixed_unscaled_time
        } else {
            self.unscaled_time
        }
    }
    pub(super) fn fixed_unscaled_delta(&self) -> f32 {
        if self.time_scale > 0.0 {
            self.fixed_delta / self.time_scale
        } else {
            0.0
        }
    }
    fn begin_fixed(&mut self) -> bool {
        let step = f64::from(self.fixed_delta);
        if !(step > 0.0 && self.time_scale > 0.0 && self.accumulator >= step) {
            return false;
        }
        self.accumulator -= step;
        self.fixed_time += step;
        self.fixed_unscaled_time =
            self.unscaled_time - self.accumulator / f64::from(self.time_scale);
        self.in_fixed = true;
        true
    }
}

pub(super) fn fixed_updates(engine: &Engine, mut tick: impl FnMut() -> R<()>) -> R<()> {
    let lock = || {
        engine
            .clock
            .lock()
            .map_err(|_| host("Unity fixed clock lock"))
    };
    while lock()?.begin_fixed() {
        let result = tick();
        lock()?.in_fixed = false;
        result?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_steps_follow_scaled_time_and_keep_remainder() {
        let mut c = Clock {
            time_scale: 1.0,
            fixed_delta: 0.02,
            maximum_delta: 0.06,
            ..Default::default()
        };
        c.advance_frame(10, 10);
        assert!(!c.begin_fixed());
        c.advance_frame(45, 55);
        assert!(c.begin_fixed());
        assert!((c.current_time() - 0.02).abs() < 1e-6);
        assert!(c.begin_fixed());
        assert!(!c.begin_fixed());
        c.in_fixed = false;
        c.time_scale = 0.;
        c.advance_frame(1000, 1055);
        assert!(!c.begin_fixed());
        assert!((c.current_time() - 0.055).abs() < 1e-6);
        assert!((c.current_unscaled_time() - 1.055).abs() < 1e-6);
        c.time_scale = 0.5;
        c.advance_frame(500, 1555);
        assert_eq!(c.delta, c.maximum_delta);
        assert_eq!(c.unscaled_delta, 0.5);
        assert_eq!(c.fixed_unscaled_delta(), 0.04);
        assert_eq!(
            std::iter::from_fn(|| c.begin_fixed().then_some(())).count(),
            3
        );
    }
}
