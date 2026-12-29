//! Shared parser for ffmpeg's `-progress pipe:1` output.
//!
//! Both the editor runner and the recording finalizer pass `-progress pipe:1` to ffmpeg and
//! feed the stdout lines through [`ProgressParser`] to turn `out_time_*` / `speed` fields into
//! a 0..=1 progress sample.

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressSample {
    pub progress: f64,
    pub speed: Option<String>,
}

pub struct ProgressParser {
    expected_ms: i64,
    out_us: i64,
    speed: Option<String>,
}

impl ProgressParser {
    /// `expected_ms` is the total output duration used as the 100% reference. Values `<= 0`
    /// leave progress at 0 (callers render an indeterminate bar in that case).
    pub fn new(expected_ms: i64) -> Self {
        Self {
            expected_ms,
            out_us: 0,
            speed: None,
        }
    }

    pub fn feed(&mut self, line: &str) -> Option<ProgressSample> {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<i64>() {
                self.out_us = self.out_us.max(us.max(0));
            }
        } else if let Some(v) = line.strip_prefix("out_time_ms=") {
            // Despite the name, ffmpeg reports microseconds here as well.
            if let Ok(us) = v.trim().parse::<i64>() {
                self.out_us = self.out_us.max(us.max(0));
            }
        } else if let Some(v) = line.strip_prefix("speed=") {
            let v = v.trim();
            if !v.is_empty() && v != "N/A" {
                self.speed = Some(v.to_string());
            }
        } else if line.starts_with("progress=") {
            let out_ms = self.out_us as f64 / 1000.0;
            let progress = if self.expected_ms > 0 {
                (out_ms / self.expected_ms as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Some(ProgressSample {
                progress,
                speed: self.speed.clone(),
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_out_time_speed_and_progress_markers() {
        let mut parser = ProgressParser::new(10_000);
        assert!(parser.feed("frame=10").is_none());
        assert!(parser.feed("out_time_us=2500000").is_none());
        assert!(parser.feed("speed=1.5x").is_none());
        let sample = parser.feed("progress=continue").unwrap();
        assert!((sample.progress - 0.25).abs() < 1e-9);
        assert_eq!(sample.speed.as_deref(), Some("1.5x"));

        // out_time_ms is also microseconds; progress never moves backwards.
        assert!(parser.feed("out_time_ms=1000000").is_none());
        let sample = parser.feed("progress=continue").unwrap();
        assert!((sample.progress - 0.25).abs() < 1e-9);
    }

    #[test]
    fn clamps_progress_and_ignores_missing_expected_duration() {
        let mut parser = ProgressParser::new(1_000);
        assert!(parser.feed("out_time_us=5000000").is_none());
        assert_eq!(parser.feed("progress=continue").unwrap().progress, 1.0);

        let mut unknown = ProgressParser::new(0);
        assert!(unknown.feed("out_time_us=5000000").is_none());
        let sample = unknown.feed("progress=continue").unwrap();
        assert_eq!(sample.progress, 0.0);
        assert_eq!(sample.speed, None);
    }

    #[test]
    fn ignores_na_speed_and_bad_numbers() {
        let mut parser = ProgressParser::new(1_000);
        assert!(parser.feed("speed=N/A").is_none());
        assert!(parser.feed("out_time_us=not-a-number").is_none());
        let sample = parser.feed("progress=end").unwrap();
        assert_eq!(sample.progress, 0.0);
        assert_eq!(sample.speed, None);
    }
}
