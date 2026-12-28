//! A festival day, made to measure: act after act, each a changeover and
//! then a set of ten songs. A song is four looks and two bursts of cues
//! that follow each other faster than they fade. The rig is real fixtures
//! from the console's own library: moving washes, LED pars and pixel
//! tubes, universe after universe of them, every one with colour, and the
//! washes with position. The screens run a long film through each set, a
//! different codec for each act. Eleven hours of it is ten acts and more
//! than two thousand cues. Written as an `.airsplice` file like any other
//! show.

use std::path::{Path, PathBuf};
use std::process::Command;

use airsplice_fixture::{Address, Attribute, Control, FixtureType, Mode};
use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};

use crate::day::{Graphics, graphics, still};
use crate::heavy::{clip, yaml};

/// How long and how big.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// The show's length.
    pub hours: f64,
    /// Universes of fixtures, each full.
    pub universes: u16,
    /// The size of every picture.
    pub size: (u32, u32),
    /// How long each film is, in seconds.
    pub film: f64,
    /// The lights over sACN, not Art-Net.
    pub sacn: bool,
    /// A second Player, as channel 51 at address 11, playing the next
    /// act's film beside the first.
    pub screens: bool,
    /// The only codecs to make films in, as [`codecs`] reads them; 0 for
    /// every one this computer plays.
    pub codecs: u8,
}

/// The codecs a film can be made in, in the order of their bits.
pub const CODECS: [&str; 5] = ["h264", "av1", "vp8", "hevc", "vp9"];

/// `h264,hevc` as the bits of [`Plan::codecs`].
pub fn codecs(text: &str) -> Result<u8> {
    let mut bits = 0;
    for name in text.split(',') {
        let at = CODECS.iter().position(|c| *c == name.trim()).with_context(|| format!("no codec called {name}: there are {}", CODECS.join(", ")))?;
        bits |= 1 << at;
    }
    Ok(bits)
}

/// Whether this computer is a Raspberry Pi, which decodes HEVC in
/// hardware.
fn raspberry_pi() -> bool {
    std::fs::read_to_string("/proc/device-tree/model").is_ok_and(|model| model.starts_with("Raspberry Pi"))
}

/// What of a fixture a cue sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attr {
    Dim,
    Red,
    Green,
    Blue,
    White,
    Pan,
    Tilt,
}

const ATTRS: [Attr; 7] = [Attr::Dim, Attr::Red, Attr::Green, Attr::Blue, Attr::White, Attr::Pan, Attr::Tilt];

impl Attr {
    fn attribute(self) -> Attribute {
        match self {
            Attr::Dim => Attribute::Intensity,
            Attr::Red => Attribute::Red,
            Attr::Green => Attribute::Green,
            Attr::Blue => Attribute::Blue,
            Attr::White => Attribute::White,
            Attr::Pan => Attribute::Pan,
            Attr::Tilt => Attribute::Tilt,
        }
    }
}

/// The fixtures, as the Open Fixture Library has them: a moving wash with
/// 16-bit pan and tilt, an RGBW par, and a tube of 32 RGB pixels.
const MAKES: [(&str, &str, &str); 3] = [("ofl/martin/rush-mh-2-wash", "Standard", "Wash"), ("ofl/cameo/zenit-w600", "10-channel 8bit", "Par"), ("ofl/astera/fp3-hyperion-tube", "41: RGB.RGB. 32pix", "Tube")];
const MOVER: usize = 0;
const PAR: usize = 1;
const TUBE: usize = 2;

/// The rig's groups: the washes in four, the pars in two, the tubes.
const GROUPS: [&str; 7] = ["Wash L", "Wash R", "Beam L", "Beam R", "Par front", "Par back", "Tubes"];
const WASH_L: usize = 0;
const WASH_R: usize = 1;
const BEAM_L: usize = 2;
const BEAM_R: usize = 3;
const PAR_FRONT: usize = 4;
const PAR_BACK: usize = 5;
const TUBES: usize = 6;
const MOVERS: [usize; 4] = [WASH_L, WASH_R, BEAM_L, BEAM_R];
const PARS: [usize; 2] = [PAR_FRONT, PAR_BACK];

/// Songs in a set, and cues that follow in a burst (before the one it
/// rests on).
const SONGS: usize = 10;
const BURST: usize = 8;

const ACTS: [&str; 12] = [
    "The Night Buses", "Paper Lanterns", "Salt Marsh", "Low Tide Choir", "Ferrous", "Small Hours", "Lido", "Northern Line", "Glasshouse", "Kite Season", "Harbour Lights", "Last Train Home",
];

/// A song's colours: red, green and blue, 0 to 1.
const COLORS: [(f64, f64, f64); 8] = [(1.0, 0.0, 0.0), (1.0, 0.6, 0.0), (0.0, 0.8, 0.9), (0.9, 0.0, 0.8), (0.0, 0.2, 1.0), (0.0, 0.9, 0.2), (1.0, 1.0, 0.9), (0.6, 0.9, 0.0)];

const HOLDING: &str = "#404080";

/// A fixture type and the mode of it the rig uses.
struct Make {
    kind: FixtureType,
    mode: Mode,
}

impl Make {
    /// The controls that set `attr`: one, or a tube's 32, or none.
    fn controls(&self, attr: Attr) -> impl Iterator<Item = &Control> {
        self.mode.controls.iter().filter(move |c| c.attribute == attr.attribute())
    }

    /// Has no dimmer of its own: the console gives it an "Intensity" and
    /// scales its colours by it, from nothing until a cue sets it.
    fn dimmed_by_colors(&self) -> bool {
        self.controls(Attr::Dim).next().is_none()
    }
}

/// The three makes, from the console's library.
fn makes() -> Result<Vec<Make>> {
    let library = airsplice_fixture::library::ofl();
    MAKES
        .iter()
        .map(|(key, mode, _)| {
            let kind = library.iter().find(|t| t.key == *key).with_context(|| format!("the fixture library has no {key}"))?.clone();
            let mode = kind.mode(mode).with_context(|| format!("{key} has no mode called {mode}"))?.clone();
            Ok(Make { kind, mode })
        })
        .collect()
}

struct Fixture {
    channel: u32,
    universe: u16,
    address: u16,
    make: usize,
    group: usize,
}

/// The rig: of every four universes two are washes, one pars and one
/// tubes, each as full as it goes. Universe 1 starts at 101, clear of the
/// Players' channels.
fn rig(universes: u16, makes: &[Make]) -> Vec<Fixture> {
    let mut out = Vec::new();
    for universe in 1..=universes.max(1) {
        let make = match (universe - 1) % 4 {
            1 => PAR,
            2 => TUBE,
            _ => MOVER,
        };
        let footprint = makes[make].mode.footprint().max(1);
        let first = if universe == 1 { 101 } else { 1 };
        for i in 0..(513 - first) / footprint {
            let group = match make {
                PAR => PARS[i as usize % 2],
                TUBE => TUBES,
                _ => MOVERS[i as usize % 4],
            };
            out.push(Fixture { channel: universe as u32 * 1000 + i as u32 + 1, universe, address: first + i * footprint, make, group });
        }
    }
    out
}

/// Acts in a day of `hours`: one every 65 minutes or so.
pub fn acts(hours: f64) -> usize {
    (((hours * 60.0 - 5.0) / 65.0).round() as usize).clamp(1, 40)
}

/// How long a film has to be to last a set without looping, at `speed`,
/// up to an hour.
pub fn film_seconds(hours: f64, speed: f64) -> f64 {
    let set = 45.0 * 60.0 * (hours * 60.0 / (acts(hours) as f64 * 65.0 + 5.0));
    (set / speed.max(1.0) + 60.0).min(3600.0).ceil()
}

/// A film to make: its file name, codec options for ffmpeg, and size.
struct Film {
    name: String,
    size: (u32, u32),
    video: Vec<&'static str>,
    audio: Vec<&'static str>,
}

/// The films: one for each codec Player plays here, at the canvas size,
/// and one in 4K when the canvas is 1080p or more.
fn films(plan: Plan) -> Vec<Film> {
    let secs = plan.film as u64;
    let film = |codec: &str, ext: &str, size: (u32, u32), video: &[&'static str], audio: &[&'static str]| Film { name: format!("set-{codec}-{}x{}-{secs}s.{ext}", size.0, size.1), size, video: video.to_vec(), audio: audio.to_vec() };
    let aac: &[&str] = &["-c:a", "aac", "-b:a", "128k"];
    let opus: &[&str] = &["-c:a", "libopus", "-b:a", "96k"];
    let asked = |codec: &str| CODECS.iter().position(|c| *c == codec).is_some_and(|at| plan.codecs & (1 << at) != 0);
    // Without codecs named: those every computer decodes itself, and
    // those this one has hardware for (a Mac both, a Raspberry Pi HEVC).
    let wanted = |codec: &str| match (plan.codecs, codec) {
        (0, "hevc") => cfg!(target_os = "macos") || raspberry_pi(),
        (0, "vp9") => cfg!(target_os = "macos"),
        (0, _) => true,
        _ => asked(codec),
    };
    let mut out = Vec::new();
    if wanted("h264") {
        out.push(film("h264", "mp4", plan.size, &["-c:v", "libx264", "-preset", "ultrafast", "-b:v", "8M", "-g", "60", "-movflags", "+faststart"], aac));
    }
    if wanted("av1") {
        out.push(film("av1", "mkv", plan.size, &["-c:v", "libsvtav1", "-preset", "12", "-b:v", "4M", "-g", "60"], opus));
    }
    if wanted("vp8") {
        out.push(film("vp8", "webm", plan.size, &["-c:v", "libvpx", "-deadline", "realtime", "-cpu-used", "8", "-b:v", "6M", "-g", "60"], &["-c:a", "libvorbis", "-b:a", "128k"]));
    }
    if wanted("hevc") {
        out.push(film("hevc", "mp4", plan.size, &["-c:v", "libx265", "-preset", "ultrafast", "-b:v", "6M", "-g", "60", "-tag:v", "hvc1", "-movflags", "+faststart"], aac));
    }
    if wanted("vp9") {
        out.push(film("vp9", "webm", plan.size, &["-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-row-mt", "1", "-b:v", "5M", "-g", "60"], opus));
    }
    // 4K only where the codecs are left to the computer.
    if plan.size.0 >= 1920 && plan.codecs == 0 {
        out.push(film("h264", "mp4", (3840, 2160), &["-c:v", "libx264", "-preset", "ultrafast", "-b:v", "30M", "-g", "60", "-movflags", "+faststart"], aac));
    }
    out
}

/// Make `film` in `cache` unless it is there already: a moving test
/// pattern with a tone, `seconds` long. Its colours turn round the wheel
/// every six seconds, so every part of the picture keeps changing, the
/// middle the test watches included.
fn make_film(film: &Film, seconds: f64, cache: &Path) -> Result<PathBuf> {
    let path = cache.join(&film.name);
    if path.is_file() {
        return Ok(path);
    }
    std::fs::create_dir_all(cache)?;
    let ffmpeg = std::env::var("AIRSPLICE_TEST_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
    eprintln!("making {} ({} of film; kept in {} for next time)", film.name, crate::report::clock(seconds), cache.display());
    // Written under another name, so a run that is stopped leaves no half
    // a film to be taken for a whole one.
    let part = cache.join(format!("part-{}", film.name));
    let status = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=size={}x{}:rate=30:duration={seconds}", film.size.0, film.size.1))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:sample_rate=48000:duration={seconds}"))
        .args(["-vf", "hue=h=60*t", "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv", "-ac", "2"])
        .args(&film.video)
        .args(&film.audio)
        .arg(&part)
        .status()
        .with_context(|| format!("starting {ffmpeg} to make the films (is ffmpeg installed? AIRSPLICE_TEST_FFMPEG names another)"))?;
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        bail!("ffmpeg could not make {}", film.name);
    }
    std::fs::rename(&part, &path)?;
    Ok(path)
}

/// What Player's picture should be.
#[derive(Clone, Copy)]
enum Picture {
    Slide(&'static str),
    Film,
    Black,
}

/// What Graphics should have on: the strap, the clock, the ticker.
#[derive(Clone, Copy)]
struct Air(bool, bool, bool);

/// The day being written: its cues and steps so far, and where every
/// group and Player stand, so each cue moves only what changes.
struct Writer<'a> {
    makes: &'a [Make],
    rig: &'a [Fixture],
    scale: f64,
    /// Each group's levels, by `ATTRS`; none until a cue has set it.
    levels: [[Option<f64>; 7]; 7],
    /// What the next cue moves, by channel.
    moves: Map<String, Value>,
    /// Each Player's channels as sent: clip, control, intensity, volume.
    /// The second is used only with `screens`.
    player: [[u8; 4]; 2],
    set: [Map<String, Value>; 2],
    screens: bool,
    points: &'a [Value; 6],
    cues: Vec<Value>,
    steps: Vec<Value>,
}

impl Writer<'_> {
    /// Move `group` in the next cue: only what is not already there.
    fn group(&mut self, group: usize, to: &[(Attr, f64)]) {
        for (attr, level) in to {
            let slot = &mut self.levels[group][ATTRS.iter().position(|a| a == attr).unwrap_or(0)];
            if *slot == Some(*level) {
                continue;
            }
            *slot = Some(*level);
            for f in self.rig.iter().filter(|f| f.group == group) {
                let make = &self.makes[f.make];
                let names = make.controls(*attr).map(|c| c.name.as_str()).chain((*attr == Attr::Dim && make.dimmed_by_colors()).then_some("Intensity"));
                for name in names {
                    let entry = self.moves.entry(f.channel.to_string()).or_insert_with(|| json!({}));
                    entry[name] = json!(level);
                }
            }
        }
    }

    fn groups(&mut self, groups: &[usize], to: &[(Attr, f64)]) {
        for g in groups {
            self.group(*g, to);
        }
    }

    /// Player `which` (0 the first, 1 the second) to playlist entry `n`,
    /// looping if it is a film. The second is left alone without `screens`.
    fn clip(&mut self, which: usize, n: u32, film: bool) {
        if which > 0 && !self.screens {
            return;
        }
        for (i, name, value, level) in [(0, "Clip", n as u8, clip(n)), (1, "Control", if film { 70 } else { 0 }, if film { 0.2745 } else { 0.0 }), (2, "Intensity", 255, 1.0)] {
            if self.player[which][i] != value {
                self.player[which][i] = value;
                self.set[which].insert(name.into(), json!(level));
            }
        }
    }

    /// A cue of what has been moved since the last, in `fade` seconds,
    /// sending `osc` (Graphics' addresses, without their prefix); its
    /// number.
    fn cue(&mut self, label: &str, fade: f64, follow: Option<f64>, osc: &[&str]) -> u32 {
        let mut moves = std::mem::take(&mut self.moves);
        for (which, channel) in [(0, "50"), (1, "51")] {
            if !self.set[which].is_empty() {
                moves.insert(channel.into(), Value::Object(std::mem::take(&mut self.set[which])));
            }
        }
        let number = self.cues.len() as u32 + 1;
        let mut cue = json!({ "number": number, "label": label, "fade": fade, "moves": moves });
        if let Some(f) = follow {
            cue["follow"] = json!(f);
        }
        if !osc.is_empty() {
            cue["osc"] = json!(osc.iter().map(|p| format!("/airsplice/graphics/{p}")).collect::<Vec<_>>().join(";"));
        }
        self.cues.push(cue);
        number
    }

    /// The slot and byte `attr` of `fixture` should be at: its coarse
    /// channel, as the console works it out.
    fn byte(&self, fixture: &Fixture, attr: Attr) -> Option<(String, u8)> {
        let mut level = self.levels[fixture.group][ATTRS.iter().position(|a| *a == attr)?]?;
        let control = self.makes[fixture.make].controls(attr).next()?;
        if self.makes[fixture.make].dimmed_by_colors() {
            // As the console does it: in single precision, then to a
            // millionth.
            let scaled = level as f32 * self.levels[fixture.group][0].unwrap_or(0.0) as f32;
            level = (scaled as f64 * 1e6).round() / 1e6;
        }
        let Address::Dmx(channels) = &control.address else { return None };
        let step = control.step(level) >> (8 * channels.len().saturating_sub(1));
        let address = fixture.address + channels.first()? - 1;
        Some((if fixture.universe == 1 { address.to_string() } else { format!("{}/{address}", fixture.universe) }, step as u8))
    }

    /// What a step expects once the cues so far have run: of each group,
    /// its first and last fixture's level, red, white and pan.
    fn expect(&self, picture: Picture, air: Air) -> Value {
        let mut dmx = Map::new();
        for group in 0..GROUPS.len() {
            let mut of = self.rig.iter().filter(|f| f.group == group);
            let (first, last) = (of.next(), of.next_back());
            for fixture in [first, last].into_iter().flatten() {
                for attr in [Attr::Dim, Attr::Red, Attr::White, Attr::Pan] {
                    if let Some((slot, byte)) = self.byte(fixture, attr) {
                        dmx.insert(slot, json!(byte));
                    }
                }
            }
        }
        for (i, v) in self.player[0].iter().enumerate() {
            dmx.insert((i + 1).to_string(), json!(v));
        }
        if self.screens {
            for (i, v) in self.player[1].iter().enumerate() {
                dmx.insert((i + 11).to_string(), json!(v));
            }
        }
        let player = match picture {
            Picture::Slide(color) => json!({ "color": color }),
            Picture::Film => json!({ "playing": true, "sound": true }),
            Picture::Black => json!({ "black": true }),
        };
        let graphics: Vec<&Value> = [(air.0, 0), (air.1, 2), (air.2, 4)].into_iter().map(|(on, i)| &self.points[if on { i } else { i + 1 }]).collect();
        // Both Players show the same kind of picture; they differ in which film.
        if self.screens {
            return json!({ "dmx": dmx, "player": player, "player2": player, "graphics": graphics });
        }
        json!({ "dmx": dmx, "player": player, "graphics": graphics })
    }

    /// A step that goes to `cue`, waits up to `within` seconds for what
    /// the cues so far come to, then holds for `hold` seconds of the show.
    fn step(&mut self, name: &str, cue: u32, within: f64, hold: f64, picture: Picture, air: Air) {
        let expect = self.expect(picture, air);
        self.steps.push(json!({ "name": name, "press": "go", "cue": cue, "within": within, "hold": hold * self.scale, "expect": expect }));
    }

    /// Time the fade the last step starts, on the first fixture of
    /// `group`'s level.
    fn timed(&mut self, group: usize, seconds: f64) {
        let Some((slot, to)) = self.rig.iter().find(|f| f.group == group).and_then(|f| self.byte(f, Attr::Dim)) else { return };
        if let Some(step) = self.steps.last_mut() {
            step["fade"] = json!({ "slot": slot, "to": to, "seconds": seconds });
        }
    }

    /// A burst: `BURST` cues that follow each other, `groups` flashing in
    /// turn, and one to rest on. The rest alone moves the groups' white,
    /// so nothing on the way there can be taken for it. The first cue's
    /// number.
    fn burst(&mut self, label: &str, groups: [usize; 2], rest: f64, osc: &[&str]) -> u32 {
        let first = self.cues.len() as u32 + 1;
        for n in 0..BURST {
            let (a, b) = if n % 2 == 0 { (1.0, 0.15) } else { (0.15, 1.0) };
            self.group(groups[0], &[(Attr::Dim, a)]);
            self.group(groups[1], &[(Attr::Dim, b)]);
            self.cue(&format!("{label} {}", n + 1), 0.2, Some(0.4), &[]);
        }
        let white = if self.levels[groups[0]][4] == Some(0.2) { 0.5 } else { 0.2 };
        self.groups(&groups, &[(Attr::Dim, rest), (Attr::White, white)]);
        self.cue(&format!("{label} rest"), 0.3, None, osc);
        first
    }
}

fn write_show(plan: Plan, scale: f64, makes: &[Make], film_names: &[String]) -> (Vec<Value>, Vec<Value>, Graphics) {
    let count = acts(plan.hours);
    let names: Vec<String> = (0..count).map(|n| if n < ACTS.len() { ACTS[n].to_string() } else { format!("{} {}", ACTS[n % ACTS.len()], n / ACTS.len() + 1) }).collect();
    let gfx = graphics(plan.size.0, &names, "Bars are open by the east gate\nLost property is at the info tent\nThe last bus leaves at midnight");
    let rig = rig(plan.universes, makes);
    let mut w = Writer { makes, rig: &rig, scale, levels: [[None; 7]; 7], moves: Map::new(), player: [[0, 0, 0, 255]; 2], set: [Map::new(), Map::new()], screens: plan.screens, points: &gfx.points, cues: Vec::new(), steps: Vec::new() };
    let everything = [WASH_L, WASH_R, BEAM_L, BEAM_R, PAR_FRONT, PAR_BACK, TUBES];

    for act in 0..count {
        // The changeover: work light, the next act's name up, the ticker.
        let next = format!("take/{}", act + 3);
        w.groups(&MOVERS, &[(Attr::Dim, 0.0), (Attr::Red, 1.0), (Attr::Green, 1.0), (Attr::Blue, 1.0), (Attr::White, 0.0), (Attr::Pan, 0.5), (Attr::Tilt, 0.5)]);
        w.groups(&PARS, &[(Attr::Dim, 0.5), (Attr::Red, 1.0), (Attr::Green, 0.7), (Attr::Blue, 0.4), (Attr::White, 0.0)]);
        w.group(TUBES, &[(Attr::Dim, 1.0), (Attr::Red, 0.0), (Attr::Green, 0.0), (Attr::Blue, 0.3)]);
        w.clip(0, 1, false);
        w.clip(1, 1, false);
        let c = w.cue(&format!("{}: changeover", names[act]), 5.0, None, &["out/2", "take/2", &next]);
        w.step("Changeover", c, 20.0, 540.0, Picture::Slide(HOLDING), Air(true, false, true));
        w.steps.push(json!({ "name": "Save in every tool, mid-show", "press": "save", "within": 10 }));
        w.group(WASH_L, &[(Attr::Dim, 0.3)]);
        let c = w.cue(&format!("{}: line check", names[act]), 2.0, None, &[]);
        w.step("Line check", c, 15.0, 540.0, Picture::Slide(HOLDING), Air(true, false, true));
        w.groups(&everything, &[(Attr::Dim, 0.0)]);
        w.group(PAR_FRONT, &[(Attr::Dim, 0.05)]);
        w.group(TUBES, &[(Attr::Blue, 0.0)]);
        let c = w.cue(&format!("{}: stand by", names[act]), 3.0, None, &["out"]);
        w.step("Stand by", c, 15.0, 120.0, Picture::Slide(HOLDING), Air(false, false, false));
        if let Some(step) = w.steps.last_mut() {
            step["clears_graphics"] = json!(true);
        }

        // The set, with this act's film on the screens throughout.
        let mut air = Air(true, true, false);
        w.clip(0, 2 + (act % film_names.len()) as u32, true);
        // The second Player is a film ahead, so the two always differ.
        w.clip(1, 2 + ((act + 1) % film_names.len()) as u32, true);
        for song in 0..SONGS {
            let color = |n: usize| COLORS[(act * 3 + song + n) % COLORS.len()];
            let (pan, tilt) = (0.2 + 0.1 * (song % 5) as f64, 0.3 + 0.1 * (song % 3) as f64);
            let label = |part: &str| format!("{}, song {}: {part}", names[act], song + 1);

            let (r, g, b) = color(0);
            w.groups(&MOVERS, &[(Attr::Dim, 0.9), (Attr::Red, r), (Attr::Green, g), (Attr::Blue, b)]);
            w.groups(&[BEAM_L, BEAM_R], &[(Attr::Pan, pan), (Attr::Tilt, tilt)]);
            w.groups(&PARS, &[(Attr::Dim, 0.8), (Attr::Red, r), (Attr::Green, g), (Attr::Blue, b)]);
            w.group(TUBES, &[(Attr::Dim, 1.0)]);
            let opening = [next.as_str(), "take/1"];
            let c = w.cue(&label("verse"), 2.0, None, if song == 0 { &opening[..] } else { &[] });
            w.step("Verse", c, 15.0, 60.0, Picture::Film, air);
            w.timed(PAR_FRONT, 2.0);

            let c = w.burst(&label("build"), [WASH_L, WASH_R], 0.8, if song == 0 { &["out/1"][..] } else { &[] });
            air = Air(false, true, false);
            w.step("Build, eight follows", c, 18.0, 30.0, Picture::Film, air);

            let (r, g, b) = color(1);
            w.groups(&[WASH_L, WASH_R], &[(Attr::Pan, 1.0 - pan), (Attr::Tilt, 1.0 - tilt)]);
            w.groups(&PARS, &[(Attr::Red, r), (Attr::Green, g), (Attr::Blue, b)]);
            w.group(TUBES, &[(Attr::Red, r), (Attr::Green, g), (Attr::Blue, b)]);
            let c = w.cue(&label("chorus"), 0.5, None, &[]);
            w.step("Chorus", c, 13.0, 75.0, Picture::Film, air);

            let c = w.burst(&label("break"), [PAR_FRONT, PAR_BACK], 0.7, &[]);
            w.step("Break, eight follows", c, 18.0, 30.0, Picture::Film, air);

            let (r, g, b) = color(2);
            w.groups(&MOVERS, &[(Attr::Red, r), (Attr::Green, g), (Attr::Blue, b)]);
            w.groups(&[BEAM_L, BEAM_R], &[(Attr::Dim, 1.0)]);
            let c = w.cue(&label("last chorus"), 1.0, None, &[]);
            w.step("Last chorus", c, 13.0, 60.0, Picture::Film, air);

            w.groups(&MOVERS, &[(Attr::Dim, 0.2)]);
            w.groups(&PARS, &[(Attr::Dim, 0.1)]);
            let c = w.cue(&label("out"), 3.0, None, &[]);
            w.step("Song out", c, 15.0, 15.0, Picture::Film, air);
        }
    }

    w.groups(&MOVERS, &[(Attr::Dim, 0.0)]);
    w.groups(&PARS, &[(Attr::Dim, 1.0), (Attr::Red, 1.0), (Attr::Green, 0.9), (Attr::Blue, 0.7)]);
    w.clip(0, 1, false);
    w.clip(1, 1, false);
    let c = w.cue("Goodnight", 5.0, None, &["out/2", "take/2"]);
    w.step("Goodnight", c, 20.0, 240.0, Picture::Slide(HOLDING), Air(false, false, true));
    // Dark, and told from nothing at all by Player's volume: see the
    // heavy show.
    w.groups(&everything, &[(Attr::Dim, 0.0)]);
    w.group(TUBES, &[(Attr::Red, 0.0), (Attr::Green, 0.0), (Attr::Blue, 0.0)]);
    w.player = [[0, 0, 0, 0]; 2];
    let off = json!({ "Clip": 0, "Control": 0, "Intensity": 0, "Volume": 0 }).as_object().cloned().unwrap_or_default();
    w.set = [off.clone(), if plan.screens { off } else { Map::new() }];
    let c = w.cue("Blackout", 3.0, None, &["out"]);
    w.step("Blackout", c, 15.0, 60.0, Picture::Black, Air(false, false, false));
    let (cues, steps) = (w.cues, w.steps);
    (cues, steps, gfx)
}

/// The show, with `film_names` (in `media/`) as its films.
pub fn show(plan: Plan, film_names: &[String]) -> Result<Value> {
    let makes = makes()?;
    // Once to find how long the holds come to, then again with them
    // scaled so the day is as long as asked.
    let unscaled: f64 = write_show(plan, 1.0, &makes, film_names).1.iter().map(|s| s["hold"].as_f64().unwrap_or(0.0)).sum();
    let (cues, steps, gfx) = write_show(plan, plan.hours * 3600.0 / unscaled, &makes, film_names);
    let second = json!({ "channel": 51, "name": "Player 2", "type": "airsplice/player", "mode": "4 channels", "at": { "dmx": { "universe": 1, "address": 11 } } });
    let patch: Vec<Value> = std::iter::once(json!({ "channel": 50, "name": "Player", "type": "airsplice/player", "mode": "4 channels", "at": { "dmx": { "universe": 1, "address": 1 } } }))
        .chain(plan.screens.then_some(second))
        .chain(rig(plan.universes, &makes).iter().map(|f| {
            let (kind, mode) = (&makes[f.make].kind, &makes[f.make].mode);
            json!({ "channel": f.channel, "name": format!("{} {}.{}", GROUPS[f.group], f.universe, f.address), "type": kind.key, "mode": mode.name, "at": { "dmx": { "universe": f.universe, "address": f.address } } })
        }))
        .collect();
    let mut types: Vec<Value> = makes.iter().map(|m| serde_json::to_value(&m.kind)).collect::<Result<_, _>>()?;
    // Player's own type, as the other generated shows have it.
    types.extend(crate::heavy::types().as_array().into_iter().flatten().filter(|t| t["key"] == "airsplice/player").cloned());
    let mut entries = vec!["media/holding.png".to_string()];
    entries.extend(film_names.iter().map(|n| format!("media/{n}")));
    Ok(json!({
        "version": 1,
        "player": { "version": 1, "playlist": { "entries": entries } },
        "graphics": { "version": 1, "width": plan.size.0, "height": plan.size.1, "templates": gfx.templates, "rundown": gfx.rundown },
        "lighting": {
            "version": 1,
            "output": { "protocol": if plan.sacn { "sacn" } else { "artnet" }, "osc_host": "127.0.0.1", "osc_port": 8100, "msc_device": 127, "msc_format": "all" },
            "patch": patch,
            "cues": cues,
            "types": types,
        },
        "display": { "version": 1, "outputs_on": true },
        "test": { "steps": steps },
    }))
}

/// Write the festival into `folder`, with its films (made with ffmpeg
/// into `cache` the first time, and linked or copied from there); the
/// show's path.
pub fn write(plan: Plan, cache: &Path, folder: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(folder.join("media"))?;
    still(&folder.join("media/holding.png"), plan.size, HOLDING)?;
    let mut names = Vec::new();
    for film in films(plan) {
        let made = make_film(&film, plan.film, cache)?;
        let to = folder.join("media").join(&film.name);
        // An hour of 4K is not worth a second copy.
        if std::fs::hard_link(&made, &to).is_err() {
            std::fs::copy(&made, &to).with_context(|| format!("copying {}", film.name))?;
        }
        names.push(film.name);
    }
    let path = folder.join("festival.airsplice");
    std::fs::write(&path, serde_norway::to_string(&yaml(&show(plan, &names)?))?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(hours: f64, universes: u16) -> Plan {
        Plan { hours, universes, size: (1280, 720), film: 60.0, sacn: false, screens: false, codecs: 0 }
    }

    fn films_for(plan: Plan) -> Vec<String> {
        films(plan).into_iter().map(|f| f.name).collect()
    }

    #[test]
    fn the_rig_is_real_fixtures_filling_every_universe() {
        let makes = makes().unwrap();
        assert_eq!(makes.iter().map(|m| m.mode.footprint()).collect::<Vec<_>>(), [12, 10, 127]);
        // The wash's pan is 16 bit; the tube has a red for each pixel.
        assert!(matches!(&makes[MOVER].controls(Attr::Pan).next().unwrap().address, Address::Dmx(c) if c.len() == 2));
        assert_eq!(makes[TUBE].controls(Attr::Red).count(), 32);
        let rig = rig(16, &makes);
        let count = |make: usize| rig.iter().filter(|f| f.make == make).count();
        // Universe 1 gives up its first 100 addresses to the Players.
        assert_eq!((count(MOVER), count(PAR), count(TUBE)), (34 + 7 * 42, 4 * 51, 4 * 4));
        assert!(rig.iter().all(|f| f.address + makes[f.make].mode.footprint() - 1 <= 512));
        assert_eq!(rig.iter().filter(|f| f.group == TUBES).count(), 16);
    }

    #[test]
    fn eleven_hours_is_ten_acts_of_ten_songs_and_holds_for_eleven_hours() {
        let p = plan(11.0, 4);
        let v = show(p, &films_for(p)).unwrap();
        assert_eq!(acts(11.0), 10);
        let steps = v["test"]["steps"].as_array().unwrap();
        let held: f64 = steps.iter().map(|s| s["hold"].as_f64().unwrap_or(0.0)).sum();
        assert!((held - 11.0 * 3600.0).abs() < 1.0, "{held}");
        // An act is 3 changeover cues and ten songs of 4 looks and two
        // bursts of 9; then a goodnight and a blackout.
        let cues = v["lighting"]["cues"].as_array().unwrap();
        assert_eq!(cues.len(), 10 * (3 + SONGS * (4 + 2 * (BURST + 1))) + 2);
        assert_eq!(cues.iter().filter(|c| c.get("follow").is_some()).count(), 10 * SONGS * 2 * BURST);
        assert_eq!(v["graphics"]["rundown"].as_array().unwrap().len(), 2 + 10);
        assert_eq!(v["lighting"]["types"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn a_cue_moves_only_what_changes_and_a_step_expects_the_bytes_the_console_sends() {
        let p = plan(2.0, 4);
        let v = show(p, &films_for(p)).unwrap();
        let cues = v["lighting"]["cues"].as_array().unwrap();
        // The line check moves one group's level alone: every fourth
        // wash (9 of universe 1's 34, 11 of universe 4's 42), one value
        // each.
        let moved = cues[1]["moves"].as_object().unwrap();
        assert_eq!(moved.len(), 9 + 11);
        assert!(moved.values().all(|m| m.as_object().unwrap().len() == 1));
        // A chorus sets every pixel of every tube: the first one their
        // red and green, the blue being out already.
        let chorus = cues.iter().find(|c| c["label"].as_str().unwrap().ends_with("chorus")).unwrap();
        assert_eq!(chorus["moves"]["3001"].as_object().unwrap().len(), 64);
        // The changeover leaves the washes' pan in the middle: 16 bit, so
        // its coarse byte is 128. The pars are at half.
        let dmx = &v["test"]["steps"][0]["expect"]["dmx"];
        let makes = makes().unwrap();
        let pan = match &makes[MOVER].controls(Attr::Pan).next().unwrap().address {
            Address::Dmx(c) => c[0],
            _ => unreachable!(),
        };
        assert_eq!(dmx[(101 + pan - 1).to_string()].as_u64(), Some(128));
        let dim = match &makes[PAR].controls(Attr::Dim).next().unwrap().address {
            Address::Dmx(c) => c[0],
            _ => unreachable!(),
        };
        assert_eq!(dmx[format!("2/{dim}")].as_u64(), Some(128));
        // A tube has no dimmer: the console scales its pixels by an
        // intensity the show has to set, so its red is full in the first
        // chorus and nothing once the stand by has taken it out.
        let steps = v["test"]["steps"].as_array().unwrap();
        let red = |name: &str| steps.iter().find(|s| s["name"] == name).unwrap()["expect"]["dmx"]["3/1"].as_u64();
        assert_eq!((red("Chorus"), red("Stand by")), (Some(255), Some(0)));
        assert_eq!(cues[0]["moves"]["3001"]["Intensity"].as_f64(), Some(1.0));
    }

    #[test]
    fn a_second_player_is_patched_follows_its_own_dmx_and_plays_another_film() {
        let mut p = plan(2.0, 4);
        let names = films_for(p);
        // Nothing of it without screens.
        let plain = show(p, &names).unwrap();
        assert!(!plain.to_string().contains("player2") && !plain["lighting"]["patch"].as_array().unwrap().iter().any(|f| f["channel"] == 51));
        assert!(plain["lighting"]["cues"].as_array().unwrap().iter().all(|c| c["moves"].get("51").is_none()));
        p.screens = true;
        let v = show(p, &names).unwrap();
        let patch = v["lighting"]["patch"].as_array().unwrap().iter().find(|f| f["channel"] == 51).unwrap();
        assert_eq!((patch["type"].as_str(), patch["mode"].as_str(), patch["at"]["dmx"]["address"].as_u64()), (Some("airsplice/player"), Some("4 channels"), Some(11)));
        // Everything else is as it was: the cues and steps are the same
        // but for the second Player.
        let (cues, plain_cues) = (v["lighting"]["cues"].as_array().unwrap(), plain["lighting"]["cues"].as_array().unwrap());
        assert_eq!(cues.len(), plain_cues.len());
        let steps = v["test"]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), plain["test"]["steps"].as_array().unwrap().len());
        for (a, b) in steps.iter().zip(plain["test"]["steps"].as_array().unwrap()) {
            let mut a = a.clone();
            if let Some(e) = a.get_mut("expect").and_then(Value::as_object_mut) {
                e.remove("player2");
                e["dmx"].as_object_mut().unwrap().retain(|k, _| !(11..=14).contains(&k.parse::<u16>().unwrap_or(0)));
            }
            assert_eq!(&a, b);
        }
        // In a set the two play different films; in a changeover the same slide.
        let clip = |step: &Value, slot: &str| step["expect"]["dmx"][slot].as_u64().unwrap();
        let verse = steps.iter().find(|s| s["name"] == "Verse").unwrap();
        assert_ne!(clip(verse, "1"), clip(verse, "11"));
        assert_eq!(verse["expect"]["player2"], verse["expect"]["player"]);
        let changeover = &steps[0];
        assert_eq!((clip(changeover, "1"), clip(changeover, "11")), (1, 1));
        assert_eq!(steps.last().unwrap()["expect"]["dmx"]["14"].as_u64(), Some(0));
        // The cue that starts a set moves the second Player's channel.
        assert!(cues.iter().any(|c| c["moves"]["51"]["Clip"].is_number()));
    }

    #[test]
    fn a_burst_rests_on_a_value_nothing_on_the_way_there_has() {
        let p = plan(2.0, 4);
        let v = show(p, &films_for(p)).unwrap();
        let cues = v["lighting"]["cues"].as_array().unwrap();
        let white = |c: &Value| c["moves"].as_object().unwrap().values().any(|m| m.get("White").is_some());
        for (i, c) in cues.iter().enumerate() {
            let label = c["label"].as_str().unwrap();
            if label.ends_with("rest") {
                assert!(white(c), "{label}");
                assert!(cues[i - BURST..i].iter().all(|b| b.get("follow").is_some() && !white(b)), "{label}");
            }
        }
    }

    #[test]
    fn films_are_one_a_codec_as_long_as_a_set_and_4k_when_the_canvas_is_big() {
        let names = |size| films(Plan { hours: 11.0, universes: 4, size, film: 90.0, sacn: false, screens: false, codecs: 0 }).into_iter().map(|f| f.name).collect::<Vec<_>>();
        let small = names((1280, 720));
        assert!(small.contains(&"set-h264-1280x720-90s.mp4".to_string()) && small.iter().any(|n| n.starts_with("set-av1")) && small.iter().any(|n| n.starts_with("set-vp8")));
        assert!(!small.iter().any(|n| n.contains("3840")));
        assert!(names((1920, 1080)).contains(&"set-h264-3840x2160-90s.mp4".to_string()));
        // Named, only those: HEVC wherever it is asked for, and no 4K.
        let only = films(Plan { hours: 2.0, universes: 1, size: (1920, 1080), film: 90.0, sacn: false, screens: false, codecs: codecs("hevc, h264").unwrap() }).into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(only, ["set-h264-1920x1080-90s.mp4", "set-hevc-1920x1080-90s.mp4"]);
        assert!(codecs("h264,mpeg2").is_err());
        // A set is about 45 minutes of an act's 65.
        assert!((2600.0..=2800.0).contains(&film_seconds(11.0, 1.0)), "{}", film_seconds(11.0, 1.0));
        assert_eq!(film_seconds(11.0, 60.0), 106.0);
        assert_eq!(film_seconds(48.0, 0.5), film_seconds(48.0, 1.0));
    }
}
