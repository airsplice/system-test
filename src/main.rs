//! Runs the four Airsplice tools together, with one show open in all of
//! them, presses GO and BACK in Lighting, and checks what reaches the
//! stage: the DMX on the wire, what Player and Graphics send over OMT, and
//! what Display then shows. `soak` keeps doing it for hours and watches
//! what the tools use. `stress` does it with a heavy show, under a flood
//! of stray packets and a crowd of receivers, while freezing, killing and
//! restarting the tools. `day` runs a whole show day, eleven hours of it
//! by default, with the long holds between cues that a day has.
//! `festival` runs a festival day: a big rig of real fixtures, act after
//! act of fast cue stacks, and long films in every codec. `level`
//! runs several of these in a row, from a smoke test to the full day.

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod artnet;
mod check;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod day;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod heavy;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod festival;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod omt;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod picture;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod pressure;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod procs;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod report;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod remote;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod rig;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod screen;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod show;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod stage;
// Also built for tests anywhere, for the parts that need no Windows.
#[cfg(any(target_os = "windows", test))]
mod win;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn main() {
    // Each tool's lints and tests can be asked of any computer; running
    // the tools together cannot yet.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("check") {
        eprintln!("Only `check` runs here for now: the rig that runs the tools together works on Linux, macOS and Windows.\n\n{}", check::USAGE);
        std::process::exit(2);
    }
    std::process::exit(match check::main(&args[1..]) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("error: {e:#}");
            2
        }
    });
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() {
    std::process::exit(match app::main() {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            eprintln!("error: {e:#}");
            2
        }
    });
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod app {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::{Context as _, Result, bail};

    use crate::artnet::Dmx;
    use crate::day;
    use crate::festival;
    use crate::heavy;
    use crate::omt::Watch;
    use crate::pressure::{Plan, Pressure};
    use crate::procs;
    use crate::report::{Fault, Record, StepResult, clock};
    use crate::rig::{self, Rig};
    use crate::show::{Expect, Press, Show};
    use crate::stage::Stage;
    use crate::screen::Screen;

    const USAGE: &str = "\
usage: system-test <command> [options]

commands:
  build            build the four tools from the checkouts beside this one
  run              run the show a few times and check every step
  soak             run the show over and over, and watch what the tools use
  stress           a heavy show, under pressure, with the tools frozen,
                   killed and restarted along the way
  day              a whole show day: eleven hours of sessions, with the
                   time between cues that a day has, watched throughout
  festival         a festival day: act after act of ten songs, on a rig
                   of moving lights, LED pars and pixel tubes, with a
                   long film in a different codec for each act
  check            each tool's lints and tests, then the tools together,
                   and one page saying how it went on this computer
  remote <host> <command>
                   build here, then run one of run, soak, stress, day,
                   festival or level on another computer of the same
                   kind over SSH, and bring its run back (remote alone
                   says more)
  allow-keys       on a Mac, ask for leave to press Save in the tools
  level <name>     several of the above in a row:
                     smoke  about 2 minutes: the show, twice
                     short  about 25 minutes: the show, the heavy show
                            with every fault, and the day at 120 times
                            its speed
                     long   about 2 hours: half an hour each of stress and
                            soak, and the day at 20 times its speed
                     day    about 11.5 hours: the show, then the day as
                            long as it is
                     festival  about 12 hours: the show, then the
                            festival as long as it is

options for run, soak, stress and day:
  --passes <n>     times through the show (run: 2, day: 1)
  --for <time>     how long to keep going: 90s, 30m, 8h, 2d (soak: 1h,
                   stress: 30m)
  --sample <time>  how often the tools are measured (5s)
  --show <file>    the show to run (show/show.airsplice; stress and day
                   make their own)
  --binaries <dir> where the tools' binaries are (target/apps/release)
  --out <dir>      where to keep the run (runs/<date and time>)
  --keys           press GO and BACK on Lighting's keyboard, as an operator
                   would, not over OSC as show software would

options for stress (each also works with soak, where it is off unless given):
  --universes <n>  universes of dimmers in the heavy show (4)
  --size <WxH>     the size of every picture in the heavy show (1920x1080)
  --flood <n>      stray packets a second to each of Player's OSC,
                   Graphics' OSC and Art-Net (600); 0 for none
  --viewers <n>    extra OMT receivers on each of Player and Graphics,
                   coming and going (3); 0 for none
  --faults <n>     freeze, or kill and restart, a tool every n passes (2);
                   0 for none
  --freeze <time>  how long a frozen tool is held (3s)
  --seed <n>       what the strays and the comings and goings are drawn
                   from, to repeat a run (1)

options for day and festival (they take those of stress too, all off
unless given, with 2 universes for day and 16 for festival; their
--faults <n> is n faults spread through the day):
  --hours <n>      how long the show is (11)
  --speed <n>      run its holds this many times faster (1). Fades and
                   films keep their own time, about a quarter of an hour
                   in all, so 11 hours at 60 take about 25 minutes
  --film <time>    festival: how long each film is (as long as a set
                   lasts at this speed, an hour at most). Films are made
                   with ffmpeg the first time and kept in target/media
  --codecs <list>  festival: the only codecs to make films in, as
                   h264,hevc (of h264, av1, vp8, hevc, vp9; without it,
                   those the computer plays: all on a Mac, hevc on a
                   Raspberry Pi besides the first three). No 4K film then
  --sacn           festival: the lights over sACN (multicast), not Art-Net
  --screens        festival: a bigger rig, with more than one screen feed: a
                   second Player (OSC 8001, DMX address 11, patched as
                   channel 51) playing another film in each set, a Display
                   for it, and a second Display for the first Player. Eight
                   tools in all, with the new ones in the faults too

options for level:
  --light          a lighter load for the stress and day parts (1 universe,
                   1280x720), for a computer with no GPU
  --keep-going     run every part even after one has failed
  --binaries, --out and --keys, as above
";

    static STOP: AtomicBool = AtomicBool::new(false);

    #[cfg(unix)]
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    /// `90s`, `30m`, `8h`, `2d`, or seconds.
    pub fn duration(text: &str) -> Result<Duration> {
        let (number, unit) = match text.char_indices().last() {
            Some((i, c)) if c.is_ascii_alphabetic() => (&text[..i], c),
            _ => (text, 's'),
        };
        let n: f64 = number.parse().ok().filter(|n: &f64| *n >= 0.0 && n.is_finite()).with_context(|| format!("not a time like 90s, 30m or 8h: {text}"))?;
        let seconds = match unit {
            's' => 1.0,
            'm' => 60.0,
            'h' => 3600.0,
            'd' => 86400.0,
            _ => bail!("not a time like 90s, 30m or 8h: {text}"),
        };
        Ok(Duration::from_secs_f64(n * seconds))
    }

    /// `1920x1080`.
    fn size(text: &str) -> Result<(u32, u32)> {
        let parsed = text.split_once(['x', 'X']).and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
        parsed.filter(|(w, h)| (320..=7680).contains(w) && (180..=4320).contains(h)).with_context(|| format!("not a size like 1920x1080: {text}"))
    }

    /// The date and time, UTC, as `20261219-134500`.
    fn stamp() -> String {
        let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let (days, rest) = (s / 86400, s % 86400);
        // Days since 1970 to a date (Howard Hinnant's civil_from_days).
        let z = days as i64 + 719468;
        let era = z.div_euclid(146097);
        let doe = z.rem_euclid(146097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
        let y = yoe + era * 400 + i64::from(m <= 2);
        format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", rest / 3600, rest / 60 % 60, rest % 60)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mode {
        Run,
        Soak,
        Stress,
        Day,
        Festival,
    }

    impl Mode {
        /// One long pass of a show with a day's holds in it.
        fn is_day(self) -> bool {
            matches!(self, Mode::Day | Mode::Festival)
        }
    }

    struct Options {
        mode: Mode,
        passes: Option<u64>,
        length: Option<Duration>,
        sample: Duration,
        show: Option<PathBuf>,
        binaries: PathBuf,
        out: Option<PathBuf>,
        universes: u16,
        size: (u32, u32),
        flood: u32,
        viewers: u32,
        faults: u64,
        freeze: Duration,
        seed: u64,
        keys: bool,
        hours: f64,
        speed: f64,
        /// Seconds of each festival film; none for as long as a set.
        film: Option<Duration>,
        /// The festival's lights over sACN.
        sacn: bool,
        /// The festival with a second Player and two more Displays.
        screens: bool,
        /// The only codecs the festival's films are made in; 0 for all.
        codecs: u8,
    }

    fn options(mode: Mode, args: &[String]) -> Result<Options> {
        let stress = mode == Mode::Stress;
        let mut o = Options {
            mode,
            passes: None,
            length: None,
            sample: Duration::from_secs(5),
            show: None,
            binaries: rig::default_binaries(),
            out: None,
            universes: match mode {
                Mode::Day => 2,
                Mode::Festival => 16,
                _ => 4,
            },
            size: (1920, 1080),
            flood: if stress { 600 } else { 0 },
            viewers: if stress { 3 } else { 0 },
            faults: if stress { 2 } else { 0 },
            freeze: Duration::from_secs(3),
            seed: 1,
            keys: false,
            hours: 11.0,
            speed: 1.0,
            film: None,
            sacn: false,
            screens: false,
            codecs: 0,
        };
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            if flag == "--keys" {
                o.keys = true;
                continue;
            }
            if flag == "--sacn" {
                if mode != Mode::Festival {
                    bail!("--sacn is for festival\n\n{USAGE}");
                }
                o.sacn = true;
                continue;
            }
            if flag == "--screens" {
                if mode != Mode::Festival {
                    bail!("--screens is for festival\n\n{USAGE}");
                }
                o.screens = true;
                continue;
            }
            let mut value = || it.next().with_context(|| format!("{flag} needs a value"));
            let pressure = matches!(flag.as_str(), "--universes" | "--size" | "--flood" | "--viewers" | "--faults" | "--freeze" | "--seed");
            if pressure && mode == Mode::Run {
                bail!("{flag} is for soak, stress and day\n\n{USAGE}");
            }
            if matches!(flag.as_str(), "--hours" | "--speed") && !mode.is_day() {
                bail!("{flag} is for day and festival\n\n{USAGE}");
            }
            if matches!(flag.as_str(), "--film" | "--codecs") && mode != Mode::Festival {
                bail!("{flag} is for festival\n\n{USAGE}");
            }
            match flag.as_str() {
                "--passes" => o.passes = Some(value()?.parse().context("--passes takes a whole number")?),
                "--for" => o.length = Some(duration(value()?)?),
                "--sample" => o.sample = duration(value()?)?.max(Duration::from_millis(500)),
                "--show" => o.show = Some(value()?.into()),
                "--binaries" => o.binaries = value()?.into(),
                "--out" => o.out = Some(value()?.into()),
                "--universes" => o.universes = value()?.parse().ok().filter(|n| (1..=64).contains(n)).context("--universes takes 1 to 64")?,
                "--size" => o.size = size(value()?)?,
                "--flood" => o.flood = value()?.parse().context("--flood takes a whole number")?,
                "--viewers" => o.viewers = value()?.parse().ok().filter(|n| *n <= 32).context("--viewers takes 0 to 32")?,
                "--faults" => o.faults = value()?.parse().context("--faults takes a whole number")?,
                "--freeze" => o.freeze = duration(value()?)?,
                "--seed" => o.seed = value()?.parse().context("--seed takes a whole number")?,
                "--hours" => o.hours = value()?.parse().ok().filter(|h| (0.25..=48.0).contains(h)).context("--hours takes 0.25 to 48")?,
                "--film" => o.film = Some(duration(value()?)?.clamp(Duration::from_secs(10), Duration::from_secs(4 * 3600))),
                "--codecs" => o.codecs = festival::codecs(value()?)?,
                "--speed" => o.speed = value()?.parse().ok().filter(|s| (1.0..=10000.0).contains(s)).context("--speed takes 1 to 10000")?,
                other => bail!("unknown option {other}\n\n{USAGE}"),
            }
        }
        if o.passes.is_none() && o.length.is_none() {
            match mode {
                Mode::Run => o.passes = Some(2),
                Mode::Soak => o.length = Some(Duration::from_secs(3600)),
                Mode::Stress => o.length = Some(Duration::from_secs(1800)),
                Mode::Day | Mode::Festival => o.passes = Some(1),
            }
        }
        Ok(o)
    }

    pub fn main() -> Result<bool> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            Some("build") => rig::build().map(|()| true),
            Some("run") => run(&options(Mode::Run, &args[1..])?),
            Some("soak") => run(&options(Mode::Soak, &args[1..])?),
            Some("stress") => run(&options(Mode::Stress, &args[1..])?),
            Some("day") => run(&options(Mode::Day, &args[1..])?),
            Some("festival") => run(&options(Mode::Festival, &args[1..])?),
            Some("level") => level(&args[1..]),
            Some("check") => crate::check::main(&args[1..]),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Some("remote") => crate::remote::main(&args[1..], &stamp()),
            #[cfg(target_os = "windows")]
            Some("remote") => bail!("`remote` is not available on Windows: it runs ssh and rsync and copies the tools to a computer of the same kind. Run the test on this computer, or `remote` from Linux or a Mac"),
            Some("allow-keys") => allow_keys(),
            _ => {
                eprint!("{USAGE}");
                Ok(false)
            }
        }
    }

    /// Ask for what Save in the tools needs on a Mac, and say what to do.
    fn allow_keys() -> Result<bool> {
        #[cfg(target_os = "macos")]
        {
            if crate::mac::ask_to_press_keys() {
                println!("This terminal may already press keys in other apps: the tools will be asked to save.");
                return Ok(true);
            }
            println!(
                "macOS should now be asking, and System Settings should be open at Privacy & Security > Accessibility.\nSwitch on the app this terminal runs in (Terminal, iTerm, or the editor whose terminal this is); if it is not in the list, add it with the + under the list.\nThen quit that app and open it again, and run the test: a permission only reaches an app started after it was given.\nIf the list cannot be changed, the Mac is managed and its administrator has to allow it."
            );
            Ok(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            println!("Nothing to allow here: only macOS asks.");
            Ok(true)
        }
    }

    /// A level's parts: a name for each, and the command it runs.
    fn parts(level: &str, light: bool) -> Option<Vec<(&'static str, Vec<&'static str>)>> {
        let lighter: &[&str] = if light { &["--universes", "1", "--size", "1280x720"] } else { &[] };
        let crowd: &[&str] = if light { &["--viewers", "1", "--flood", "300"] } else { &[] };
        let stress = |rest: &[&'static str]| [&["stress"][..], rest, lighter, crowd].concat();
        let day = |rest: &[&'static str]| [&["day"][..], rest, lighter].concat();
        Some(match level {
            "smoke" => vec![("show", vec!["run", "--passes", "2"])],
            "short" => vec![("show", vec!["run", "--passes", "6"]), ("stress", stress(&["--passes", "10", "--faults", "1"])), ("day", day(&["--speed", "120", "--faults", "3"]))],
            "long" => vec![("stress", stress(&["--for", "30m"])), ("soak", vec!["soak", "--for", "30m"]), ("day", day(&["--speed", "20", "--faults", "5", "--viewers", "1"]))],
            "day" => vec![("show", vec!["run", "--passes", "2"]), ("day", day(&["--faults", "5", "--viewers", "1"]))],
            "festival" => vec![("show", vec!["run", "--passes", "2"]), ("festival", [&["festival", "--faults", "8", "--viewers", "2", "--flood", "100"][..], if light { &["--universes", "4", "--size", "1280x720"] } else { &[] }].concat())],
            _ => return None,
        })
    }

    /// Run a level: each of its parts as a run of its own, one after
    /// another, each kept in a folder of its own, and a summary of them.
    fn level(args: &[String]) -> Result<bool> {
        let Some(name) = args.first() else { bail!("level needs a name: smoke, short, long, day or festival\n\n{USAGE}") };
        let (mut light, mut keep_going, mut out, mut passed_on) = (false, false, None, Vec::new());
        let mut it = args[1..].iter();
        while let Some(flag) = it.next() {
            match flag.as_str() {
                "--light" => light = true,
                "--keep-going" => keep_going = true,
                "--keys" => passed_on.push(flag.clone()),
                "--out" => out = Some(PathBuf::from(it.next().context("--out needs a value")?)),
                "--binaries" => passed_on.extend([flag.clone(), it.next().context("--binaries needs a value")?.clone()]),
                other => bail!("unknown option for level: {other}\n\n{USAGE}"),
            }
        }
        let parts = parts(name, light).with_context(|| format!("no level called {name}: there are smoke, short, long, day and festival"))?;
        let dir = out.unwrap_or_else(|| rig::home().join("runs").join(format!("{}-{name}", stamp())));
        std::fs::create_dir_all(&dir)?;
        // SAFETY: the handler only stores to an atomic. The part running
        // hears the same signal, stops and writes its report; this then
        // stops after it.
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGINT, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
        // Ctrl+C reaches every program in the console on Windows too.
        #[cfg(target_os = "windows")]
        crate::win::stop_on_ctrl_c(&STOP);
        let mut summary = format!("# Airsplice system test, level {name}\n\n| Part | Command | Result | Took | Report |\n|---|---|---|---|---|\n");
        let (mut all, mut why) = (true, String::new());
        for (i, (part, command)) in parts.iter().enumerate() {
            let folder = format!("{}-{part}", i + 1);
            let written = command.join(" ");
            if STOP.load(Ordering::Relaxed) || !(all || keep_going) {
                summary += &format!("| {part} | `{written}` | not run | | |\n");
                continue;
            }
            eprintln!("\nlevel {name}, part {} of {}: {written}", i + 1, parts.len());
            let began = Instant::now();
            let status = std::process::Command::new(std::env::current_exe()?).args(command).args(&passed_on).arg("--out").arg(dir.join(&folder)).stdout(std::process::Stdio::null()).status()?;
            let result = match status.code() {
                Some(0) => "passed",
                Some(1) => "failed",
                _ => "did not run",
            };
            all &= status.success();
            summary += &format!("| {part} | `{written}` | {result} | {} | `{folder}/report.md` |\n", clock(began.elapsed().as_secs_f64()));
            // Say why here, so nobody has to open the part's report to
            // learn what to look at.
            if !status.success() {
                let found = reasons(&std::fs::read_to_string(dir.join(&folder).join("report.md")).unwrap_or_default());
                let found = if found.is_empty() { vec!["- it wrote no reasons: see what it printed above".to_string()] } else { found };
                why += &format!("\nWhy {part} {result}:\n\n{}\n", found.join("\n"));
            }
        }
        summary += &why;
        let summary = summary.replacen("\n\n|", &format!("\n\n{}\n\n|", if all { "**Passed.**" } else { "**Failed.**" }), 1);
        std::fs::write(dir.join("summary.md"), &summary)?;
        println!("{summary}");
        eprintln!("the level is in {}", dir.display());
        Ok(all)
    }

    /// The reasons a report gives for having failed: the list under its
    /// verdict.
    fn reasons(report: &str) -> Vec<String> {
        report.lines().skip_while(|l| !l.starts_with("**Failed.**")).skip(1).skip_while(|l| l.is_empty()).take_while(|l| l.starts_with("- ")).map(str::to_string).collect()
    }

    /// Measure the tools and the signals, `t` seconds into the run. False
    /// when a tool has gone.
    fn measure(t: f64, rig: &mut Rig, stage: &Stage, record: &mut Record, cpu: &mut HashMap<&'static str, (Instant, f64, u32)>) -> bool {
        let mut all_there = true;
        record.awake(t);
        for tool in &mut rig.tools {
            if let Some(how) = tool.exited() {
                record.faults.push(format!("{} exited {} into the run ({how}); see {}", tool.name, clock(t), tool.log.display()));
                all_there = false;
                continue;
            }
            let Some(u) = procs::usage(tool.pid()) else { continue };
            let now = Instant::now();
            // Not across a restart: the new process starts from nothing.
            if let Some((then, before, starts)) = cpu.insert(tool.name, (now, u.cpu_seconds, tool.starts))
                && starts == tool.starts
            {
                record.sample(t, tool.name, "processor_percent", 100.0 * (u.cpu_seconds - before) / (now - then).as_secs_f64().max(1e-3));
            }
            if !record.software.contains(tool.name) && procs::draws_in_software(tool.pid()) {
                record.software.insert(tool.name.to_string());
            }
            record.sample(t, tool.name, "memory_mib", u.memory);
            record.sample(t, tool.name, "threads", u.threads as f64);
            record.sample(t, tool.name, "open_files", u.open_files as f64);
        }
        let c = stage.dmx.take_cadence();
        record.sample(t, "lighting", "dmx_packets_a_second", c.rate);
        record.sample(t, "lighting", "dmx_longest_gap_s", c.longest_gap.as_secs_f64());
        record.sample(t, "lighting", "dmx_late_packets", c.late as f64);
        for (name, watch) in stage.watches() {
            let f = watch.take_flow();
            record.sample(t, name, "omt_pictures_a_second", f.pictures_a_second);
            record.sample(t, name, "omt_longest_gap_s", f.longest_gap.as_secs_f64());
            record.sample(t, name, "omt_skipped_pictures", f.skipped as f64);
            record.sample(t, name, "omt_losses", f.losses as f64);
            if watch.hears_sound() {
                record.sample(t, name, "omt_sound_loudness", watch.loudness().unwrap_or(0.0) as f64);
            }
        }
        all_there
    }

    /// Press Save in every tool at once, and wait for the show file to
    /// be whole with every tool's save in it.
    fn save_step(stage: &Stage, show: &Show) -> Result<crate::stage::Outcome> {
        let before = std::fs::metadata(&show.path).and_then(|m| m.modified()).ok();
        let pressed = Instant::now();
        stage.save_everywhere()?;
        // Until the slowest of them has written, and a moment more for
        // any still writing.
        let mut problems;
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let written = std::fs::metadata(&show.path).and_then(|m| m.modified()).ok() != before;
            problems = if written { file_problems(&show.path, show, stage.display_player.is_some()) } else { vec!["no tool wrote the show".into()] };
            if problems.is_empty() || pressed.elapsed() >= Duration::from_secs(10) {
                break;
            }
        }
        if problems.is_empty() {
            std::thread::sleep(Duration::from_millis(500));
            problems = file_problems(&show.path, show, stage.display_player.is_some());
        }
        Ok(crate::stage::Outcome { seconds: pressed.elapsed().as_secs_f64(), reached: [None; 3], problems })
    }

    /// `n` of `from`, evenly spread.
    fn spread(n: u64, from: &[usize]) -> Vec<usize> {
        let n = (n as usize).min(from.len());
        (0..n).map(|k| from[(2 * k + 1) * from.len() / (2 * n)]).collect()
    }

    /// Wait for `ready` to hold, or say what was being waited for.
    fn wait(what: &str, patience: Duration, mut ready: impl FnMut() -> bool) -> Result<()> {
        let until = Instant::now() + patience;
        while !ready() {
            if Instant::now() >= until || STOP.load(Ordering::Relaxed) {
                bail!("{what} after {} s", patience.as_secs());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    }

    /// Lines of a tool's log that say it panicked.
    fn panics(log: &Path) -> Vec<String> {
        std::fs::read_to_string(log).unwrap_or_default().lines().filter(|l| l.contains("panicked at")).map(str::to_string).collect()
    }

    /// Copy a show's folder (the show, its media, its data) so the tools
    /// can save to it without touching the original.
    fn copy_folder(from: &Path, to: &Path) -> Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_folder(&entry.path(), &target)?;
            } else {
                std::fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }

    /// What is wrong with the show file after every tool saved to it;
    /// empty when it is whole.
    fn file_problems(path: &Path, before: &Show, displays: bool) -> Vec<String> {
        let after = match Show::load(path) {
            Ok(s) => s,
            Err(e) => return vec![format!("the show no longer opens: {e:#}")],
        };
        let mut out = Vec::new();
        // Display writes the monitors it is showing on: the one part of
        // the file that says a tool's save went in.
        if displays && after.section("display")["monitors"].as_array().is_none_or(Vec::is_empty) {
            out.push("Display's save did not go in: the show names no monitors".into());
        }
        if after.steps.len() != before.steps.len() {
            out.push(format!("the test section has {} steps, not {}", after.steps.len(), before.steps.len()));
        }
        if after.clips != before.clips {
            out.push("the playlist changed".into());
        }
        let count = |s: &Show, section: &str, key: &str| s.section(section)[key].as_array().map_or(0, Vec::len);
        for (section, key) in [("lighting", "cues"), ("lighting", "patch"), ("graphics", "templates"), ("graphics", "rundown")] {
            let (a, b) = (count(&after, section, key), count(before, section, key));
            if a != b {
                out.push(format!("{section} has {a} {key}, not {b}"));
            }
        }
        out
    }

    /// The faults, in the order they are done.
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Freeze,
        Restart,
    }

    /// The faults, in the order they are done: with `screens`, longer, with
    /// the second Player and the new Displays among the first of them.
    fn faults(screens: bool) -> &'static [(Kind, &'static str)] {
        if screens { &FAULTS_WITH_SCREENS } else { &FAULTS }
    }

    const FAULTS_WITH_SCREENS: [(Kind, &str); 16] = [
        (Kind::Freeze, "player"),
        (Kind::Restart, "display-player"),
        (Kind::Freeze, "player-2"),
        (Kind::Freeze, "lighting"),
        (Kind::Restart, "display-player-2"),
        (Kind::Restart, "player"),
        (Kind::Restart, "player-2"),
        (Kind::Freeze, "graphics"),
        (Kind::Restart, "display-player-b"),
        (Kind::Restart, "display-graphics"),
        (Kind::Freeze, "display-player"),
        (Kind::Freeze, "display-player-2"),
        (Kind::Restart, "graphics"),
        (Kind::Freeze, "display-player-b"),
        (Kind::Freeze, "display-graphics"),
        (Kind::Restart, "lighting"),
    ];

    const FAULTS: [(Kind, &str); 10] = [
        (Kind::Freeze, "player"),
        (Kind::Restart, "display-player"),
        (Kind::Freeze, "lighting"),
        (Kind::Restart, "player"),
        (Kind::Freeze, "graphics"),
        (Kind::Restart, "display-graphics"),
        (Kind::Freeze, "display-player"),
        (Kind::Restart, "graphics"),
        (Kind::Freeze, "display-graphics"),
        (Kind::Restart, "lighting"),
    ];

    /// `expect` without what Graphics shows.
    fn without_graphics(expect: &Expect) -> Expect {
        Expect { graphics: Vec::new(), ..expect.clone() }
    }

    fn run(o: &Options) -> Result<bool> {
        let here = rig::home();
        let dir = o.out.clone().unwrap_or_else(|| here.join("runs").join(stamp()));
        std::fs::create_dir_all(&dir)?;
        let dir = rig::canonical(&dir)?;
        eprintln!("keeping the run in {}", dir.display());
        // The tools get a copy of the show to open and save to.
        let show_path = match (&o.show, o.mode) {
            (None, Mode::Stress) => heavy::write(heavy::Load { universes: o.universes, size: o.size }, &here.join("show/media"), &dir.join("show"))?,
            (None, Mode::Festival) => {
                let film = o.film.map_or_else(|| festival::film_seconds(o.hours, o.speed), |f| f.as_secs_f64());
                festival::write(festival::Plan { hours: o.hours, universes: o.universes, size: o.size, film, sacn: o.sacn, screens: o.screens, codecs: o.codecs }, &here.join("target/media"), &dir.join("show"))?
            }
            (None, Mode::Day) => day::write(day::Plan { hours: o.hours, universes: o.universes, size: o.size }, &here.join("show/media"), &dir.join("show"))?,
            (given, _) => {
                let original = rig::canonical(&given.clone().unwrap_or_else(|| here.join("show/show.airsplice"))).context("the show")?;
                copy_folder(original.parent().unwrap_or(Path::new(".")), &dir.join("show"))?;
                dir.join("show").join(original.file_name().unwrap_or_default())
            }
        };
        // Before anything reads it: Lighting takes where its DMX goes
        // from the show.
        let dmx_here = rig::dmx_stays_here() && rig::keep_dmx_here(&show_path)?;
        let show = Show::load(&show_path)?;
        // SAFETY: the handler only stores to an atomic.
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGINT, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
        // Ctrl+C reaches every program in the console on Windows too.
        #[cfg(target_os = "windows")]
        crate::win::stop_on_ctrl_c(&STOP);

        // Listening before Lighting starts, so its first packet is heard.
        let sacn = show.section("lighting")["output"]["protocol"] == "sacn";
        let dmx = if sacn {
            let highest = show.section("lighting")["patch"].as_array().into_iter().flatten().filter_map(|f| f["at"]["dmx"]["universe"].as_u64()).max().unwrap_or(1);
            Dmx::listen_sacn(highest as u16)?
        } else {
            Dmx::listen(airsplice_dmx::ARTNET_PORT)?
        };
        let discovery = Arc::new(Mutex::new(airsplice_omt::Discovery::start().context("starting OMT discovery")?));
        let mut rig = Rig::start(&show, &o.binaries, &dir, o.screens)?;
        let screen = |rig: &mut Rig, name: &str| -> Result<Option<Screen>> { if rig.has(name) { rig.tool(name).screen().map(Some) } else { Ok(None) } };
        let patience = Duration::from_secs(120);
        eprintln!("waiting for the tools");
        let names = [airsplice_omt::source_name("Airsplice Player"), airsplice_omt::source_name("Airsplice Graphics")];
        let player = Watch::connect(&discovery.lock().unwrap(), &names[0], true, patience)?;
        let graphics = Watch::connect(&discovery.lock().unwrap(), &names[1], false, patience)?;
        let player2 = if o.screens { Some(Watch::connect(&discovery.lock().unwrap(), &airsplice_omt::source_name(rig::PLAYER_2), true, patience)?) } else { None };
        let mut stage = Stage {
            dmx,
            player,
            player2,
            graphics,
            lighting: rig.tool("lighting").screen()?,
            keys: o.keys,
            graphics_screen: rig.tool("graphics").screen()?,
            display_player: screen(&mut rig, "display-player")?,
            display_graphics: screen(&mut rig, "display-graphics")?,
            display_player2: screen(&mut rig, "display-player-2")?,
            display_player_b: screen(&mut rig, "display-player-b")?,
            canvas: show.canvas(),
        };
        wait("Lighting's window did not open", patience, || stage.lighting.windows().is_ok_and(|n| n > 0))?;
        wait("no DMX from Lighting", patience, || stage.dmx.packets() > 0)?;
        wait("Player's OMT did not connect", patience, || stage.player.connected())?;
        wait("Graphics' OMT did not connect", patience, || stage.graphics.connected())?;
        wait("Graphics sent no picture", patience, || stage.graphics.pictures() > 0)?;
        wait("Player 2's OMT did not connect", patience, || stage.player2.as_ref().is_none_or(Watch::connected))?;
        let displays = || [stage.display_player.as_ref(), stage.display_graphics.as_ref(), stage.display_player2.as_ref(), stage.display_player_b.as_ref()].into_iter().flatten();
        wait("Display did not open its outputs", patience, || displays().all(|d| d.windows().is_ok_and(|n| n > 0)))?;
        // On an X server with no window manager a window draws nothing
        // until the pointer has been over it.
        for s in [&stage.lighting, &stage.graphics_screen].into_iter().chain(displays()) {
            s.focus()?;
        }
        if stage.display_player.is_none() {
            eprintln!("no monitor to give a Display: what the Displays show is not checked (see the README, {})", if cfg!(target_os = "windows") { "On Windows" } else { "On a Mac" });
        }
        // Let the windows draw and the Displays find their sources.
        std::thread::sleep(Duration::from_secs(3));

        let mut record = Record::new(&dir)?;
        if !rig.sound_keeps_time {
            record.conditions.push("No sound server to run (`pulseaudio`): the tools' silent sound device takes sound as fast as it is given, so Player's clock runs away with a film and nothing here says how well it keeps its pace".into());
        }
        let feed = show_path.with_file_name("scores.csv");
        let plan = Plan { flood: o.flood, viewers: o.viewers, feed: (o.mode == Mode::Stress && feed.is_file()).then_some(feed), player_osc: 8000, graphics_osc: 8100, lighting_osc: rig::LIGHTING_OSC, artnet: airsplice_dmx::ARTNET_PORT, artnet_to: if dmx_here { rig::DMX_HERE.parse()? } else { std::net::Ipv4Addr::BROADCAST }, seed: o.seed };
        if dmx_here {
            record.conditions.push(format!("The lights' Art-Net is kept on this computer (sent to {}), not broadcast to its networks", rig::DMX_HERE));
        }
        let pressure = Pressure::start(&plan, &names, discovery.clone());
        if o.mode == Mode::Stress && o.show.is_none() {
            let dimmers = 412 + 512 * (o.universes as u32 - 1);
            record.conditions.push(format!("A heavy show: {} universes, {dimmers} dimmers all moving in every cue, pictures {} by {}, a 1080p film, graphics on four layers", o.universes, o.size.0, o.size.1));
        }
        let held: f64 = show.steps.iter().map(|s| s.hold).sum();
        if o.mode == Mode::Day && o.show.is_none() {
            let dimmers = 412 + 512 * (o.universes as u32 - 1);
            let count = |section: &str, key: &str| show.section(section)[key].as_array().map_or(0, Vec::len);
            record.conditions.push(format!(
                "A show day of {}: {} sessions, {} cues that track, {dimmers} dimmers in six groups, {} playlist entries and {} graphics, pictures {} by {}",
                clock(held), day::sessions(o.hours), count("lighting", "cues"), show.clips.len(), count("graphics", "rundown"), o.size.0, o.size.1
            ));
        }
        if o.mode == Mode::Festival && o.show.is_none() {
            let lighting = show.section("lighting");
            let patched = |kind: &str| lighting["patch"].as_array().map_or(0, |p| p.iter().filter(|f| f["type"].as_str().is_some_and(|t| t.contains(kind))).count());
            let cues = lighting["cues"].as_array().map_or(0, Vec::len);
            let follows = lighting["cues"].as_array().map_or(0, |c| c.iter().filter(|c| c.get("follow").is_some()).count());
            record.conditions.push(format!(
                "A festival day of {}: {} acts of ten songs, {cues} cues ({follows} of them following the cue before in 0.4 s), on {} universes: {} moving washes, {} LED pars and {} pixel tubes",
                clock(held), festival::acts(o.hours), o.universes, patched("rush-mh-2-wash"), patched("zenit-w600"), patched("hyperion-tube")
            ));
            let films: Vec<String> = show.clips.iter().skip(1).filter_map(|c| c.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
            record.conditions.push(format!("Pictures {} by {}; a film through each set, one act after another: {}", o.size.0, o.size.1, films.join(", ")));
            if sacn {
                record.conditions.push("The lights go over sACN, multicast, a group for each universe; Player hears universe 1".into());
            }
            let size = std::fs::metadata(&show.path).map_or(0, |m| m.len());
            record.conditions.push(format!("The show file is {:.1} MB", size as f64 / 1e6));
        }
        if held > 0.0 && o.speed > 1.0 {
            record.conditions.push(format!("Run at {} times its speed: the {} it holds between cues took {}. Fades and films kept their own time", o.speed, clock(held), clock(held / o.speed)));
        }
        if o.flood > 0 {
            record.conditions.push(format!("{} stray packets a second to each of Player's OSC, Graphics' OSC, Lighting's OSC and Art-Net", o.flood));
        }
        if o.viewers > 0 {
            record.conditions.push(format!("{} extra OMT receivers on each of Player and Graphics, coming and going", o.viewers));
        }
        if plan.feed.is_some() {
            record.conditions.push("Graphics' data file rewritten five times a second".into());
        }
        if o.screens {
            record.conditions.push(format!("More than one screen feed: a second Player, sharing as {}, following DMX at address 11 (channel 51) and playing another film in each set; a Display for it, and a second Display for the first Player. {} tools in all", rig::PLAYER_2, rig.tools.len()));
        }
        if o.faults > 0 && o.mode.is_day() {
            record.conditions.push(format!("A tool frozen for {}, or killed and restarted, {} times through the day", clock(o.freeze.as_secs_f64()), o.faults));
        } else if o.faults > 0 {
            record.conditions.push(format!("A tool frozen for {}, or killed and restarted, every {} passes", clock(o.freeze.as_secs_f64()), o.faults));
        }

        // Save is a key press, which a Mac lets a program make only with
        // its owner's say.
        #[cfg(target_os = "macos")]
        let may_press = crate::mac::may_press_keys();
        #[cfg(target_os = "linux")]
        let may_press = true;
        #[cfg(target_os = "windows")]
        let may_press = true;
        if !may_press {
            if o.keys {
                bail!("--keys needs this program to press keys in other apps: run `system-test allow-keys`, which asks macOS and opens the page of System Settings, then start it again");
            }
            eprintln!("not allowed to press keys in other apps, so the tools are not asked to save (`system-test allow-keys` asks macOS for it)");
            record.conditions.push("Without leave to press keys: the tools were not asked to save".into());
        }
        let started = Instant::now();
        // Counted from here, not from when the probes began.
        stage.dmx.take_cadence();
        for (_, w) in stage.watches() {
            w.take_flow();
        }
        let mut sampled: Option<Instant> = None;
        let mut cpu: HashMap<&'static str, (Instant, f64, u32)> = HashMap::new();
        let mut pictures_kept = 0;
        let mut pass = 0u64;
        let mut gone = false;
        let mut next_fault = 0usize;
        let mut resyncs = 0u64;
        // A fault hits where the show is busiest: the first step that has
        // a clip playing.
        let busiest = show.steps.iter().position(|s| s.expect.player.as_ref().is_some_and(|p| p.playing)).unwrap_or(0);
        // In a day, which is one long pass, faults are spread through it.
        let through_the_day = spread(o.faults, &show.steps.iter().enumerate().filter(|(_, s)| s.press == Press::Go && s.hold > 0.0).map(|(i, _)| i).collect::<Vec<_>>());
        let fault_due = |pass: u64, index: usize| match o.mode {
            _ if o.faults == 0 => false,
            Mode::Day | Mode::Festival => through_the_day.contains(&index),
            _ => index == busiest && pass.is_multiple_of(o.faults),
        };
        eprintln!("running {}", match (o.length, o.passes) {
            (Some(l), _) => format!("for {}", clock(l.as_secs_f64())),
            (None, n) => format!("{} passes", n.unwrap_or(1)),
        });
        'show: while !STOP.load(Ordering::Relaxed) {
            if o.passes.is_some_and(|n| pass >= n) || o.length.is_some_and(|l| started.elapsed() >= l) {
                break;
            }
            pass += 1;
            // After Graphics is restarted it has nothing on air until
            // cues take it again, so what it shows is not judged for the
            // rest of that pass.
            let mut graphics_blank = false;
            // Where the show's own clock is: the holds so far.
            let mut show_clock = 0.0;
            let mut sessions = 0;
            // The show, then every tool saving it.
            for index in 0..show.steps.len() + usize::from(may_press) {
                if STOP.load(Ordering::Relaxed) {
                    break 'show;
                }
                let step = show.steps.get(index);
                if step.is_some_and(|s| s.clears_graphics) {
                    graphics_blank = false;
                    // A day's sessions each start by clearing the
                    // graphics. From the second, every kind of clip and
                    // graphic has been on once: growth is judged from here.
                    sessions += 1;
                    if o.mode.is_day() && pass == 1 && sessions == 2 {
                        record.warm = started.elapsed().as_secs_f64();
                    }
                }
                let expect = step.map(|s| if graphics_blank { without_graphics(&s.expect) } else { s.expect.clone() });
                let (name, mut outcome) = match (step, &expect) {
                    (Some(step), _) if step.press == Press::Save => {
                        if !may_press {
                            continue;
                        }
                        (step.name.clone(), save_step(&stage, &show)?)
                    }
                    (Some(step), Some(expect)) => (step.name.clone(), stage.run(step, expect)?),
                    _ => ("Save in every tool".to_string(), save_step(&stage, &show)?),
                };
                let passed = outcome.problems.is_empty();
                // A day's steps share their names, session after session:
                // say which this was.
                let place = match step.and_then(|s| s.cue) {
                    Some(cue) if held > 0.0 => format!("{} into the show, cue {cue}", clock(show_clock)),
                    _ => String::new(),
                };
                if let Some(first) = outcome.problems.first_mut().filter(|_| !place.is_empty()) {
                    *first = format!("{place}: {first}");
                }
                if !passed {
                    eprintln!("pass {pass}, {name}: {}", outcome.problems.join("; "));
                    if pictures_kept < 10 {
                        pictures_kept += 1;
                        stage.save_pictures(&dir, &format!("failed-{pictures_kept:02}-pass-{pass}"));
                        if index == show.steps.len() {
                            let _ = std::fs::copy(&show.path, dir.join(format!("failed-{pictures_kept:02}-pass-{pass}-show.airsplice")));
                        }
                    }
                } else if o.mode == Mode::Run {
                    eprintln!("pass {pass}, {name}: {:.2} s", outcome.seconds);
                } else if o.mode.is_day() {
                    eprintln!("{}{name}: {:.2} s", if place.is_empty() { String::new() } else { format!("{place}, ") }, outcome.seconds);
                }
                record.step(StepResult { pass, name: name.clone(), seconds: outcome.seconds, reached: outcome.reached, problems: outcome.problems });

                // A fault, part way through the show.
                if passed && fault_due(pass, index) {
                    // The next fault for a tool this rig has.
                    let (kind, tool) = loop {
                        let order = faults(o.screens);
                        let fault = order[next_fault % order.len()];
                        next_fault += 1;
                        if rig.has(fault.1) {
                            break fault;
                        }
                    };
                    let Some(step) = step else { continue };
                    // Long enough for the tools to have kept where they are.
                    std::thread::sleep(Duration::from_secs(2));
                    let at = started.elapsed().as_secs_f64();
                    let what = match kind {
                        Kind::Freeze => {
                            rig.tool(tool).freeze(o.freeze);
                            // A connection that timed out while its
                            // sender was held is the fault's doing.
                            match tool {
                                "player" => stage.player.pardon(),
                                "player-2" => stage.player2.iter().for_each(Watch::pardon),
                                "graphics" => stage.graphics.pardon(),
                                _ => {}
                            }
                            format!("froze {tool} for {}", clock(o.freeze.as_secs_f64()))
                        }
                        Kind::Restart => {
                            rig.tool(tool).restart()?;
                            format!("killed and restarted {tool}")
                        }
                    };
                    let back = Instant::now();
                    let mut problems = Vec::new();
                    if matches!(kind, Kind::Restart) {
                        let window = match tool {
                            "graphics" => &stage.graphics_screen,
                            "display-player" => stage.display_player.as_ref().unwrap_or(&stage.lighting),
                            "display-graphics" => stage.display_graphics.as_ref().unwrap_or(&stage.lighting),
                            "display-player-2" => stage.display_player2.as_ref().unwrap_or(&stage.lighting),
                            "display-player-b" => stage.display_player_b.as_ref().unwrap_or(&stage.lighting),
                            _ => &stage.lighting,
                        };
                        if tool != "player" && tool != "player-2" {
                            // The dead one's windows go first, or they
                            // are taken for the new one's.
                            let _ = wait("its old window did not close", Duration::from_secs(5), || window.windows().is_ok_and(|n| n == 0));
                            // Its window is new: it needs the pointer again.
                            // On an X server a Display's controls and its
                            // output are two windows, and both must be
                            // there to be pointed at. On a Mac its output
                            // fills a monitor and is not counted among
                            // ordinary windows, and nothing needs pointing
                            // at: the stage coming back says it is showing.
                            let enough = if cfg!(target_os = "linux") && tool.starts_with("display") { 1 } else { 0 };
                            let opened = wait("its window did not open", Duration::from_secs(60), || window.windows().is_ok_and(|n| n > enough));
                            if let Err(e) = opened.and_then(|()| window.focus()) {
                                problems.push(format!("{e:#}"));
                            }
                        }
                        if tool == "lighting" {
                            stage.dmx.forget();
                        }
                        let again = match tool {
                            "player" => stage.player.reconnect(&discovery.lock().unwrap(), Duration::from_secs(60)).map(|()| stage.player.pardon()),
                            "player-2" => stage.player2.as_mut().map_or(Ok(()), |w| w.reconnect(&discovery.lock().unwrap(), Duration::from_secs(60)).map(|()| w.pardon())),
                            "graphics" => stage.graphics.reconnect(&discovery.lock().unwrap(), Duration::from_secs(60)).map(|()| stage.graphics.pardon()),
                            _ => Ok(()),
                        };
                        if let Err(e) = again {
                            problems.push(format!("{e:#}"));
                        }
                        graphics_blank |= tool == "graphics";
                    }
                    let expect = if graphics_blank { without_graphics(&step.expect) } else { step.expect.clone() };
                    let recovered = if problems.is_empty() {
                        let outcome = stage.wait(&expect, back, Duration::from_secs(45));
                        problems = outcome.problems;
                        problems.is_empty().then_some(outcome.seconds)
                    } else {
                        None
                    };
                    match recovered {
                        Some(s) => eprintln!("pass {pass}, {what}: back in {s:.1} s"),
                        None => {
                            eprintln!("pass {pass}, {what}: did not come back: {}", problems.join("; "));
                            if pictures_kept < 10 {
                                pictures_kept += 1;
                                stage.save_pictures(&dir, &format!("failed-{pictures_kept:02}-pass-{pass}-fault"));
                            }
                        }
                    }
                    record.injected.push(Fault { at, pass, what, recovered, problems });
                    // What the fault itself did to the signals is not the
                    // tools falling behind.
                    match tool {
                        "player" => stage.player.pardon(),
                        "player-2" => stage.player2.iter().for_each(Watch::pardon),
                        "graphics" => stage.graphics.pardon(),
                        _ => {}
                    }
                    // The gap a frozen tool left is counted when its next
                    // packet lands, which can be after the stage already
                    // looks right again.
                    std::thread::sleep(Duration::from_millis(300));
                    stage.dmx.take_cadence();
                    for (_, w) in stage.watches() {
                        w.take_flow();
                    }
                    cpu.clear();
                    // A whole interval before the next sample, so it is
                    // not of the moment just counted from.
                    sampled = Some(Instant::now());
                }

                if sampled.is_none_or(|t| t.elapsed() >= o.sample) {
                    sampled = Some(Instant::now());
                    gone |= !measure(started.elapsed().as_secs_f64(), &mut rig, &stage, &mut record, &mut cpu);
                    if gone {
                        break 'show;
                    }
                }
                // Then the show stays as it is for a while, and is
                // watched staying so.
                let hold = step.map_or(0.0, |s| s.hold);
                let mut kept = true;
                if let (Some(expect), true) = (&expect, passed && hold > 0.0) {
                    let length = Duration::from_secs_f64(hold / o.speed);
                    let found = stage.hold(expect, length, || {
                        if sampled.is_none_or(|t| t.elapsed() >= o.sample) {
                            sampled = Some(Instant::now());
                            gone |= !measure(started.elapsed().as_secs_f64(), &mut rig, &stage, &mut record, &mut cpu);
                        }
                        !gone && !STOP.load(Ordering::Relaxed)
                    });
                    if gone || STOP.load(Ordering::Relaxed) {
                        break 'show;
                    }
                    kept = found.is_empty();
                    if !kept {
                        eprintln!("pass {pass}, {name}, held{}: {}", if place.is_empty() { String::new() } else { format!(" from {place}") }, found.join("; "));
                        if pictures_kept < 10 {
                            pictures_kept += 1;
                            stage.save_pictures(&dir, &format!("failed-{pictures_kept:02}-pass-{pass}-held"));
                        }
                    }
                    let problems = found.into_iter().enumerate().map(|(i, p)| if i == 0 && !place.is_empty() { format!("from {place}, {p}") } else { p }).collect();
                    record.step(StepResult { pass, name: format!("{name}, held"), seconds: length.as_secs_f64(), reached: [None; 3], problems });
                }
                show_clock += hold;
                // A plain run stops at the first step that fails; the
                // others keep going, to see whether it recovers.
                if !(passed && kept) && o.mode == Mode::Run {
                    break 'show;
                }
            }
            // A pass that went wrong leaves the stage somewhere the next
            // one does not start from. Put it back as an operator would:
            // BACK to before the first cue, and all graphics out.
            let more = !(o.passes.is_some_and(|n| pass >= n) || o.length.is_some_and(|l| started.elapsed() >= l));
            if more && record.steps.iter().rev().take_while(|s| s.pass == pass).any(|s| !s.problems.is_empty()) {
                resyncs += 1;
                for _ in 0..show.section("lighting")["cues"].as_array().map_or(8, Vec::len) + 2 {
                    stage.press(Press::Back, None)?;
                    std::thread::sleep(Duration::from_millis(150));
                }
                if let Ok(socket) = std::net::UdpSocket::bind("127.0.0.1:0") {
                    let _ = socket.send_to(&crate::pressure::osc("/airsplice/graphics/out", 1.0), ("127.0.0.1", 8100));
                }
                // A show ends where it starts, so its last step says
                // what the start looks like.
                if let Some(last) = show.steps.last() {
                    stage.wait(&last.expect, Instant::now(), Duration::from_secs(30));
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if o.mode != Mode::Run && pass.is_multiple_of(10) {
                eprintln!("{}: {pass} passes, {} steps failed", clock(started.elapsed().as_secs_f64()), record.failed_steps());
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        if plan.flood > 0 || plan.viewers > 0 {
            record.conditions.push(format!(
                "In all: {} stray packets, {} visits by extra receivers, {} writes of the data file",
                pressure.packets.load(Ordering::Relaxed),
                pressure.visits.load(Ordering::Relaxed),
                pressure.writes.load(Ordering::Relaxed)
            ));
        }
        drop(pressure);
        if resyncs > 0 {
            record.conditions.push(format!("After {resyncs} passes that went wrong, the test put the stage back itself: BACK to before the first cue, and all graphics out"));
        }
        let logs: Vec<(&'static str, PathBuf)> = rig.tools.iter().map(|t| (t.name, t.log.clone())).collect();
        if !gone {
            stage.save_pictures(&dir, "end");
        }
        drop(stage);
        drop(rig);
        for (name, log) in logs {
            for line in panics(&log).into_iter().take(3) {
                record.faults.push(format!("{name} panicked: {line}"));
            }
        }
        let title = match o.mode {
            Mode::Run => "Airsplice system test",
            Mode::Soak => "Airsplice soak test",
            Mode::Stress => "Airsplice stress test",
            Mode::Day => "Airsplice show day test",
            Mode::Festival => "Airsplice festival test",
        };
        let report = record.report(title, seconds, pass);
        std::fs::write(dir.join("report.md"), &report)?;
        let failures = record.failures();
        println!("{report}");
        eprintln!("the run is in {}", dir.display());
        Ok(failures.is_empty())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn times_are_read_with_their_units() {
            let s = |t: &str| duration(t).unwrap().as_secs_f64();
            assert_eq!((s("90s"), s("30m"), s("8h"), s("2d"), s("45"), s("1.5h")), (90.0, 1800.0, 28800.0, 172800.0, 45.0, 5400.0));
            assert!(duration("soon").is_err() && duration("5w").is_err() && duration("-3s").is_err());
        }

        #[test]
        fn screens_are_for_the_festival_alone_and_add_faults_without_changing_the_old_ones() {
            assert!(options(Mode::Festival, &["--screens".into()]).unwrap().screens);
            assert!(!options(Mode::Festival, &[]).unwrap().screens);
            for mode in [Mode::Run, Mode::Soak, Mode::Stress, Mode::Day] {
                assert!(options(mode, &["--screens".into()]).is_err());
            }
            assert_eq!(faults(false).len(), 10);
            // Every kind there was is still done, and the new tools are in.
            for fault in faults(false) {
                assert!(faults(true).iter().any(|f| f.1 == fault.1 && std::mem::discriminant(&f.0) == std::mem::discriminant(&fault.0)));
            }
            for tool in ["player-2", "display-player-2", "display-player-b"] {
                assert!(faults(true).iter().any(|f| f.1 == tool && matches!(f.0, Kind::Restart)) && faults(true).iter().any(|f| f.1 == tool && matches!(f.0, Kind::Freeze)));
            }
        }

        #[test]
        fn each_command_has_its_own_length_and_pressure_unless_told() {
            let run = options(Mode::Run, &[]).unwrap();
            assert_eq!((run.passes, run.length, run.flood, run.faults), (Some(2), None, 0, 0));
            let soak = options(Mode::Soak, &[]).unwrap();
            assert_eq!((soak.passes, soak.length, soak.viewers), (None, Some(Duration::from_secs(3600)), 0));
            let stress = options(Mode::Stress, &[]).unwrap();
            assert_eq!((stress.length, stress.flood, stress.viewers, stress.faults, stress.universes), (Some(Duration::from_secs(1800)), 600, 3, 2, 4));
            let told = options(Mode::Soak, &["--for".into(), "8h".into(), "--passes".into(), "3".into(), "--flood".into(), "50".into()]).unwrap();
            assert_eq!((told.passes, told.length, told.flood), (Some(3), Some(Duration::from_secs(28800)), 50));
            assert!(options(Mode::Run, &["--fast".into()]).is_err());
            assert!(options(Mode::Run, &["--flood".into(), "5".into()]).is_err(), "pressure is not for a plain run");
            assert!(options(Mode::Stress, &["--universes".into(), "0".into()]).is_err());
        }

        #[test]
        fn a_day_is_one_pass_of_eleven_hours_with_nothing_else_unless_told() {
            let day = options(Mode::Day, &[]).unwrap();
            assert_eq!((day.passes, day.length, day.hours, day.speed, day.universes, day.flood, day.viewers, day.faults), (Some(1), None, 11.0, 1.0, 2, 0, 0, 0));
            let told = options(Mode::Day, &["--hours".into(), "2".into(), "--speed".into(), "60".into(), "--faults".into(), "3".into()]).unwrap();
            assert_eq!((told.hours, told.speed, told.faults), (2.0, 60.0, 3));
            assert!(options(Mode::Soak, &["--speed".into(), "2".into()]).is_err(), "speed is for a day");
            assert!(options(Mode::Day, &["--speed".into(), "0".into()]).is_err());
        }

        #[test]
        fn levels_are_made_of_the_other_commands() {
            let commands = |level: &str, light: bool| parts(level, light).unwrap().into_iter().map(|(_, c)| c.join(" ")).collect::<Vec<_>>();
            assert_eq!(commands("smoke", false), ["run --passes 2"]);
            assert_eq!(commands("short", true), ["run --passes 6", "stress --passes 10 --faults 1 --universes 1 --size 1280x720 --viewers 1 --flood 300", "day --speed 120 --faults 3 --universes 1 --size 1280x720"]);
            assert_eq!(commands("day", false), ["run --passes 2", "day --faults 5 --viewers 1"]);
            assert_eq!(commands("long", false).len(), 3);
            assert!(parts("huge", false).is_none());
            // Every part is a command that reads its own options.
            for level in ["smoke", "short", "long", "day", "festival"] {
                for (_, command) in parts(level, true).unwrap() {
                    let mode = match command[0] {
                        "run" => Mode::Run,
                        "soak" => Mode::Soak,
                        "stress" => Mode::Stress,
                        "festival" => Mode::Festival,
                        _ => Mode::Day,
                    };
                    let args: Vec<String> = command[1..].iter().map(|a| a.to_string()).collect();
                    assert!(options(mode, &args).is_ok(), "{command:?}");
                }
            }
        }

        #[test]
        fn a_failed_report_gives_its_reasons() {
            let report = "# Day\n\n**Failed.**\n\n- player: memory grew from 300 MiB to 400 MiB\n- 2 of 90 steps failed\n\nRan for 24 m.\n\n## Under\n\n- a show\n";
            assert_eq!(reasons(report), ["- player: memory grew from 300 MiB to 400 MiB", "- 2 of 90 steps failed"]);
            assert!(reasons("# Day\n\n**Passed.**\n\nRan for 24 m.\n\n- a show\n").is_empty() && reasons("").is_empty());
        }

        #[test]
        fn faults_are_spread_through_a_day() {
            let steps: Vec<usize> = (0..100).collect();
            assert_eq!(spread(4, &steps), [12, 37, 62, 87]);
            assert_eq!(spread(3, &[5, 9]), [5, 9]);
            assert!(spread(0, &steps).is_empty() && spread(2, &[]).is_empty());
        }

        #[test]
        fn sizes_are_read() {
            assert_eq!(size("1920x1080").unwrap(), (1920, 1080));
            assert!(size("1920").is_err() && size("10x10").is_err() && size("axb").is_err());
        }

        #[test]
        fn the_stamp_is_a_date_and_a_time() {
            let s = stamp();
            assert!(s.len() == 15 && s.as_bytes()[8] == b'-' && s.starts_with("20"), "{s}");
        }
    }
}
