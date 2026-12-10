//! Elapsed-time timers and deadlines that work on both native targets and `wasm32-unknown-unknown`.
//!
//! `std::time::Instant::now()` panics in Cloudflare Workers (`time not implemented on this
//! platform`). Every budget check in `fr-api` goes through [`Timer`] or [`Deadline`] instead of
//! naming `std::time::Instant` directly.

/// Elapsed-time timer for bounded ticks and background slices.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timer {
    #[cfg(not(target_arch = "wasm32"))]
    started: std::time::Instant,
    #[cfg(target_arch = "wasm32")]
    started_ms: f64,
}

impl Timer {
    /// Captures the current instant (`Instant::now()` natively, `Date.now()` in a Worker).
    pub(crate) fn start() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self {
                started: std::time::Instant::now(),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                started_ms: worker::js_sys::Date::now(),
            }
        }
    }

    /// Milliseconds elapsed since [`Self::start`]. Clamped at `0` if the host clock steps back.
    pub(crate) fn elapsed_ms(&self) -> u64 {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.started.elapsed().as_millis() as u64
        }
        #[cfg(target_arch = "wasm32")]
        {
            let diff = worker::js_sys::Date::now() - self.started_ms;
            if diff <= 0.0 || !diff.is_finite() {
                0
            } else {
                diff as u64
            }
        }
    }
}

/// Fixed millisecond budget from the point [`Self::after_ms`] is called.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Deadline {
    timer: Timer,
    budget_ms: u64,
}

impl Deadline {
    /// Returns a deadline `budget_ms` milliseconds from now.
    pub(crate) fn after_ms(budget_ms: u64) -> Self {
        Self {
            timer: Timer::start(),
            budget_ms,
        }
    }

    /// `true` once more than `budget_ms` milliseconds have elapsed.
    pub(crate) fn expired(&self) -> bool {
        self.timer.elapsed_ms() > self.budget_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn timer_and_deadline_track_elapsed_budget() {
        let timer = Timer::start();
        assert!(timer.elapsed_ms() < 5_000);

        let generous = Deadline::after_ms(60_000);
        assert!(!generous.expired());

        let immediate = Deadline::after_ms(0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(immediate.expired());
    }

    fn collect_rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let entries = std::fs::read_dir(dir).expect("read fr-api src dir");
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    /// Regression test: `std::time::Instant` and `std::time::SystemTime` panic at runtime on
    /// Cloudflare Workers (`wasm32-unknown-unknown`) with `time not implemented on this platform`.
    /// Production code in `fr-api` must use `crate::clock::{Timer, Deadline}` or `state.now()`.
    #[test]
    fn fr_api_production_code_forbids_std_time_instant_and_system_time() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs_files(&src_dir, &mut files);
        files.sort();
        let mut offenders = Vec::new();
        for path in files {
            let rel = path.strip_prefix(&src_dir).unwrap_or(&path);
            let name = rel.to_string_lossy();
            if name == "clock.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let content = std::fs::read_to_string(&path).expect("read source file");
            for (idx, line) in content.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed == "#[cfg(test)]" {
                    break;
                }
                if trimmed.starts_with("//") {
                    continue;
                }
                if trimmed.contains("std::time::Instant")
                    || trimmed.contains("std::time::SystemTime")
                    || trimmed.contains("Instant::now(")
                    || trimmed.contains("SystemTime::now(")
                {
                    offenders.push(format!("{}:{}: {trimmed}", name, idx + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "std::time::Instant / SystemTime panics on Cloudflare Workers (wasm32); use crate::clock or state.now() instead:\n{}",
            offenders.join("\n")
        );
    }
}
