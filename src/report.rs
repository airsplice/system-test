//! What a run measured, and what to make of it: the samples (also written
//! to `metrics.csv` as they are taken), each step's result (`steps.csv`),
//! and the verdict written to `report.md`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use anyhow::Result;

/// Memory may end this much above where it began before it counts as
/// growing: the larger of the two.
const MEMORY_SLACK: f64 = 32.0;
const MEMORY_SLACK_PART: f64 = 0.15;
/// More memory a tool may end with when it draws with Mesa's software
/// Vulkan driver. The driver sets aside about 1,900 blocks of 32 KiB when
/// the tool starts and first writes to them minutes later, at no fixed
/// time and again after the tool is restarted: one step of 30 to 45 MiB
/// that no warm-up can be sure to cover. The blocks are there from the
/// start, so it cannot go further.
const SOFTWARE_DRAWING_STEP: f64 = 48.0;
const THREAD_SLACK: f64 = 8.0;
/// Open files a tool may gain. On Windows the count is every handle a
/// process holds (events, threads, sections, registry keys), some 450 of
/// them, and a tool started again part way through a run settles with
/// some 15 more or fewer than it had: in six stress runs Display went from
/// 436 or 438 to between 450 and 453, and by no more in a run six times as
/// long.
const FILE_SLACK: f64 = if cfg!(windows) { 48.0 } else { 16.0 };
/// Lighting sends DMX 40 times a second; receivers give up on a source
/// after a few seconds of silence.
const DMX_SLOWEST: f64 = 30.0;
const DMX_LONGEST_GAP: f64 = 1.0;
/// Samples needed after the warm-up to say whether something is growing.
const ENOUGH: usize = 12;

#[derive(Clone, Debug)]
pub struct StepResult {
    pub pass: u64,
    pub name: String,
    pub seconds: f64,
    /// Seconds to the DMX, to what is sent, and to what is shown, each
    /// being as expected.
    pub reached: [Option<f64>; 3],
    pub problems: Vec<String>,
}

/// Something done to a tool on purpose, and how it came back.
#[derive(Clone, Debug)]
pub struct Fault {
    /// Seconds into the run.
    pub at: f64,
    pub pass: u64,
    /// `froze player for 3 s`, `killed and restarted graphics`.
    pub what: String,
    /// Seconds from the tool carrying on (or being started again) to the
    /// stage being as it was; none when it never was.
    pub recovered: Option<f64>,
    pub problems: Vec<String>,
}

pub struct Record {
    /// Seconds into the run, and the value, by subject and measure.
    series: BTreeMap<(String, &'static str), Vec<(f64, f64)>>,
    pub steps: Vec<StepResult>,
    pub injected: Vec<Fault>,
    /// What the run was put under, for the report.
    pub conditions: Vec<String>,
    /// Anything else that failed the run: a tool that exited, a panic in a
    /// log.
    pub faults: Vec<String>,
    /// Seconds into the run before which nothing is judged for growth,
    /// when that is later than the usual warm-up: a show day has been
    /// through one whole session, so every kind of clip has played once.
    pub warm: f64,
    /// The tools found drawing in software, which may end with
    /// [`SOFTWARE_DRAWING_STEP`] more memory than the others.
    pub software: std::collections::BTreeSet<String>,
    /// When the run began by the calendar's clock, worked out the first
    /// time it is asked, and how long the computer has been found asleep
    /// since (see [`Record::awake`]).
    began: Option<std::time::SystemTime>,
    slept: f64,
    metrics: std::io::BufWriter<std::fs::File>,
    step_log: std::io::BufWriter<std::fs::File>,
}

fn median(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    if v.is_empty() { 0.0 } else { v[v.len() / 2] }
}

/// How much longer the calendar says a run has gone on than the run's own
/// clock does, beyond the sleeps already counted, when that is long enough
/// to be the computer having slept and not a clock being set.
fn sleep(by_calendar: f64, by_run: f64, counted: f64) -> Option<f64> {
    let gap = by_calendar - by_run - counted;
    (gap > 5.0).then_some(gap)
}

fn percentile(values: &[f64], part: f64) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    if v.is_empty() { 0.0 } else { v[((v.len() - 1) as f64 * part).round() as usize] }
}

/// The medians of the first and last thirds of a series after its warm-up
/// (the first minute, a tenth of the run, or `floor` seconds, whichever
/// is longest); none when too few samples are left to say.
pub fn drift(series: &[(f64, f64)], floor: f64) -> Option<(f64, f64)> {
    let end = series.last()?.0;
    let warm = 60f64.max(end * 0.1).max(floor);
    let kept: Vec<f64> = series.iter().filter(|(t, _)| *t >= warm).map(|(_, v)| *v).collect();
    if kept.len() < ENOUGH {
        return None;
    }
    let third = kept.len() / 3;
    Some((median(&kept[..third]), median(&kept[kept.len() - third..])))
}

impl Record {
    pub fn new(dir: &Path) -> Result<Record> {
        let mut metrics = std::io::BufWriter::new(std::fs::File::create(dir.join("metrics.csv"))?);
        writeln!(metrics, "seconds,subject,measure,value")?;
        let mut step_log = std::io::BufWriter::new(std::fs::File::create(dir.join("steps.csv"))?);
        writeln!(step_log, "pass,step,seconds,passed,problems")?;
        Ok(Record { series: BTreeMap::new(), steps: Vec::new(), injected: Vec::new(), conditions: Vec::new(), faults: Vec::new(), warm: 0.0, software: Default::default(), began: None, slept: 0.0, metrics, step_log })
    }

    /// Notice the computer having slept: call it with the run's own time
    /// whenever the tools are measured. A run is timed by a clock that
    /// stops while the computer sleeps, and the calendar's does not, so
    /// the two part by the length of a sleep. A run that was slept through
    /// is no test: connections time out, fades jump, and a run of
    /// minutes takes hours. It fails, saying so.
    pub fn awake(&mut self, seconds: f64) {
        let began = *self.began.get_or_insert_with(|| std::time::SystemTime::now() - std::time::Duration::from_secs_f64(seconds.max(0.0)));
        let by_calendar = began.elapsed().map(|d| d.as_secs_f64()).unwrap_or(seconds);
        if let Some(gap) = sleep(by_calendar, seconds, self.slept) {
            self.slept += gap;
            self.faults.push(format!("the computer slept for about {gap:.0} s, {seconds:.0} s into the run: a run that was slept through is not a fair test, so run it again"));
        }
    }

    pub fn sample(&mut self, seconds: f64, subject: &str, measure: &'static str, value: f64) {
        self.series.entry((subject.to_string(), measure)).or_default().push((seconds, value));
        let _ = writeln!(self.metrics, "{seconds:.1},{subject},{measure},{value:.3}");
    }

    pub fn step(&mut self, result: StepResult) {
        let _ = writeln!(self.step_log, "{},{},{:.3},{},\"{}\"", result.pass, result.name.replace(',', ";"), result.seconds, result.problems.is_empty(), result.problems.join("; ").replace('"', "'"));
        let _ = self.step_log.flush();
        let _ = self.metrics.flush();
        self.steps.push(result);
    }

    pub fn failed_steps(&self) -> usize {
        self.steps.iter().filter(|s| !s.problems.is_empty()).count()
    }

    fn values(&self, subject: &str, measure: &str) -> Vec<f64> {
        self.series.iter().find(|((s, m), _)| s == subject && *m == measure).map(|(_, v)| v.iter().map(|(_, v)| *v).collect()).unwrap_or_default()
    }

    /// Why the run failed, one line each; empty when it passed.
    pub fn failures(&self) -> Vec<String> {
        let mut out = self.faults.clone();
        let failed = self.failed_steps();
        if failed > 0 {
            out.push(format!("{failed} of {} steps did not reach what they expected", self.steps.len()));
        }
        let lost = self.injected.iter().filter(|f| f.recovered.is_none()).count();
        if lost > 0 {
            out.push(format!("the stage did not come back after {lost} of {} faults", self.injected.len()));
        }
        for ((subject, measure), series) in &self.series {
            let values: Vec<f64> = series.iter().map(|(_, v)| *v).collect();
            match *measure {
                "memory_mib" | "threads" | "open_files" => {
                    let Some((first, last)) = drift(series, self.warm) else { continue };
                    let (slack, what, unit) = match *measure {
                        "memory_mib" => (MEMORY_SLACK.max(first * MEMORY_SLACK_PART) + if self.software.contains(subject) { SOFTWARE_DRAWING_STEP } else { 0.0 }, "memory", " MiB"),
                        "threads" => (THREAD_SLACK, "threads", ""),
                        _ => (FILE_SLACK, "open files", ""),
                    };
                    if last - first > slack {
                        out.push(format!("{subject}: {what} grew from {first:.0}{unit} to {last:.0}{unit}"));
                    }
                }
                "dmx_longest_gap_s" => {
                    let worst = values.iter().copied().fold(0.0, f64::max);
                    if worst > DMX_LONGEST_GAP {
                        out.push(format!("DMX went quiet for {worst:.2} s"));
                    }
                }
                "dmx_packets_a_second" => {
                    let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
                    if !values.is_empty() && mean < DMX_SLOWEST {
                        out.push(format!("DMX arrived {mean:.1} times a second, under {DMX_SLOWEST}"));
                    }
                }
                "omt_losses" => {
                    let losses = values.last().copied().unwrap_or(0.0);
                    if losses > 0.0 {
                        out.push(format!("{subject}: the OMT connection was lost {losses:.0} times"));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The report, as Markdown.
    pub fn report(&self, title: &str, seconds: f64, passes: u64) -> String {
        let failures = self.failures();
        let mut r = String::new();
        let _ = writeln!(r, "# {title}\n");
        let _ = writeln!(r, "{}\n", if failures.is_empty() { "**Passed.**" } else { "**Failed.**" });
        for f in &failures {
            let _ = writeln!(r, "- {f}");
        }
        let _ = writeln!(r, "\nRan for {} over {passes} passes of the show, {} steps.\n", clock(seconds), self.steps.len());
        if !self.conditions.is_empty() {
            let _ = writeln!(r, "## Under\n");
            for c in &self.conditions {
                let _ = writeln!(r, "- {c}");
            }
            let _ = writeln!(r);
        }

        let _ = writeln!(r, "## Steps\n\nSeconds from the key press in Lighting to everything expected being on stage, and the median to each link on the way: the DMX on the wire, what Player and Graphics send, and what the Displays show.\n");
        if self.steps.iter().any(|s| s.name.ends_with(", held")) {
            let _ = writeln!(r, "A row that ends \"held\" is the time the show then stayed as it was, watched all the while; it fails if the stage stopped being as expected for more than a few seconds.\n");
        }
        let _ = writeln!(r, "| Step | Runs | Failed | Median | 95th | Slowest | DMX | Sent | Shown |\n|---|---|---|---|---|---|---|---|---|");
        let mut names: Vec<&str> = Vec::new();
        for s in &self.steps {
            if !names.contains(&s.name.as_str()) {
                names.push(&s.name);
            }
        }
        for name in names {
            let runs: Vec<&StepResult> = self.steps.iter().filter(|s| s.name == name).collect();
            let times: Vec<f64> = runs.iter().filter(|s| s.problems.is_empty()).map(|s| s.seconds).collect();
            let failed = runs.len() - times.len();
            let link = |i: usize| {
                let v: Vec<f64> = runs.iter().filter(|s| s.problems.is_empty()).filter_map(|s| s.reached[i]).collect();
                if v.is_empty() { "-".to_string() } else { format!("{:.2}", median(&v)) }
            };
            let _ = writeln!(r, "| {name} | {} | {failed} | {:.2} | {:.2} | {:.2} | {} | {} | {} |", runs.len(), median(&times), percentile(&times, 0.95), times.iter().copied().fold(0.0, f64::max), link(0), link(1), link(2));
        }
        let failed: Vec<&StepResult> = self.steps.iter().filter(|s| !s.problems.is_empty()).collect();
        if !failed.is_empty() {
            let _ = writeln!(r, "\n### What was wrong\n");
            for s in failed.iter().take(20) {
                let _ = writeln!(r, "- Pass {}, {}: {}", s.pass, s.name, s.problems.join("; "));
            }
            if failed.len() > 20 {
                let _ = writeln!(r, "- and {} more, in `steps.csv`", failed.len() - 20);
            }
        }

        if !self.injected.is_empty() {
            let _ = writeln!(r, "\n## Faults\n\nDone to the tools on purpose, part way through the show. Back is seconds from the tool carrying on, or being started again, to the stage being as it was before.\n");
            let _ = writeln!(r, "| Fault | Times | Came back | Median back, s | Slowest back, s |\n|---|---|---|---|---|");
            let mut kinds: Vec<&str> = Vec::new();
            for f in &self.injected {
                if !kinds.contains(&f.what.as_str()) {
                    kinds.push(&f.what);
                }
            }
            for kind in kinds {
                let all: Vec<&Fault> = self.injected.iter().filter(|f| f.what == kind).collect();
                let back: Vec<f64> = all.iter().filter_map(|f| f.recovered).collect();
                let _ = writeln!(r, "| {kind} | {} | {} | {:.1} | {:.1} |", all.len(), back.len(), median(&back), back.iter().copied().fold(0.0, f64::max));
            }
            for f in self.injected.iter().filter(|f| f.recovered.is_none()).take(10) {
                let _ = writeln!(r, "\n- {} into the run, pass {}, {}: {}", clock(f.at), f.pass, f.what, f.problems.join("; "));
            }
        }

        let _ = writeln!(r, "\n## Tools\n\nFirst and last are medians of the first and last thirds of the run after its warm-up; a dash when the run was too short to say.\n");
        let _ = writeln!(r, "| Tool | Memory first, MiB | Memory last | Memory peak | Processor mean, % | Processor peak | Threads first | Threads last | Open files first | Open files last |\n|---|---|---|---|---|---|---|---|---|---|");
        let subjects: Vec<String> = self.series.keys().filter(|(_, m)| *m == "memory_mib").map(|(s, _)| s.clone()).collect();
        let pair = |subject: &str, measure: &'static str| -> (String, String) {
            match self.series.get(&(subject.to_string(), measure)).and_then(|s| drift(s, self.warm)) {
                Some((a, b)) => (format!("{a:.0}"), format!("{b:.0}")),
                None => ("-".into(), "-".into()),
            }
        };
        for s in &subjects {
            let (m0, m1) = pair(s, "memory_mib");
            let (t0, t1) = pair(s, "threads");
            let (f0, f1) = pair(s, "open_files");
            let memory = self.values(s, "memory_mib");
            let cpu = self.values(s, "processor_percent");
            let _ = writeln!(
                r,
                "| {s} | {m0} | {m1} | {:.0} | {:.0} | {:.0} | {t0} | {t1} | {f0} | {f1} |",
                memory.iter().copied().fold(0.0, f64::max),
                (cpu.iter().sum::<f64>() / cpu.len().max(1) as f64).max(0.0),
                cpu.iter().copied().fold(0.0, f64::max)
            );
        }

        if !self.software.is_empty() {
            let _ = writeln!(r, "\nDrawn in software, with no GPU: {}. Each may end {SOFTWARE_DRAWING_STEP:.0} MiB further above where it began than the check otherwise allows, for the one step the software driver's own memory takes; a leak smaller than that is not seen here.", self.software.iter().cloned().collect::<Vec<_>>().join(", "));
        }

        let total = |subject: &str, measure: &str| self.values(subject, measure).iter().sum::<f64>();
        let _ = writeln!(r, "\n## Signals\n\nLate is DMX packets more than 50 ms after the one before, and pictures a sender skipped by its own clock.\n\n| Signal | Mean a second | Slowest sample | Longest gap, s | Late or skipped | Connection lost |\n|---|---|---|---|---|---|");
        let rate = self.values("lighting", "dmx_packets_a_second");
        let gap = self.values("lighting", "dmx_longest_gap_s");
        let _ = writeln!(r, "| DMX from Lighting | {:.1} | {:.1} | {:.2} | {:.0} | |", rate.iter().sum::<f64>() / rate.len().max(1) as f64, rate.iter().copied().fold(f64::INFINITY, f64::min).min(9999.0), gap.iter().copied().fold(0.0, f64::max), total("lighting", "dmx_late_packets"));
        for s in ["player", "player-2", "graphics"] {
            // The second Player is there only with `--screens`.
            if s == "player-2" && !self.series.contains_key(&(s.to_string(), "omt_pictures_a_second")) {
                continue;
            }
            let rate = self.values(s, "omt_pictures_a_second");
            let gap = self.values(s, "omt_longest_gap_s");
            let _ = writeln!(
                r,
                "| OMT pictures from {s} | {:.1} | {:.1} | {:.2} | {:.0} | {:.0} |",
                rate.iter().sum::<f64>() / rate.len().max(1) as f64,
                rate.iter().copied().fold(f64::INFINITY, f64::min).min(9999.0),
                gap.iter().copied().fold(0.0, f64::max),
                total(s, "omt_skipped_pictures"),
                self.values(s, "omt_losses").last().copied().unwrap_or(0.0)
            );
        }
        let _ = writeln!(r, "\nPictures are sent when they change, so a still or an empty graphic arrives slowly without anything being wrong. Every sample is in `metrics.csv`, every step in `steps.csv`.");
        r
    }
}

/// Seconds as `1 h 02 m 03 s`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.round() as u64;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s} s"),
        (0, m, s) => format!("{m} m {s:02} s"),
        (h, m, s) => format!("{h} h {m:02} m {s:02} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> (Record, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("airsplice-system-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        (Record::new(&dir).unwrap(), dir)
    }

    #[test]
    fn a_sleep_is_told_from_a_clock_that_drifts() {
        assert_eq!(sleep(100.4, 100.0, 0.0), None);
        assert_eq!(sleep(700.0, 100.0, 0.0), Some(600.0));
        // The same sleep is counted once.
        assert_eq!(sleep(701.0, 101.0, 600.0), None);
        assert_eq!(sleep(1000.0, 200.0, 600.0), Some(200.0));
    }

    #[test]
    fn memory_that_climbs_fails_and_memory_that_settles_does_not() {
        let (mut r, dir) = record();
        for i in 0..200 {
            let t = i as f64 * 5.0;
            r.sample(t, "player", "memory_mib", 200.0 + i as f64);
            // Climbs while warming up, then holds.
            r.sample(t, "graphics", "memory_mib", 300.0 + (i as f64).min(15.0) * 10.0);
        }
        let f = r.failures();
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].starts_with("player: memory grew"), "{f:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_tool_drawn_in_software_is_allowed_the_drivers_one_step() {
        let (mut r, dir) = record();
        r.software.insert("display-player".into());
        for i in 0..200 {
            let t = i as f64 * 5.0;
            // One step of 40 MiB half way through, as the driver takes.
            let step = if i < 100 { 0.0 } else { 40.0 };
            r.sample(t, "display-player", "memory_mib", 160.0 + step);
            // The same step where there is a GPU is growth.
            r.sample(t, "display-graphics", "memory_mib", 160.0 + step);
            // And more than the step is growth even in software.
            r.sample(t, "player", "memory_mib", 160.0 + i as f64);
        }
        r.software.insert("player".into());
        let f = r.failures();
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(f[0].starts_with("display-graphics: memory grew") && f[1].starts_with("player: memory grew"), "{f:?}");
        assert!(r.report("t", 1000.0, 1).contains("Drawn in software, with no GPU: display-player, player."));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_short_run_is_not_judged_for_growth() {
        let (mut r, dir) = record();
        for i in 0..10 {
            r.sample(i as f64 * 5.0, "player", "memory_mib", 100.0 * (i + 1) as f64);
        }
        assert!(r.failures().is_empty());
        assert!(r.report("t", 50.0, 1).contains("| player | - | - | 1000 |"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn quiet_dmx_lost_connections_and_failed_steps_fail() {
        let (mut r, dir) = record();
        r.sample(5.0, "lighting", "dmx_packets_a_second", 40.0);
        r.sample(5.0, "lighting", "dmx_longest_gap_s", 2.5);
        r.sample(5.0, "graphics", "omt_losses", 1.0);
        r.step(StepResult { pass: 1, name: "GO 1".into(), seconds: 6.0, reached: [None; 3], problems: vec!["DMX 101 is 0, not 255".into()] });
        r.step(StepResult { pass: 1, name: "GO 2".into(), seconds: 0.4, reached: [Some(0.1), Some(0.3), Some(0.4)], problems: vec![] });
        r.injected.push(Fault { at: 30.0, pass: 1, what: "killed and restarted player".into(), recovered: None, problems: vec!["Player sends no picture".into()] });
        r.injected.push(Fault { at: 60.0, pass: 2, what: "killed and restarted player".into(), recovered: Some(4.2), problems: vec![] });
        let f = r.failures().join("\n");
        assert!(f.contains("1 of 2 steps") && f.contains("DMX went quiet for 2.50 s") && f.contains("graphics: the OMT connection was lost 1 times"), "{f}");
        assert!(f.contains("the stage did not come back after 1 of 2 faults"), "{f}");
        let report = r.report("t", 10.0, 1);
        assert!(report.contains("**Failed.**") && report.contains("Pass 1, GO 1: DMX 101 is 0, not 255"));
        assert!(report.contains("| GO 2 | 1 | 0 | 0.40 | 0.40 | 0.40 | 0.10 | 0.30 | 0.40 |"), "{report}");
        assert!(report.contains("| killed and restarted player | 2 | 1 | 4.2 | 4.2 |") && report.contains("pass 1, killed and restarted player: Player sends no picture"), "{report}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn times_read_as_a_clock() {
        assert_eq!((clock(42.0), clock(125.0), clock(3723.0)), ("42 s".into(), "2 m 05 s".into(), "1 h 02 m 03 s".into()));
    }
}
