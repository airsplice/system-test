//! The rig: the four tools running together as on a show computer, each
//! with its own settings folder holding the show. On Linux each is on an
//! X server of its own with nothing on it but that tool. On a Mac they
//! share the desktop, and a Display is started only for a monitor it can
//! have to itself, and so it is on Windows.
//!
//! | Process | Does |
//! |---|---|
//! | lighting | sends DMX (Art-Net, broadcast) and its cues' OSC |
//! | player | follows the DMX, shares its picture and sound over OMT |
//! | graphics | follows the OSC, shares its picture over OMT |
//! | display-player | shows Player's OMT full screen |
//! | display-graphics | shows Graphics' OMT full screen |
//!
//! With `--screens` there are three more: `player-2` (a second Player,
//! sharing as `PLAYER_2`, OSC on 8001, DMX at address 11), `display-player-2`
//! (showing it) and `display-player-b` (a second Display showing the first
//! Player).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde_json::json;

use crate::screen::Screen;
use crate::show::Show;

/// The port Lighting takes GO and BACK on.
pub const LIGHTING_OSC: u16 = 8200;

/// What the second Player shares as. Not "Airsplice Player 2", which is
/// what Player would call a second one that took the first's name.
pub const PLAYER_2: &str = "Airsplice Player Two";
/// What Player shares as, with no name given to its playlist.
pub const PLAYER: &str = "Airsplice Player";
/// Where the second Player takes OSC.
pub const PLAYER_2_OSC: u16 = 8001;

/// The tools, by the name of their repository and of their binary.
pub const TOOLS: [(&str, &str); 4] = [("player", "airsplice-player"), ("lighting", "airsplice-lighting"), ("graphics", "airsplice-graphics"), ("display", "airsplice-display")];

/// A tool's binary as its file is called: with `.exe` on Windows.
fn file(binary: &str) -> String {
    format!("{binary}{}", std::env::consts::EXE_SUFFIX)
}

/// The folder the rig works from: its show, its runs and what it builds.
/// This repository, or the folder `AIRSPLICE_TEST_HOME` names when the
/// rig has been copied to a computer that has no checkout (see `remote`).
pub fn home() -> PathBuf {
    std::env::var_os("AIRSPLICE_TEST_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// The address Art-Net is sent to so that it stays on this computer: the
/// loopback network's broadcast address, which Linux delivers to every
/// listener here and to no network.
pub const DMX_HERE: &str = "127.255.255.255";

/// Whether the test's Art-Net is kept on this computer. On Linux it is,
/// unless `AIRSPLICE_TEST_DMX=network`: broadcast as a desk sends it, the
/// stress test's hundreds of packets a second go out of every network the
/// computer is on, and over Wi-Fi that is enough to take the network
/// down. A Mac has no such address, so there it is broadcast.
pub fn dmx_stays_here() -> bool {
    cfg!(target_os = "linux") && !std::env::var_os("AIRSPLICE_TEST_DMX").is_some_and(|v| v == "network")
}

/// `show` as text, with Lighting's Art-Net sent to [`DMX_HERE`]; none
/// when it does not send Art-Net or already says where to.
fn dmx_kept_here(show: &str) -> Option<String> {
    if show.lines().any(|l| l.trim_start().starts_with("dmx_host:")) {
        return None;
    }
    let line = show.lines().find(|l| l.trim() == "protocol: artnet")?;
    let indent = &line[..line.len() - line.trim_start().len()];
    Some(show.replacen(line, &format!("{line}\n{indent}dmx_host: {DMX_HERE}"), 1))
}

/// Have the show at `path` keep its Art-Net on this computer; whether it
/// now does.
pub fn keep_dmx_here(path: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(path)?;
    match dmx_kept_here(&text) {
        Some(kept) => {
            std::fs::write(path, kept)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// A path as its file system gives it, without the `\\?\` Windows puts
/// in front: a path with it takes no forward slashes and no `..`, and
/// the tools join both onto the paths they are given.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|rest| !rest.starts_with("UNC")) {
        return Ok(PathBuf::from(rest));
    }
    Ok(path)
}

/// The folder holding this repository and the tools' repositories.
pub fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Where `build` builds the tools: `target/apps` in [`home`], or
/// the folder `AIRSPLICE_TEST_APPS` names. Two computers that share one
/// checkout (a container and its host) each need their own, or each
/// overwrites the other's binaries with ones it cannot run.
fn apps() -> PathBuf {
    std::env::var_os("AIRSPLICE_TEST_APPS").map(PathBuf::from).unwrap_or_else(|| home().join("target/apps"))
}

/// Where `build` puts the tools' binaries.
pub fn default_binaries() -> PathBuf {
    apps().join("release")
}

/// Build every tool from the checkout beside this one, in release, into
/// this repository's target folder (the tools' own are left alone).
pub fn build() -> Result<()> {
    let target = apps();
    for (repo, _) in TOOLS {
        let dir = workspace().join(repo);
        if !dir.join("Cargo.toml").is_file() {
            bail!("{} is not checked out beside this repository", dir.display());
        }
        eprintln!("building {repo}");
        let status = Command::new("cargo").args(["build", "--release", "--locked", "--target-dir"]).arg(&target).current_dir(&dir).status().context("running cargo")?;
        if !status.success() {
            bail!("{repo} did not build");
        }
    }
    Ok(())
}

pub struct Tool {
    /// `lighting`, `player`, `graphics`, `display-player`, `display-graphics`;
    /// with `--screens` also `player-2`, `display-player-2`, `display-player-b`.
    pub name: &'static str,
    /// Its X server, as `DISPLAY` names it.
    pub display: String,
    pub log: PathBuf,
    child: Child,
    /// Its X server, where it has one of its own.
    server: Option<Child>,
    /// Its process, for those watching it across a restart.
    process: Arc<AtomicU32>,
    /// The monitor it shows on, counted from 1; the main one where it
    /// has none of its own.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    monitor: u32,
    /// How to start it again.
    command: Launch,
    /// Times it has been started.
    pub starts: u32,
}

/// What starting a tool takes.
#[derive(Clone)]
struct Launch {
    binary: PathBuf,
    dir: PathBuf,
    env: Vec<(String, std::ffi::OsString)>,
}

impl Launch {
    fn spawn(&self, log: &Path) -> Result<Child> {
        // Added to, so a tool started again does not lose what it said
        // before.
        let out = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let mut command = Command::new(&self.binary);
        if no_bus() {
            command.env_remove("DBUS_SESSION_BUS_ADDRESS");
        }
        command.current_dir(&self.dir).env_remove("WAYLAND_DISPLAY").stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out);
        for (k, v) in &self.env {
            command.env(k, v);
        }
        command.spawn().with_context(|| format!("starting {}", self.binary.display()))
    }
}

impl Tool {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// How it ended, if it has.
    pub fn exited(&mut self) -> Option<String> {
        self.child.try_wait().ok().flatten().map(|s| s.to_string())
    }

    #[cfg(unix)]
    fn signal(&self, signal: libc::c_int) {
        // SAFETY: a signal to a child this process started and still owns.
        unsafe { libc::kill(self.child.id() as i32, signal) };
    }

    /// Stop it dead for `time`, as a computer under heavy load or a
    /// stalled disk would, then let it carry on.
    #[cfg(unix)]
    pub fn freeze(&self, time: Duration) {
        self.signal(libc::SIGSTOP);
        std::thread::sleep(time);
        self.signal(libc::SIGCONT);
    }

    /// Stop it dead for `time`, as a computer under heavy load or a
    /// stalled disk would, then let it carry on. Windows has no signal
    /// for it: the whole process is suspended (see `win`).
    #[cfg(target_os = "windows")]
    pub fn freeze(&self, time: Duration) {
        use std::os::windows::io::AsRawHandle as _;
        crate::win::suspend(self.child.as_raw_handle());
        std::thread::sleep(time);
        crate::win::resume(self.child.as_raw_handle());
    }

    /// Kill it with no warning, as a crash or a pulled plug would, and
    /// start it again on the same screen with what it had kept.
    pub fn restart(&mut self) -> Result<()> {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.child = self.command.spawn(&self.log)?;
        self.process.store(self.child.id(), Ordering::Relaxed);
        self.starts += 1;
        Ok(())
    }

    /// Where to press its keys and read what it shows.
    pub fn screen(&self) -> Result<Screen> {
        #[cfg(target_os = "linux")]
        return Screen::connect(&self.display);
        #[cfg(target_os = "macos")]
        return Ok(Screen::of(self.process.clone(), self.monitor));
        #[cfg(target_os = "windows")]
        return Ok(Screen::of(self.process.clone(), self.monitor));
    }

    fn stop(&mut self) {
        // Ask first, as closing the window would, so it saves what it keeps.
        #[cfg(unix)]
        self.signal(libc::SIGTERM);
        // Windows has no signal that asks: its windows are closed.
        #[cfg(target_os = "windows")]
        crate::win::close(self.child.id());
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && self.child.try_wait().ok().flatten().is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let Some(server) = &mut self.server else { return };
        // Asked, the X server removes its socket; killed, it leaves it.
        #[cfg(unix)]
        // SAFETY: a signal to a child this process started and still owns.
        unsafe { libc::kill(server.id() as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until && server.try_wait().ok().flatten().is_none() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = server.kill();
        let _ = server.wait();
        let _ = std::fs::remove_file(format!("/tmp/.X11-unix/X{}", self.display.trim_start_matches(':')));
    }
}

/// Something the rig runs beside the tools, and the folder its socket is in.
type Helper = Option<(Child, PathBuf)>;

pub struct Rig {
    pub tools: Vec<Tool>,
    /// A session bus of the rig's own, and the folder its socket is in.
    bus: Helper,
    /// A sound server of the rig's own, where there is one to run.
    sound: Helper,
    /// Whether the tools' sound device takes sound at the speed it would
    /// be heard. When it does not, a player's clock runs away with it and
    /// nothing can be said of its pace.
    pub sound_keeps_time: bool,
    /// What keeps the screens lit for as long as the rig stands, where the
    /// computer would otherwise put a screen saver over the tools.
    awake: Option<Child>,
}

/// Keeps the computer and its screens awake until it is killed. A Mac
/// left alone starts its screen saver or sleeps its screens, and from
/// then on the screen saver is what is read off every screen. Windows
/// is asked itself and needs no program kept running: `Rig`'s end lets
/// it sleep again.
fn awake() -> Option<Child> {
    #[cfg(target_os = "windows")]
    crate::win::awake(true);
    if !cfg!(target_os = "macos") {
        return None;
    }
    // As if a key had been pressed, to end a screen saver already up.
    let _ = Command::new("caffeinate").args(["-u", "-t", "2"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    Command::new("caffeinate").arg("-dims").stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
}

/// A sound server with one silent output that takes sound at the speed it
/// would be heard, as a sound card does: PulseAudio and its null sink.
/// With it comes what the tools need in their environment to play into
/// it. None when there is no `pulseaudio` to run (`AIRSPLICE_TEST_PULSEAUDIO`
/// names another, with any options it needs).
#[cfg(target_os = "linux")]
fn sound_server(dir: &Path, folder: &Path) -> Option<(Child, String)> {
    let socket = folder.join("pulse");
    let own = std::env::var("AIRSPLICE_TEST_PULSEAUDIO").unwrap_or_default();
    let mut words = own.split_whitespace();
    let home = dir.join("home").join("sound");
    std::fs::create_dir_all(&home).ok()?;
    let log = dir.join("sound.log");
    let spawned = Command::new(words.next().unwrap_or("pulseaudio"))
        .args(words)
        .args(["-n", "--daemonize=no", "--exit-idle-time=-1", "--use-pid-file=no"])
        .arg(format!("--log-target=file:{}", log.display()))
        .arg("--load=module-null-sink sink_name=rig")
        .arg(format!("--load=module-native-protocol-unix socket={} auth-anonymous=1", socket.display()))
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &home)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("DISPLAY")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let mut child = spawned.ok()?;
    let until = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        if Instant::now() >= until || child.try_wait().ok().flatten().is_some() {
            eprintln!("the sound server did not start; see {}", log.display());
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Some((child, format!("unix:{}", socket.display())))
}

/// `AIRSPLICE_TEST_NO_BUS=1`: the tools get no session bus, to try how they start without one.
fn no_bus() -> bool {
    std::env::var_os("AIRSPLICE_TEST_NO_BUS").is_some_and(|v| v == "1")
}

#[cfg(target_os = "linux")]
/// Start a D-Bus session bus for the tools, as a desktop has: Player
/// offers its media controls on one. None when this session already has a
/// bus, or `dbus-daemon` is not installed.
fn session_bus(dir: &Path) -> Option<(Child, PathBuf, String)> {
    if no_bus() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return None;
    }
    // Short, since a socket's path cannot be long.
    let folder = std::env::temp_dir().join(format!("airsplice-system-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).ok()?;
    let socket = folder.join("bus");
    let config = dir.join("session-bus.conf");
    let text = format!(
        "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\" \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n<busconfig>\n  <type>session</type>\n  <listen>unix:path={}</listen>\n  <policy context=\"default\">\n    <allow send_destination=\"*\" eavesdrop=\"true\"/>\n    <allow eavesdrop=\"true\"/>\n    <allow own=\"*\"/>\n  </policy>\n</busconfig>\n",
        socket.display()
    );
    std::fs::write(&config, text).ok()?;
    let log = std::fs::File::create(dir.join("session-bus.log")).ok()?;
    let spawned = Command::new("dbus-daemon").arg(format!("--config-file={}", config.display())).arg("--nofork").stdin(Stdio::null()).stdout(log.try_clone().ok()?).stderr(log).spawn();
    let Ok(mut child) = spawned else {
        eprintln!("no dbus-daemon: the tools run without a session bus");
        return None;
    };
    let until = Instant::now() + Duration::from_secs(5);
    while !socket.exists() {
        if Instant::now() >= until || child.try_wait().ok().flatten().is_some() {
            eprintln!("the session bus did not start; see {}", dir.join("session-bus.log").display());
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let address = format!("unix:path={}", socket.display());
    Some((child, folder, address))
}

impl Rig {
    pub fn has(&self, name: &str) -> bool {
        self.tools.iter().any(|t| t.name == name)
    }

    pub fn tool(&mut self, name: &str) -> &mut Tool {
        self.tools.iter_mut().find(|t| t.name == name).expect("a tool of the rig")
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        // Lighting first, so nothing is left following a console that has gone.
        for t in self.tools.iter_mut().rev() {
            t.stop();
        }
        if let Some(mut awake) = self.awake.take() {
            let _ = awake.kill();
            let _ = awake.wait();
        }
        #[cfg(target_os = "windows")]
        crate::win::awake(false);
        if let Some((mut bus, folder)) = self.bus.take() {
            let _ = bus.kill();
            let _ = bus.wait();
            let _ = std::fs::remove_dir_all(folder);
        }
        if let Some((mut sound, folder)) = self.sound.take() {
            let _ = sound.kill();
            let _ = sound.wait();
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

fn write_json(path: &Path, v: &serde_json::Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(v)?).with_context(|| format!("writing {}", path.display()))
}

/// What each tool keeps between launches, written as if it had been left
/// with the show open and its connections switched on.
fn seed(show: &Show, config: &Path, name: &str, monitor: &str) -> Result<()> {
    let (w, h) = show.canvas();
    match name {
        "lighting" => {
            write_json(&config.join("airsplice-lighting/remote.json"), &json!({ "osc": true, "osc_port": LIGHTING_OSC }))?;
            write_json(&config.join("airsplice-lighting/working.json"), &json!({ "file": show.path, "show": show.section("lighting"), "dirty": false }))
        }
        "player" | "player-2" => {
            let second = name == "player-2";
            // Player hears what Lighting sends: sACN's first universe is 1,
            // Art-Net's 0.
            let (protocol, universe) = if show.section("lighting")["output"]["protocol"] == "sacn" { ("sacn", 1) } else { ("artnet", 0) };
            let mut session = json!({
                "playlist": show.clips,
                "playlist_file": show.path,
                "autoplay": false,
                "dissolve": false,
                "still_seconds": 0,
                "volume": 1.0,
                "remote": { "osc": true, "osc_port": if second { PLAYER_2_OSC } else { 8000 }, "dmx": true, "dmx_protocol": protocol, "dmx_universe": universe, "dmx_address": if second { 11 } else { 1 }, "dmx_wide_clip": false, "dmx_control": true, "dmx_intensity": true, "dmx_volume": true },
                "sharing": { "omt": true, "width": w, "height": h },
            });
            // `AIRSPLICE_TEST_UPSCALING=1`: Player upscales video drawn larger
            // than it is, which is off unless a user switches it on.
            if std::env::var_os("AIRSPLICE_TEST_UPSCALING").is_some_and(|v| v == "1") {
                session["upscaling"] = json!(true);
            }
            if second {
                // The name the playlist shares under; the first Player has none.
                session["playlist_name"] = json!(PLAYER_2);
            }
            write_json(&config.join("airsplice-player/session.json"), &session)
        }
        "graphics" => {
            write_json(&config.join("airsplice-graphics/working.json"), &json!({ "file": show.path, "project": show.section("graphics"), "dirty": false }))?;
            write_json(&config.join("airsplice-graphics/settings.json"), &json!({ "omt": true, "name": "Airsplice Graphics", "osc": true, "osc_port": 8100 }))
        }
        "display-player" | "display-graphics" | "display-player-2" | "display-player-b" => {
            let source = airsplice_omt::source_name(match name {
                "display-graphics" => "Airsplice Graphics",
                "display-player-2" => PLAYER_2,
                _ => PLAYER,
            });
            write_json(&config.join("airsplice-display/session.json"), &json!({ "routes": { monitor: format!("omt:{source}") }, "outputs_on": true, "file": show.path }))
        }
        _ => bail!("no tool called {name}"),
    }
}

#[cfg(target_os = "linux")]
/// Start an X server with nothing on it, on the first free number from
/// `from`.
fn x_server(from: u32, size: (u32, u32), log: &Path) -> Result<(Child, String, u32)> {
    for n in from..from + 200 {
        if Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() || Path::new(&format!("/tmp/.X{n}-lock")).exists() {
            continue;
        }
        let out = std::fs::File::create(log)?;
        // An Xvfb somewhere else, or one that needs options of its own.
        let own = std::env::var("AIRSPLICE_TEST_XVFB").unwrap_or_default();
        let mut words = own.split_whitespace();
        let mut child = Command::new(words.next().unwrap_or("Xvfb"))
            .arg(format!(":{n}"))
            .args(words)
            .args(["-screen", "0", &format!("{}x{}x24", size.0, size.1), "-nolisten", "tcp", "-noreset"])
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out)
            .spawn()
            .context("starting Xvfb (is it installed?)")?;
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() {
                return Ok((child, format!(":{n}"), n));
            }
            if child.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    bail!("could not start an X server; see {}", log.display())
}

/// A tool to start: its name in the rig, its binary, and on a Mac the
/// monitor it gets, counted from 1, with the id the tools know it by.
struct Place {
    name: &'static str,
    binary: &'static str,
    monitor: u32,
    id: String,
}

/// The tools to start, senders first and the console last; with `screens`
/// a second Player and two more Displays.
#[cfg(target_os = "linux")]
fn places(screens: bool) -> Result<Vec<Place>> {
    // The id GPUI gives the one monitor of an X server.
    let place = |name, binary| Place { name, binary, monitor: 1, id: "00000000-0000-0000-0000-000000000000".into() };
    let mut places = vec![place("player", "airsplice-player")];
    if screens {
        places.push(place("player-2", "airsplice-player"));
    }
    places.extend([place("graphics", "airsplice-graphics"), place("display-player", "airsplice-display"), place("display-graphics", "airsplice-display")]);
    if screens {
        places.extend([place("display-player-2", "airsplice-display"), place("display-player-b", "airsplice-display")]);
    }
    places.push(place("lighting", "airsplice-lighting"));
    Ok(places)
}

/// Which Display gets which monitor (counted from 0, the main one) where
/// a Display takes a whole monitor. The monitors beyond the main one go
/// in order to Player's Display, Graphics', and with `screens` the second
/// Player's and a second for the first Player. With `main`
/// (`AIRSPLICE_TEST_DISPLAY=main`) the main monitor is given too, to the
/// first Display left without one: Player's on a computer with one
/// monitor, Graphics' with two. The desktop is covered for the run.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn displays(monitors: usize, main: bool, screens: bool) -> Vec<(&'static str, usize)> {
    let names: &[&str] = if screens { &["display-player", "display-graphics", "display-player-2", "display-player-b"] } else { &["display-player", "display-graphics"] };
    let free = (1..monitors).chain(main.then_some(0));
    names.iter().copied().zip(free).collect()
}

/// On a Mac a Display takes a whole monitor: see [`displays`].
#[cfg(target_os = "macos")]
fn places(screens: bool) -> Result<Vec<Place>> {
    let monitors = crate::mac::monitors();
    let place = |name, binary, monitor: usize| Place { name, binary, monitor: monitor as u32 + 1, id: monitors.get(monitor).and_then(|m| crate::mac::uuid(*m)).unwrap_or_default() };
    let mut places = vec![place("player", "airsplice-player", 0)];
    if screens {
        places.push(place("player-2", "airsplice-player", 0));
    }
    places.push(place("graphics", "airsplice-graphics", 0));
    let main = std::env::var_os("AIRSPLICE_TEST_DISPLAY").is_some_and(|v| v == "main");
    for (name, monitor) in displays(monitors.len(), main, screens) {
        places.push(place(name, "airsplice-display", monitor));
    }
    places.push(place("lighting", "airsplice-lighting", 0));
    Ok(places)
}

/// On Windows as on a Mac: see [`displays`].
#[cfg(target_os = "windows")]
fn places(screens: bool) -> Result<Vec<Place>> {
    let monitors = crate::win::monitors();
    let place = |name, binary, monitor: usize| Place { name, binary, monitor: monitor as u32 + 1, id: monitors.get(monitor).map(crate::win::Monitor::id).unwrap_or_default() };
    let mut places = vec![place("player", "airsplice-player", 0)];
    if screens {
        places.push(place("player-2", "airsplice-player", 0));
    }
    places.push(place("graphics", "airsplice-graphics", 0));
    let main = std::env::var_os("AIRSPLICE_TEST_DISPLAY").is_some_and(|v| v == "main");
    for (name, monitor) in displays(monitors.len(), main, screens) {
        places.push(place(name, "airsplice-display", monitor));
    }
    places.push(place("lighting", "airsplice-lighting", 0));
    Ok(places)
}

impl Rig {
    /// Start every tool with `show` open, keeping all they write under
    /// `dir`; with `screens` a second Player and two more Displays too.
    pub fn start(show: &Show, binaries: &Path, dir: &Path, screens: bool) -> Result<Rig> {
        for (_, binary) in TOOLS {
            if !binaries.join(file(binary)).is_file() {
                bail!("{} is not built: run `cargo run --release -- build` first, or pass --binaries", binaries.join(file(binary)).display());
            }
        }
        let places = places(screens)?;
        let mut common: Vec<(String, std::ffi::OsString)> = vec![("RUST_BACKTRACE".into(), "1".into())];
        if std::env::var_os("RUST_LOG").is_none() {
            // With what Player is told to do by remote, so a clip that did not
            // play can be told from a command that never came.
            common.push(("RUST_LOG".into(), "warn,airsplice_player::remote=info".into()));
        }
        #[cfg(target_os = "linux")]
        let (bus, sound) = {
            // A silent sound device, so nothing needs sound hardware. The
            // one worth having takes sound at the speed it would be heard,
            // as a card does: a player keeps time by how much its device
            // has taken. ALSA's own `null` takes all it is given at once,
            // and is what is left where there is no sound server to run.
            let own = std::env::var_os("AIRSPLICE_TEST_SOUND").is_some_and(|v| v == "system");
            // Short, since a socket's path cannot be long.
            let sockets = std::env::temp_dir().join(format!("airsplice-system-test-{}-sound", std::process::id()));
            std::fs::create_dir_all(&sockets)?;
            let sound = if own { None } else { sound_server(dir, &sockets) };
            if sound.is_none() {
                let _ = std::fs::remove_dir_all(&sockets);
            }
            let asound = dir.join("asound.conf");
            let base = std::env::var_os("ALSA_CONFIG_DIR").map_or_else(|| PathBuf::from("/usr/share/alsa"), PathBuf::from).join("alsa.conf");
            let include = if base.is_file() { format!("<{}>\n", base.display()) } else { String::new() };
            let device = if sound.is_some() { "pcm.!default { type pulse }\nctl.!default { type pulse }\n" } else { "pcm.!default { type null }\n" };
            std::fs::write(&asound, format!("{include}{device}"))?;
            if !own {
                common.push(("ALSA_CONFIG_PATH".into(), asound.into()));
            }
            let sound = sound.map(|(child, server)| {
                common.push(("PULSE_SERVER".into(), server.into()));
                (child, sockets)
            });
            let runtime = dir.join("runtime");
            std::fs::create_dir_all(&runtime)?;
            common.push(("XDG_RUNTIME_DIR".into(), runtime.into()));
            common.push(("GPUI_X11_SCALE_FACTOR".into(), "1".into()));
            let bus = match session_bus(dir) {
                Some((child, folder, address)) => {
                    common.push(("DBUS_SESSION_BUS_ADDRESS".into(), address.into()));
                    Some((child, folder))
                }
                None => None,
            };
            (bus, sound)
        };
        #[cfg(target_os = "macos")]
        let (bus, sound): (Helper, Helper) = (None, None);
        // Windows has neither to run: the tools play into its own sound.
        #[cfg(target_os = "windows")]
        let (bus, sound): (Helper, Helper) = (None, None);
        // A computer's own sound keeps time, and so does a Mac's.
        let sound_keeps_time = sound.is_some() || cfg!(any(target_os = "macos", target_os = "windows")) || std::env::var_os("AIRSPLICE_TEST_SOUND").is_some_and(|v| v == "system");
        let mut rig = Rig { tools: Vec::new(), bus, sound, sound_keeps_time, awake: awake() };
        #[cfg(target_os = "linux")]
        let mut next = 90;
        for Place { name, binary, monitor, id } in places {
            let home = dir.join("home").join(name);
            // Where each tool looks for what it keeps, under a home of
            // its own.
            let config = if cfg!(target_os = "macos") {
                home.join("Library/Application Support")
            } else if cfg!(target_os = "windows") {
                home.join("AppData").join("Roaming")
            } else {
                home.join(".config")
            };
            seed(show, &config, name, &id)?;
            let log = dir.join(format!("{name}.log"));
            let mut env = common.clone();
            env.push(("HOME".into(), home.clone().into()));
            #[cfg(target_os = "linux")]
            let (server, display) = {
                // The screen is the size of the show's pictures, so
                // Display shows them one pixel for one.
                let (server, display, n) = x_server(next, show.canvas(), &dir.join(format!("{name}.xvfb.log")))?;
                next = n + 1;
                env.push(("DISPLAY".into(), display.clone().into()));
                env.push(("XDG_CONFIG_HOME".into(), config.clone().into()));
                env.push(("XDG_DATA_HOME".into(), home.join(".local/share").into()));
                env.push(("XDG_CACHE_HOME".into(), home.join(".cache").into()));
                (Some(server), display)
            };
            #[cfg(target_os = "macos")]
            let (server, display) = (None, String::new());
            #[cfg(target_os = "windows")]
            let (server, display) = {
                // Windows says where a user's settings folder is without
                // looking at the environment, so the tools are told where
                // to keep theirs (airsplice-file's `config_dir`). The
                // user's own folders are left where they are, since
                // Windows itself keeps things in them (fonts, caches).
                env.push(("AIRSPLICE_CONFIG_DIR".into(), config.clone().into()));
                (None, String::new())
            };
            let command = Launch { binary: binaries.join(file(binary)), dir: dir.to_path_buf(), env };
            let child = command.spawn(&log)?;
            let process = Arc::new(AtomicU32::new(child.id()));
            rig.tools.push(Tool { name, display, log, child, server, process, monitor, command, starts: 1 });
        }
        Ok(rig)
    }
}

#[cfg(test)]
mod dmx_tests {
    use super::*;

    #[test]
    fn displays_take_the_monitors_beyond_the_main_one_and_it_too_when_asked() {
        assert!(displays(1, false, false).is_empty());
        assert_eq!(displays(1, true, false), [("display-player", 0)]);
        assert_eq!(displays(2, false, false), [("display-player", 1)]);
        assert_eq!(displays(2, true, false), [("display-player", 1), ("display-graphics", 0)]);
        assert_eq!(displays(3, true, false), [("display-player", 1), ("display-graphics", 2)]);
        assert_eq!(displays(5, false, true), [("display-player", 1), ("display-graphics", 2), ("display-player-2", 3), ("display-player-b", 4)]);
    }

    #[test]
    fn a_show_that_broadcasts_art_net_is_made_to_keep_it_here() {
        let show = "lighting:\n  output:\n    protocol: artnet\n    osc_port: 8100\n";
        assert_eq!(dmx_kept_here(show).unwrap(), "lighting:\n  output:\n    protocol: artnet\n    dmx_host: 127.255.255.255\n    osc_port: 8100\n");
        // One that says where its DMX goes, or sends sACN, is left alone.
        assert_eq!(dmx_kept_here("output:\n  protocol: artnet\n  dmx_host: 10.0.0.2\n"), None);
        assert_eq!(dmx_kept_here("output:\n  protocol: sacn\n"), None);
    }
}
