//! What the agents on an API key cost today (docs/app_shell.md part 5: a spending limit per day).
//!
//! The adapters report each session's cost so far (ACP `usage_update`, `cost`). `Sessions` turns
//! those running totals into what each update added; `Ledger` keeps today's sum per agent in
//! `spend.json` beside the settings file. A new day starts from zero. Only money is counted: a
//! cost in another unit, or a cost on a subscription, is not added.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Today in local time, `2026-11-08`.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// `$0.42`
pub fn dollars(n: f64) -> String {
    format!("${:.2}", n.max(0.0))
}

/// The chat's line when the limit stops the agent.
pub fn limit_line(limit: f64) -> String {
    format!("Today's limit of {} is reached.", dollars(limit))
}

/// Has today's spend reached the limit? No limit is never reached.
pub fn reached(spent: f64, limit: Option<f64>) -> bool {
    limit.is_some_and(|l| spent >= l)
}

/// Today's spend per agent, in a file.
pub struct Ledger {
    file: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Day {
    day: String,
    #[serde(default)]
    usd: HashMap<String, f64>,
}

impl Ledger {
    pub fn new(file: &Path) -> Ledger {
        Ledger { file: file.to_path_buf() }
    }

    /// `spend.json` beside the settings file.
    pub fn app() -> Ledger {
        Ledger::new(&crate::settings::settings_file().with_file_name("spend.json"))
    }

    fn read(&self, day: &str) -> Day {
        let d: Day = std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if d.day == day {
            d
        } else {
            Day { day: day.to_string(), usd: HashMap::new() }
        }
    }

    /// What `agent` spent on `day`.
    pub fn spent(&self, agent: &str, day: &str) -> f64 {
        self.read(day).usd.get(agent).copied().unwrap_or(0.0)
    }

    /// Add `usd` to what `agent` spent on `day`; returns the new sum. The file is replaced whole.
    pub fn add(&self, agent: &str, day: &str, usd: f64) -> Result<f64, String> {
        let mut d = self.read(day);
        let sum = d.usd.get(agent).copied().unwrap_or(0.0) + usd.max(0.0);
        d.usd.insert(agent.to_string(), sum);
        let text = serde_json::to_string_pretty(&d).map_err(|e| e.to_string())?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.file).map_err(|e| format!("{}: {e}", self.file.display()))?;
        Ok(sum)
    }
}

/// The last running total each session reported, so each report adds only what is new.
#[derive(Default)]
pub struct Sessions {
    last: HashMap<String, f64>,
}

impl Sessions {
    /// A session reported `total` so far, in `currency`. Returns the new money to add (0 for a
    /// unit that is not US dollars). A total below the last one means the adapter started
    /// counting again, so all of it is new.
    pub fn report(&mut self, session: &str, total: f64, currency: &str) -> f64 {
        if !currency.eq_ignore_ascii_case("USD") || !total.is_finite() || total < 0.0 {
            return 0.0;
        }
        let before = self.last.insert(session.to_string(), total).unwrap_or(0.0);
        if total >= before {
            total - before
        } else {
            total
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("music-spend-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("spend.json")
    }

    #[test]
    fn spend_adds_up_per_agent_and_a_new_day_starts_at_zero() {
        let f = file("day");
        let l = Ledger::new(&f);
        assert_eq!(l.spent("claude", "2026-11-08"), 0.0);
        assert!((l.add("claude", "2026-11-08", 0.25).unwrap() - 0.25).abs() < 1e-9);
        assert!((l.add("claude", "2026-11-08", 0.5).unwrap() - 0.75).abs() < 1e-9);
        l.add("codex", "2026-11-08", 1.0).unwrap();
        assert!((l.spent("claude", "2026-11-08") - 0.75).abs() < 1e-9);
        assert!((Ledger::new(&f).spent("codex", "2026-11-08") - 1.0).abs() < 1e-9);
        // the next day
        assert_eq!(l.spent("claude", "2026-11-09"), 0.0);
        l.add("claude", "2026-11-09", 0.1).unwrap();
        assert_eq!(l.spent("claude", "2026-11-08"), 0.0, "yesterday is gone once today is written");
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
    }

    #[test]
    fn a_broken_file_reads_as_nothing_spent() {
        let f = file("broken");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "not json").unwrap();
        let l = Ledger::new(&f);
        assert_eq!(l.spent("claude", "2026-11-08"), 0.0);
        l.add("claude", "2026-11-08", 0.2).unwrap();
        assert!((l.spent("claude", "2026-11-08") - 0.2).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(f.parent().unwrap());
    }

    #[test]
    fn running_totals_become_what_each_report_adds() {
        let mut s = Sessions::default();
        assert!((s.report("a", 0.10, "USD") - 0.10).abs() < 1e-9);
        assert!((s.report("a", 0.25, "USD") - 0.15).abs() < 1e-9);
        assert_eq!(s.report("a", 0.25, "USD"), 0.0);
        // another session counts on its own
        assert!((s.report("b", 0.05, "usd") - 0.05).abs() < 1e-9);
        // the adapter counted again from zero
        assert!((s.report("a", 0.02, "USD") - 0.02).abs() < 1e-9);
        // not money
        assert_eq!(s.report("a", 9.0, "credits"), 0.0);
        assert_eq!(s.report("a", f64::NAN, "USD"), 0.0);
    }

    #[test]
    fn the_limit_and_its_line() {
        assert!(!reached(4.99, Some(5.0)));
        assert!(reached(5.0, Some(5.0)));
        assert!(!reached(1e9, None));
        assert_eq!(limit_line(5.0), "Today's limit of $5.00 is reached.");
        assert_eq!(dollars(0.4249), "$0.42");
    }
}
