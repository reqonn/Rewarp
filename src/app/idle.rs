//! Giving memory back while nobody uses the window.

const QUIET_SECS: f64 = 4.0;

#[derive(Default)]
pub struct IdleTrim {
    last_use: f64,
    trimmed: bool,
}

#[derive(Debug, PartialEq)]
pub enum IdleStep {
    Nothing,
    LookAgainIn(f64),
    Trim,
}

impl IdleTrim {
    /// `Trim` comes once per quiet time.
    pub fn step(&mut self, now: f64, used: bool, clip_open: bool) -> IdleStep {
        if used || clip_open {
            self.last_use = now;
            self.trimmed = false;
        }
        if clip_open || self.trimmed {
            return IdleStep::Nothing;
        }
        let left = self.last_use + QUIET_SECS - now;
        if left > 0.0 {
            return IdleStep::LookAgainIn(left);
        }
        self.trimmed = true;
        IdleStep::Trim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_once_per_quiet_time() {
        let mut idle = IdleTrim::default();
        assert_eq!(idle.step(1.0, true, false), IdleStep::LookAgainIn(4.0));
        assert_eq!(idle.step(4.0, false, false), IdleStep::LookAgainIn(1.0));
        assert_eq!(idle.step(5.0, false, false), IdleStep::Trim);
        assert_eq!(idle.step(60.0, false, false), IdleStep::Nothing);
        assert_eq!(idle.step(61.0, true, false), IdleStep::LookAgainIn(4.0));
        assert_eq!(idle.step(65.0, false, false), IdleStep::Trim);
    }

    #[test]
    fn never_with_a_clip_open() {
        let mut idle = IdleTrim::default();
        assert_eq!(idle.step(100.0, false, true), IdleStep::Nothing);
        // The quiet time starts when the clip is closed.
        assert_eq!(idle.step(101.0, false, false), IdleStep::LookAgainIn(3.0));
    }
}
