//! Scale baselines for the `IT-PERF` probes.
//!
//! A baseline is a small, reviewable text file of named measurements recorded
//! on the reference machine with `UPDATE_GOLDEN=1`. Comparisons are
//! informational by design: every probe prints the difference and warns when a
//! measurement grows far past its baseline, but a baseline never fails a test —
//! the values depend on the machine, the build profile and the load on the box.
//!
//! Files live in `ccineud-testkit/tests/perf/<case>_<profile>.txt`, one per
//! build profile, because a debug run is not comparable with a release record.

use std::path::{Path, PathBuf};

/// The build profile the running tests were compiled with.
pub fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// The baseline file of one probe in the current profile.
pub fn baseline_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("perf")
        .join(format!("{name}_{}.txt", profile()))
}

/// Named measurements of one probe run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Baseline {
    entries: Vec<(String, f64)>,
}

impl Baseline {
    /// An empty record.
    pub fn new() -> Baseline {
        Baseline::default()
    }

    /// Sets one measurement (replacing a key that repeats).
    pub fn set(&mut self, key: &str, value: f64) {
        match self
            .entries
            .iter_mut()
            .find(|(existing, _)| existing == key)
        {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key.to_owned(), value)),
        }
    }

    /// One measurement by name.
    pub fn get(&self, key: &str) -> Option<f64> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| *value)
    }

    /// The measurements in insertion order.
    pub fn entries(&self) -> &[(String, f64)] {
        &self.entries
    }

    /// The reviewable text form: one `key value` line per measurement.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "# IT-PERF baseline, profile {}, recorded with UPDATE_GOLDEN=1\n",
            profile()
        ));
        for (key, value) in &self.entries {
            out.push_str(&format!("{key} {value}\n"));
        }
        out
    }

    /// Parses [`Baseline::to_text`]; comment and blank lines are ignored.
    pub fn parse(text: &str) -> Baseline {
        let mut baseline = Baseline::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split_whitespace();
            let Some(key) = fields.next() else {
                continue;
            };
            let Some(value) = fields.next().and_then(|value| value.parse::<f64>().ok()) else {
                continue;
            };
            baseline.set(key, value);
        }
        baseline
    }
}

/// Whether the caller asked for baselines to be (re)recorded.
pub fn update_requested() -> bool {
    std::env::var_os("UPDATE_GOLDEN").is_some()
}

/// Writes the baseline of a probe and returns the path.
///
/// Recording is explicit for the same reason as golden updates: the file has to
/// be reviewed before it becomes the comparison point.
pub fn save(name: &str, baseline: &Baseline) -> PathBuf {
    let path = baseline_path(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("perf baseline directory");
    }
    std::fs::write(&path, baseline.to_text()).expect("write perf baseline");
    path
}

/// Loads the recorded baseline of a probe in the current profile, if any.
pub fn load(name: &str) -> Option<Baseline> {
    let path = baseline_path(name);
    let text = std::fs::read_to_string(&path).ok()?;
    Some(Baseline::parse(&text))
}

/// Prints the comparison of one probe run against its baseline.
///
/// `warn_ratio` is the factor past which a measurement is flagged; the report
/// never fails the test and prints `no baseline` when none is recorded for this
/// profile.
pub fn report(name: &str, current: &Baseline, warn_ratio: f64) {
    let path = baseline_path(name);
    let Some(baseline) = load(name) else {
        println!(
            "perf baseline {name}: none for profile {} ({}); run with UPDATE_GOLDEN=1 to record one",
            profile(),
            path.display()
        );
        return;
    };
    println!("perf baseline {name} ({}):", path.display());
    let mut warnings = 0;
    for (key, value) in current.entries() {
        match baseline.get(key) {
            Some(reference) if *value != 0.0 => {
                let ratio = value / reference;
                let delta = (ratio - 1.0) * 100.0;
                let flag = if ratio > warn_ratio {
                    warnings += 1;
                    "  WARN past the tolerance"
                } else {
                    ""
                };
                println!("  {key}: {reference:.3} -> {value:.3} ({delta:+.1}%){flag}");
            }
            Some(reference) => {
                println!("  {key}: {reference:.3} -> {value:.3}");
            }
            None => println!("  {key}: - -> {value:.3} (new)"),
        }
    }
    for (key, reference) in baseline.entries() {
        if current.get(key).is_none() {
            println!("  {key}: {reference:.3} -> - (gone)");
        }
    }
    if warnings > 0 {
        println!(
            "perf baseline {name}: {warnings} measurement(s) past {warn_ratio:.1}x; informational only"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_text_round_trips() {
        let mut baseline = Baseline::new();
        baseline.set("step_p50_ms", 12.5);
        baseline.set("steps", 600.0);
        baseline.set("step_p50_ms", 13.5);
        let text = baseline.to_text();
        assert!(text.starts_with("# IT-PERF baseline, profile "));
        let parsed = Baseline::parse(&text);
        assert_eq!(parsed.entries(), baseline.entries());
        assert_eq!(parsed.get("step_p50_ms"), Some(13.5));
        assert_eq!(parsed.get("steps"), Some(600.0));
        assert_eq!(parsed.get("missing"), None);
    }

    #[test]
    fn baseline_parse_ignores_comments_and_malformed_lines() {
        let parsed = Baseline::parse("# comment\n\nloose\nalpha 1.0 extra\nbeta 2.5\nbeta nope\n");
        assert_eq!(parsed.entries(), &[("alpha".to_owned(), 1.0), ("beta".to_owned(), 2.5)]);
    }

    #[test]
    fn baseline_paths_are_per_profile() {
        let path = baseline_path("it_perf_001");
        assert!(path.ends_with(format!("perf/it_perf_001_{}.txt", profile())));
    }
}
