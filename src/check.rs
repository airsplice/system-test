//! `check`: everything that can be asked of a computer in one command.
//! Each tool's own lints and tests, then the tools together where the rig
//! runs, with one page saying how it went and on what. It is how a Mac, a
//! Windows PC or a Raspberry Pi is covered by hand today, and the one
//! step a hosted runner would be given later.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};

/// The repositories checked, as they sit beside this one, and the words
/// `cargo test` is given after its own for each.
const REPOS: [(&str, &[&str]); 5] = [("player", &["--workspace"]), ("lighting", &["--workspace"]), ("graphics", &[]), ("display", &[]), ("system-test", &[])];

pub const USAGE: &str = "\
usage: system-test check [options]

Lints and tests each tool, then runs the tools together, and writes
check.md: what passed, what did not, and the computer it was.

options:
  --only <repo>    player, lighting, graphics, display or system-test;
                   may be given more than once (default: all five)
  --level <name>   the level to run the tools together at: smoke (the
                   default), short, long, day, festival, or none
  --light          pass --light to the level, for a computer with no GPU
  --no-lints       leave clippy out
  --out <folder>   where to keep it (default: runs/check-<system>-<arch>)
";

struct Options {
    only: Vec<String>,
    level: String,
    light: bool,
    lints: bool,
    out: Option<PathBuf>,
}

fn options(args: &[String]) -> Result<Options> {
    let mut o = Options { only: Vec::new(), level: "smoke".into(), light: false, lints: true, out: None };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().with_context(|| format!("{a} needs a value\n\n{USAGE}"));
        match a.as_str() {
            "--only" => {
                let repo = value()?;
                if !REPOS.iter().any(|(r, _)| *r == repo) {
                    bail!("no repository called {repo}\n\n{USAGE}");
                }
                o.only.push(repo);
            }
            "--level" => o.level = value()?,
            "--light" => o.light = true,
            "--no-lints" => o.lints = false,
            "--out" => o.out = Some(PathBuf::from(value()?)),
            _ => bail!("check does not know {a}\n\n{USAGE}"),
        }
    }
    Ok(o)
}

/// What `cargo test` said, from all it printed.
#[derive(Debug, Default, PartialEq)]
pub struct Tests {
    pub passed: u32,
    pub failed: u32,
    pub ignored: u32,
    /// The tests that failed, by name.
    pub names: Vec<String>,
}

/// Read `cargo test`'s output: its `test result:` lines added up, and the
/// name of each test that failed.
pub fn tests(output: &str) -> Tests {
    let mut t = Tests::default();
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("test result:") {
            let count = |word: &str| rest.split(';').find_map(|part| part.trim().trim_start_matches("ok.").trim_start_matches("FAILED.").trim().strip_suffix(word).and_then(|n| n.trim().parse::<u32>().ok())).unwrap_or(0);
            t.passed += count(" passed");
            t.failed += count(" failed");
            t.ignored += count(" ignored");
        } else if let Some(name) = line.strip_prefix("test ").and_then(|l| l.strip_suffix(" ... FAILED")) {
            t.names.push(name.to_string());
        }
    }
    t.names.sort();
    t.names.dedup();
    t
}

/// Run a command with what it prints kept in `log`; whether it succeeded,
/// and what it printed.
fn logged(command: &mut Command, log: &Path) -> Result<(bool, String)> {
    let out = command.stdin(Stdio::null()).output().with_context(|| format!("running {:?}", command.get_program()))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    std::fs::write(log, &text)?;
    Ok((out.status.success(), text))
}

/// One line a command printed, or nothing.
fn said(program: &str, args: &[&str], dir: &Path) -> String {
    Command::new(program).args(args).current_dir(dir).stderr(Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

/// The folder holding this repository and the tools' repositories.
fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf).unwrap_or_default()
}

/// The last `n` lines of `text` that say anything.
fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Whether the tools can be run together here.
const RIG: bool = cfg!(any(target_os = "linux", target_os = "macos", target_os = "windows"));

fn minutes(since: Instant) -> String {
    let s = since.elapsed().as_secs();
    format!("{} m {:02} s", s / 60, s % 60)
}

pub fn main(args: &[String]) -> Result<bool> {
    let o = options(args)?;
    let dir = o.out.clone().unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("runs").join(format!("check-{}-{}", std::env::consts::OS, std::env::consts::ARCH)));
    std::fs::create_dir_all(&dir)?;
    let started = Instant::now();
    let mut all = true;
    let mut page = String::new();
    writeln!(page, "# Check\n")?;
    let mut rows = String::new();
    let mut notes = String::new();
    let mut commits = String::new();
    for (repo, more) in REPOS {
        if !o.only.is_empty() && !o.only.iter().any(|r| r == repo) {
            continue;
        }
        let at = workspace().join(repo);
        if !at.join("Cargo.toml").is_file() {
            all = false;
            writeln!(rows, "| {repo} | not checked out beside this repository | | |")?;
            continue;
        }
        let changed = said("git", &["status", "--short"], &at).lines().count();
        writeln!(commits, "| {repo} | {} | {} | {} |", said("git", &["rev-parse", "--abbrev-ref", "HEAD"], &at), said("git", &["rev-parse", "--short", "HEAD"], &at), if changed == 0 { "clean".to_string() } else { format!("{changed} files changed") })?;
        let lints = if o.lints {
            eprintln!("{repo}: clippy");
            let began = Instant::now();
            let log = dir.join(format!("{repo}-clippy.log"));
            let (ok, text) = logged(Command::new("cargo").args(["clippy", "--locked", "--all-targets"]).args(more).args(["--", "-D", "warnings"]).current_dir(&at), &log)?;
            if !ok {
                all = false;
                let found = text.lines().filter(|l| l.starts_with("error")).count();
                writeln!(notes, "- {repo}: clippy found {found} errors; see `{}`", log.display())?;
            }
            format!("{} in {}", if ok { "clean" } else { "**failed**" }, minutes(began))
        } else {
            "left out".to_string()
        };
        eprintln!("{repo}: tests");
        let began = Instant::now();
        let log = dir.join(format!("{repo}-test.log"));
        let (ok, text) = logged(Command::new("cargo").args(["test", "--locked", "--no-fail-fast"]).args(more).current_dir(&at), &log)?;
        let t = tests(&text);
        let tested = if !ok && t.failed == 0 {
            all = false;
            writeln!(notes, "- {repo}: the tests did not build or did not finish; see `{}`", log.display())?;
            "**did not build**".to_string()
        } else {
            if !ok {
                all = false;
                for name in &t.names {
                    writeln!(notes, "- {repo}: `{name}` failed")?;
                }
                writeln!(notes, "- {repo}: the failures are in `{}`", log.display())?;
            }
            format!("{} passed, {}{} ignored", t.passed, if t.failed > 0 { format!("**{} failed**, ", t.failed) } else { String::new() }, t.ignored)
        };
        writeln!(rows, "| {repo} | {lints} | {tested} | {} |", minutes(began))?;
    }
    // The tools together.
    let together = if o.level == "none" {
        "Left out (`--level none`).".to_string()
    } else if !o.only.is_empty() {
        "Left out: only some of the repositories were asked for.".to_string()
    } else if !RIG {
        format!("Not run: the rig that runs the tools together works on Linux, macOS and Windows only for now, and this is {}.", std::env::consts::OS)
    } else {
        let me = std::env::current_exe().context("finding this program")?;
        eprintln!("the tools together: building them");
        let (built, _) = logged(Command::new(&me).arg("build"), &dir.join("build.log"))?;
        if !built {
            all = false;
            format!("**The tools did not build** for release; see `{}`.", dir.join("build.log").display())
        } else {
            eprintln!("the tools together: level {}", o.level);
            let began = Instant::now();
            let level = dir.join("level");
            let mut command = Command::new(&me);
            command.args(["level", &o.level, "--out"]).arg(&level);
            if o.light {
                command.arg("--light");
            }
            let (ok, text) = logged(&mut command, &dir.join("level.log"))?;
            all &= ok;
            let summary = std::fs::read_to_string(level.join("summary.md")).unwrap_or_else(|_| text.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
            // What a part that could not start said of why is only in
            // what the level printed.
            let why = if ok { String::new() } else { format!("\n\nThe last of what it printed (all of it is in `{}`):\n\n```\n{}\n```", dir.join("level.log").display(), last_lines(&text, 15)) };
            format!("Level `{}`{}: {} in {}. Its folder is `{}`.\n\n{}{why}", o.level, if o.light { " (light)" } else { "" }, if ok { "passed" } else { "**failed**" }, minutes(began), level.display(), summary.trim())
        }
    };
    writeln!(page, "{}\n", if all { "**Passed.**" } else { "**Failed.**" })?;
    writeln!(page, "On {} ({}), with {}, in {}.\n", std::env::consts::OS, std::env::consts::ARCH, said("rustc", &["--version"], &workspace().join("system-test")), minutes(started))?;
    writeln!(page, "## Each tool\n\n| Repository | Lints | Tests | Tests took |\n|---|---|---|---|\n{rows}")?;
    if !notes.is_empty() {
        writeln!(page, "{notes}")?;
    }
    writeln!(page, "## The tools together\n\n{together}\n")?;
    writeln!(page, "## What was checked\n\n| Repository | Branch | Commit | Working copy |\n|---|---|---|---|\n{commits}")?;
    let path = dir.join("check.md");
    std::fs::write(&path, &page)?;
    println!("{page}");
    eprintln!("the check is in {}", path.display());
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargos_results_are_added_up_and_failures_named() {
        let out = "\
running 3 tests
test a::one ... ok
test a::two ... FAILED
test b::three ... ignored
test result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.30s

     Running tests/it.rs
test it ... ok
test result: ok. 14 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s
";
        assert_eq!(tests(out), Tests { passed: 15, failed: 1, ignored: 1, names: vec!["a::two".into()] });
        assert_eq!(tests("error: could not compile"), Tests::default());
    }

    #[test]
    fn the_last_lines_leave_out_empty_ones() {
        assert_eq!(last_lines("a\n\nb\nc\n\n", 2), "b\nc");
        assert_eq!(last_lines("a", 5), "a");
    }

    #[test]
    fn options_are_read_and_wrong_ones_refused() {
        let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let o = options(&words("--only player --only display --level none --light --no-lints")).unwrap();
        assert_eq!((o.only, o.level.as_str(), o.light, o.lints), (vec!["player".to_string(), "display".to_string()], "none", true, false));
        assert!(options(&words("--only nothing")).is_err());
        assert!(options(&words("--fast")).is_err());
    }
}
