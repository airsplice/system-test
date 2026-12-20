//! Runs the four Airsplice tools together, with one show open in all of
//! them, presses GO and BACK in Lighting, and checks what reaches the
//! stage: the DMX on the wire, what Player and Graphics send over OMT, and
//! what Display then shows. `soak` keeps doing it for hours and watches
//! what the tools use. `stress` does it with a heavy show, under a flood
//! of stray packets and a crowd of receivers, while freezing, killing and
//! restarting the tools.

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod artnet;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod heavy;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod omt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod picture;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod pressure;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod procs;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod report;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod rig;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod screen;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod show;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod stage;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {
    eprintln!("The system test runs on Linux and macOS only for now.");
    std::process::exit(2);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod app {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use anyhow::{Context as _, Result, bail};

    use crate::artnet::{self, Dmx};
    use crate::heavy;
    use crate::omt::Watch;
    use crate::pressure::{Plan, Pressure};
    use crate::procs;
    use crate::report::{Fault, Record, StepResult, clock};
    use crate::rig::{self, Rig};
    use crate::show::{Expect, Show};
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

options for run, soak and stress:
  --passes <n>     times through the show (run: 2)
  --for <time>     how long to keep going: 90s, 30m, 8h, 2d (soak: 1h,
                   stress: 30m)
  --sample <time>  how often the tools are measured (5s)
  --show <file>    the show to run (show/show.airsplice; stress makes its own)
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
";

    static STOP: AtomicBool = AtomicBool::new(false);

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
            universes: 4,
            size: (1920, 1080),
            flood: if stress { 600 } else { 0 },
            viewers: if stress { 3 } else { 0 },
            faults: if stress { 2 } else { 0 },
            freeze: Duration::from_secs(3),
            seed: 1,
            keys: false,
        };
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            if flag == "--keys" {
                o.keys = true;
                continue;
            }
            let mut value = || it.next().with_context(|| format!("{flag} needs a value"));
            let pressure = matches!(flag.as_str(), "--universes" | "--size" | "--flood" | "--viewers" | "--faults" | "--freeze" | "--seed");
            if pressure && mode == Mode::Run {
                bail!("{flag} is for soak and stress\n\n{USAGE}");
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
                other => bail!("unknown option {other}\n\n{USAGE}"),
            }
        }
        if o.passes.is_none() && o.length.is_none() {
            match mode {
                Mode::Run => o.passes = Some(2),
                Mode::Soak => o.length = Some(Duration::from_secs(3600)),
                Mode::Stress => o.length = Some(Duration::from_secs(1800)),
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
            _ => {
                eprint!("{USAGE}");
                Ok(false)
            }
        }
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
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = o.out.clone().unwrap_or_else(|| here.join("runs").join(stamp()));
        std::fs::create_dir_all(&dir)?;
        let dir = dir.canonicalize()?;
        eprintln!("keeping the run in {}", dir.display());
        // The tools get a copy of the show to open and save to.
        let show_path = match (&o.show, o.mode) {
            (None, Mode::Stress) => heavy::write(heavy::Load { universes: o.universes, size: o.size }, &here.join("show/media"), &dir.join("show"))?,
            (given, _) => {
                let original = given.clone().unwrap_or_else(|| here.join("show/show.airsplice")).canonicalize().context("the show")?;
                copy_folder(original.parent().unwrap_or(Path::new(".")), &dir.join("show"))?;
                dir.join("show").join(original.file_name().unwrap_or_default())
            }
        };
        let show = Show::load(&show_path)?;
        // SAFETY: the handler only stores to an atomic.
        unsafe {
            libc::signal(libc::SIGINT, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
            libc::signal(libc::SIGTERM, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }

        // Listening before Lighting starts, so its first packet is heard.
        let dmx = Dmx::listen(artnet::PORT)?;
        let discovery = Arc::new(Mutex::new(airsplice_omt::Discovery::start().context("starting OMT discovery")?));
        let mut rig = Rig::start(&show, &o.binaries, &dir)?;
        let screen = |rig: &mut Rig, name: &str| -> Result<Option<Screen>> { if rig.has(name) { rig.tool(name).screen().map(Some) } else { Ok(None) } };
        let patience = Duration::from_secs(120);
        eprintln!("waiting for the tools");
        let names = [airsplice_omt::source_name("Airsplice Player"), airsplice_omt::source_name("Airsplice Graphics")];
        let player = Watch::connect(&discovery.lock().unwrap(), &names[0], true, patience)?;
        let graphics = Watch::connect(&discovery.lock().unwrap(), &names[1], false, patience)?;
        let mut stage = Stage {
            dmx,
            player,
            graphics,
            lighting: rig.tool("lighting").screen()?,
            keys: o.keys,
            graphics_screen: rig.tool("graphics").screen()?,
            display_player: screen(&mut rig, "display-player")?,
            display_graphics: screen(&mut rig, "display-graphics")?,
            canvas: show.canvas(),
        };
        wait("Lighting's window did not open", patience, || stage.lighting.windows().is_ok_and(|n| n > 0))?;
        wait("no DMX from Lighting", patience, || stage.dmx.packets() > 0)?;
        wait("Player's OMT did not connect", patience, || stage.player.connected())?;
        wait("Graphics' OMT did not connect", patience, || stage.graphics.connected() && stage.graphics.pictures() > 0)?;
        let displays = || [stage.display_player.as_ref(), stage.display_graphics.as_ref()].into_iter().flatten();
        wait("Display did not open its outputs", patience, || displays().all(|d| d.windows().is_ok_and(|n| n > 0)))?;
        // On an X server with no window manager a window draws nothing
        // until the pointer has been over it.
        for s in [&stage.lighting, &stage.graphics_screen].into_iter().chain(displays()) {
            s.focus()?;
        }
        if stage.display_player.is_none() {
            eprintln!("no monitor to give a Display: what the Displays show is not checked (see the README, On a Mac)");
        }
        // Let the windows draw and the Displays find their sources.
        std::thread::sleep(Duration::from_secs(3));

        let mut record = Record::new(&dir)?;
        let feed = show_path.with_file_name("scores.csv");
        let plan = Plan { flood: o.flood, viewers: o.viewers, feed: (o.mode == Mode::Stress && feed.is_file()).then_some(feed), player_osc: 8000, graphics_osc: 8100, lighting_osc: rig::LIGHTING_OSC, artnet: artnet::PORT, seed: o.seed };
        let pressure = Pressure::start(&plan, &names, discovery.clone());
        if o.mode == Mode::Stress && o.show.is_none() {
            let dimmers = 412 + 512 * (o.universes as u32 - 1);
            record.conditions.push(format!("A heavy show: {} universes, {dimmers} dimmers all moving in every cue, pictures {} by {}, a 1080p film, graphics on four layers", o.universes, o.size.0, o.size.1));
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
        if o.faults > 0 {
            record.conditions.push(format!("A tool frozen for {}, or killed and restarted, every {} passes", clock(o.freeze.as_secs_f64()), o.faults));
        }

        // Save is a key press, which a Mac lets a program make only with
        // its owner's say.
        #[cfg(target_os = "macos")]
        let may_press = crate::mac::may_press_keys();
        #[cfg(target_os = "linux")]
        let may_press = true;
        if !may_press {
            if o.keys {
                bail!("--keys needs this program to press keys in other apps: allow the terminal it runs in under System Settings > Privacy & Security > Accessibility, then start it again");
            }
            eprintln!("not allowed to press keys in other apps, so the tools are not asked to save (see the README, On a Mac)");
            record.conditions.push("Without leave to press keys: the tools were not asked to save".into());
        }
        let started = Instant::now();
        // Counted from here, not from when the probes began.
        stage.dmx.take_cadence();
        stage.player.take_flow();
        stage.graphics.take_flow();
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
            // The show, then every tool saving it.
            for index in 0..show.steps.len() + usize::from(may_press) {
                if STOP.load(Ordering::Relaxed) {
                    break 'show;
                }
                let (name, outcome) = match show.steps.get(index) {
                    Some(step) => {
                        let expect = if graphics_blank { without_graphics(&step.expect) } else { step.expect.clone() };
                        (step.name.clone(), stage.run(step, &expect)?)
                    }
                    None => {
                        let before = std::fs::metadata(&show.path).and_then(|m| m.modified()).ok();
                        let pressed = Instant::now();
                        stage.save_everywhere()?;
                        // Until the slowest of them has written, and a
                        // moment more for any still writing.
                        let mut problems;
                        loop {
                            std::thread::sleep(Duration::from_millis(100));
                            let written = std::fs::metadata(&show.path).and_then(|m| m.modified()).ok() != before;
                            problems = if written { file_problems(&show.path, &show, stage.display_player.is_some()) } else { vec!["no tool wrote the show".into()] };
                            if problems.is_empty() || pressed.elapsed() >= Duration::from_secs(10) {
                                break;
                            }
                        }
                        if problems.is_empty() {
                            std::thread::sleep(Duration::from_millis(500));
                            problems = file_problems(&show.path, &show, stage.display_player.is_some());
                        }
                        ("Save in every tool".to_string(), crate::stage::Outcome { seconds: pressed.elapsed().as_secs_f64(), reached: [None; 3], problems })
                    }
                };
                let passed = outcome.problems.is_empty();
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
                }
                record.step(StepResult { pass, name, seconds: outcome.seconds, reached: outcome.reached, problems: outcome.problems });

                // A fault, part way through the show.
                if passed && o.faults > 0 && pass.is_multiple_of(o.faults) && index == busiest {
                    // The next fault for a tool this rig has.
                    let (kind, tool) = loop {
                        let fault = FAULTS[next_fault % FAULTS.len()];
                        next_fault += 1;
                        if rig.has(fault.1) {
                            break fault;
                        }
                    };
                    let step = &show.steps[index];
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
                            _ => &stage.lighting,
                        };
                        if tool != "player" {
                            // The dead one's windows go first, or they
                            // are taken for the new one's.
                            let _ = wait("its old window did not close", Duration::from_secs(5), || window.windows().is_ok_and(|n| n == 0));
                            // Its window is new: it needs the pointer again.
                            let opened = wait("its window did not open", Duration::from_secs(60), || window.windows().is_ok_and(|n| n > if tool.starts_with("display") { 1 } else { 0 }));
                            if let Err(e) = opened.and_then(|()| window.focus()) {
                                problems.push(format!("{e:#}"));
                            }
                        }
                        if tool == "lighting" {
                            stage.dmx.forget();
                        }
                        let again = match tool {
                            "player" => stage.player.reconnect(&discovery.lock().unwrap(), Duration::from_secs(60)).map(|()| stage.player.pardon()),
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
                        "graphics" => stage.graphics.pardon(),
                        _ => {}
                    }
                    stage.dmx.take_cadence();
                    stage.player.take_flow();
                    stage.graphics.take_flow();
                    cpu.clear();
                    // A whole interval before the next sample, so it is
                    // not of the moment just counted from.
                    sampled = Some(Instant::now());
                }

                if sampled.is_none_or(|t| t.elapsed() >= o.sample) {
                    sampled = Some(Instant::now());
                    let t = started.elapsed().as_secs_f64();
                    for tool in &mut rig.tools {
                        if let Some(how) = tool.exited() {
                            record.faults.push(format!("{} exited {} into the run ({how}); see {}", tool.name, clock(t), tool.log.display()));
                            gone = true;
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
                        record.sample(t, tool.name, "memory_mib", u.memory);
                        record.sample(t, tool.name, "threads", u.threads as f64);
                        record.sample(t, tool.name, "open_files", u.open_files as f64);
                    }
                    let c = stage.dmx.take_cadence();
                    record.sample(t, "lighting", "dmx_packets_a_second", c.rate);
                    record.sample(t, "lighting", "dmx_longest_gap_s", c.longest_gap.as_secs_f64());
                    record.sample(t, "lighting", "dmx_late_packets", c.late as f64);
                    for (name, watch) in [("player", &stage.player), ("graphics", &stage.graphics)] {
                        let f = watch.take_flow();
                        record.sample(t, name, "omt_pictures_a_second", f.pictures_a_second);
                        record.sample(t, name, "omt_longest_gap_s", f.longest_gap.as_secs_f64());
                        record.sample(t, name, "omt_skipped_pictures", f.skipped as f64);
                        record.sample(t, name, "omt_losses", f.losses as f64);
                    }
                    if gone {
                        break 'show;
                    }
                }
                // A plain run stops at the first step that fails; the
                // others keep going, to see whether it recovers.
                if !passed && o.mode == Mode::Run {
                    break 'show;
                }
            }
            // A pass that went wrong leaves the stage somewhere the next
            // one does not start from. Put it back as an operator would:
            // BACK to before the first cue, and all graphics out.
            if record.steps.iter().rev().take_while(|s| s.pass == pass).any(|s| !s.problems.is_empty()) {
                resyncs += 1;
                for _ in 0..show.section("lighting")["cues"].as_array().map_or(8, Vec::len) + 2 {
                    stage.press(crate::show::Press::Back)?;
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
