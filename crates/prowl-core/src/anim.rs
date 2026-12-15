/// A value that eases toward its target, independent of frame rate.
#[derive(Default, Clone, Copy)]
pub struct Smooth {
    pub value: f32,
    pub target: f32,
}

impl Smooth {
    /// Advances by `dt` seconds; reaches ~98% of the way in `duration_ms`. Returns true while moving.
    pub fn step(&mut self, dt: f32, duration_ms: f32) -> bool {
        let tau = duration_ms / 4000.0;
        if tau > 0.0 {
            self.value += (self.target - self.value) * (1.0 - (-dt / tau).exp());
        }
        if tau <= 0.0 || (self.target - self.value).abs() < 1e-3 {
            self.value = self.target;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles_within_a_few_durations_at_any_frame_rate() {
        for fps in [60.0, 75.0, 144.0] {
            let mut s = Smooth { value: 0.0, target: 10.0 };
            let mut frames = 0;
            while s.step(1.0 / fps, 100.0) {
                frames += 1;
                assert!(s.value <= 10.0);
            }
            assert_eq!(s.value, 10.0);
            assert!((frames as f32) < fps * 0.4, "{fps} fps took {frames} frames");
        }
    }

    #[test]
    fn zero_duration_jumps() {
        let mut s = Smooth { value: 0.0, target: 3.0 };
        assert!(!s.step(0.016, 0.0));
        assert_eq!(s.value, 3.0);
    }
}
