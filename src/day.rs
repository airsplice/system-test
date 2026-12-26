//! A whole show day, made to measure: doors, then session after session
//! of a house-to-half, a sting, a speaker with a strap and slides, looks
//! through the talk, a video roll, questions, a walk-off and an interval
//! with a chase, to a goodnight and a blackout. Eleven hours of it by
//! default, a couple of hundred cues that track, a slide for every look
//! and a strap for every speaker, with the time between cues that such a
//! day has. Written as an `.airsplice` file like any other show.

use std::path::Path;

use anyhow::{Context as _, Result};
use serde_json::{Map, Value, json};

use crate::heavy::{channel, clip, slots, yaml};

/// How long and how big.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// The show's length.
    pub hours: f64,
    /// Universes of dimmers, each full.
    pub universes: u16,
    /// The size of every picture.
    pub size: (u32, u32),
}

/// The rig's groups, by a dimmer's address: every sixth dimmer is in the
/// same one.
const GROUPS: usize = 6;
const FRONT: usize = 0;
const BACK: usize = 1;
const SIDE_L: usize = 2;
const SIDE_R: usize = 3;
const HOUSE: usize = 4;
const SET: usize = 5;

/// A look: every group's level, 0 to 1, in the order above.
type Look = [f64; GROUPS];

const WALK_IN: Look = [0.0, 0.2, 0.2, 0.2, 0.8, 0.3];
const DARK: Look = [0.0; GROUPS];
const SPEAKER: Look = [1.0, 0.6, 0.3, 0.3, 0.1, 0.5];
const VIDEO: Look = [0.2, 0.0, 0.0, 0.0, 0.04, 0.0];
const QUESTIONS: Look = [0.9, 0.6, 0.4, 0.4, 0.6, 0.5];
const APPLAUSE: Look = [1.0, 1.0, 1.0, 1.0, 0.8, 1.0];
const INTERVAL: Look = [0.0, 0.3, 0.3, 0.3, 1.0, 0.3];

/// The looks a talk moves through: the set and the sides, round and round.
const TALK: [(f64, f64, f64); 4] = [(0.7, 0.2, 0.2), (0.4, 0.5, 0.3), (0.6, 0.3, 0.5), (0.8, 0.4, 0.4)];
/// Looks in each talk.
const TALK_LOOKS: usize = 8;

/// Slide colours, far enough apart to tell one slide from the next after
/// OMT's codec, and none near black.
const COLORS: [&str; 12] = ["#FF0000", "#00A000", "#0000FF", "#FFB000", "#00C0C0", "#C000C0", "#808080", "#FFFFFF", "#804000", "#008060", "#6000C0", "#C0C000"];
const HOLDING: &str = "#404080";
const INTERVAL_SLIDE: &str = "#806040";

const SPEAKERS: [&str; 16] = [
    "Ada Lovelace", "Grace Hopper", "Hedy Lamarr", "Radia Perlman", "Katherine Johnson", "Annie Easley", "Mary Jackson", "Dorothy Vaughan",
    "Joan Clarke", "Margaret Hamilton", "Barbara Liskov", "Frances Allen", "Karen Jones", "Lynn Conway", "Sophie Wilson", "Evelyn Granville",
];

const BAR: &str = "#2ED3C2";
const BLOCK: &str = "#FFB000";
const BAND: &str = "#2040A0";

/// Sessions in a day of `hours`: about one an hour, after half an hour of
/// doors.
pub fn sessions(hours: f64) -> usize {
    (((hours * 60.0 - 35.0) / 56.0).round() as usize).clamp(1, 60)
}

/// The day being written: its cues and steps so far, and where the rig,
/// Player and Graphics stand, so each cue moves only what changes.
struct Day {
    universes: u16,
    scale: f64,
    look: Look,
    /// Player's channels as sent: clip, control, intensity, volume.
    player: [u8; 4],
    /// What the next cue sets on Player's channels.
    set: Map<String, Value>,
    cues: Vec<Value>,
    steps: Vec<Value>,
}

/// A level as the byte on the wire.
pub(crate) fn byte(level: f64) -> u8 {
    (level * 255.0).round() as u8
}

/// The slot of universe `u` that stands for `group`.
fn slot(u: u16, group: usize) -> u16 {
    let first = if u == 1 { 101 } else { 1 };
    (first..first + GROUPS as u16).find(|a| *a as usize % GROUPS == group).unwrap_or(first)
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

impl Day {
    /// Player to playlist entry `n`, looping if it is a film.
    fn clip(&mut self, n: u32, film: bool) {
        let control = if film { 70 } else { 0 };
        for (i, name, value) in [(0, "Clip", n as u8), (1, "Control", control), (2, "Intensity", 255)] {
            if self.player[i] != value {
                self.player[i] = value;
                self.set.insert(name.into(), match name {
                    "Clip" => json!(clip(n)),
                    "Control" => json!(if film { 0.2745 } else { 0.0 }),
                    _ => json!(1),
                });
            }
        }
    }

    /// A cue to `look` in `fade` seconds, sending `osc` (Graphics'
    /// addresses, without their prefix); its number.
    fn cue(&mut self, label: &str, fade: f64, follow: Option<f64>, look: Look, osc: &[&str]) -> u32 {
        let mut moves = Map::new();
        for (u, a) in slots(self.universes) {
            let group = a as usize % GROUPS;
            if look[group] != self.look[group] {
                moves.insert(channel(u, a).to_string(), json!({ "Intensity": look[group] }));
            }
        }
        self.look = look;
        if !self.set.is_empty() {
            moves.insert("50".into(), Value::Object(std::mem::take(&mut self.set)));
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

    /// What a step expects once the cues so far have run.
    fn expect(&self, picture: Picture, air: Air, points: &[Value; 6]) -> Value {
        let mut dmx = Map::new();
        for u in 1..=self.universes {
            for (group, level) in self.look.iter().enumerate() {
                let a = slot(u, group);
                dmx.insert(if u == 1 { a.to_string() } else { format!("{u}/{a}") }, json!(byte(*level)));
            }
        }
        for (i, v) in self.player.iter().enumerate() {
            dmx.insert((i + 1).to_string(), json!(v));
        }
        let player = match picture {
            Picture::Slide(color) => json!({ "color": color }),
            Picture::Film => json!({ "playing": true, "sound": true }),
            Picture::Black => json!({ "black": true }),
        };
        let graphics: Vec<&Value> = [(air.0, 0), (air.1, 2), (air.2, 4)].into_iter().map(|(on, i)| &points[if on { i } else { i + 1 }]).collect();
        json!({ "dmx": dmx, "player": player, "graphics": graphics })
    }

    /// A step that goes to `cue` and then holds for `hold` seconds of the
    /// show.
    fn step(&mut self, name: &str, cue: u32, within: f64, hold: f64, expect: Value) {
        self.steps.push(json!({ "name": name, "press": "go", "cue": cue, "within": within, "hold": hold * self.scale, "expect": expect }));
    }

    /// Time the fade the last step starts, on `group`'s slot.
    fn timed(&mut self, group: usize, seconds: f64) {
        let to = byte(self.look[group]);
        if let Some(step) = self.steps.last_mut() {
            step["fade"] = json!({ "slot": slot(1, group), "to": to, "seconds": seconds });
        }
    }

    fn save(&mut self) {
        self.steps.push(json!({ "name": "Save in every tool, mid-show", "press": "save", "within": 10 }));
    }
}

/// The seconds a day's steps hold for in all.
fn held(steps: &[Value]) -> f64 {
    steps.iter().map(|s| s["hold"].as_f64().unwrap_or(0.0)).sum()
}

/// The playlist: the holding slide, the interval slide, the sting, the
/// video roll, then three slides a session.
fn playlist(sessions: usize) -> Vec<String> {
    let mut entries = vec!["media/holding.png".to_string(), "media/interval.png".into(), "media/film.mp4".into(), "media/heavy.mp4".into()];
    for s in 1..=sessions {
        entries.extend((1..=3).map(|n| format!("media/slide-{s:02}-{n}.png")));
    }
    entries
}

/// A session's slide `n` (0 to 2): where it is in the playlist, and its
/// colour.
fn slide(session: usize, n: usize) -> (u32, &'static str) {
    ((4 + (session - 1) * 3 + n + 1) as u32, COLORS[((session - 1) * 3 + n) % COLORS.len()])
}

/// What every generated show has in Graphics: a strap for each name, a
/// clock and a ticker; and where each can be seen to be on, or off.
pub(crate) struct Graphics {
    pub templates: Value,
    /// Entries 1 and 2 are the clock and the ticker; name `n` (from 1)
    /// is entry 2 + n.
    pub rundown: Vec<Value>,
    /// The strap's bar, the clock's block and the ticker's band (above
    /// its text): for each, the point when it is there, then when not.
    pub points: [Value; 6],
}

pub(crate) fn graphics(width: u32, names: &[String], ticker: &str) -> Graphics {
    // Laid out for 1920 by 1080 and scaled to the canvas.
    let s = |v: f64| (v * width as f64 / 1920.0).round();
    let frame = |x: f64, y: f64, fw: f64, fh: f64| json!({ "x": s(x), "y": s(y), "w": s(fw), "h": s(fh) });
    let style = |size: f64, color: &str, align: &str| json!({ "size": s(size), "weight": 700, "color": color, "align": align, "valign": "middle" });
    let fade = |d: f64| json!({ "kind": "fade", "duration": d, "easing": "linear" });
    let on = |x: f64, y: f64, color: &str| json!({ "at": [s(x) as u64, s(y) as u64], "color": color });
    let off = |x: f64, y: f64| json!({ "at": [s(x) as u64, s(y) as u64], "clear": true });
    let points = [on(300.0, 915.0, BAR), off(300.0, 915.0), on(1660.0, 90.0, BLOCK), off(1660.0, 90.0), on(40.0, 1016.0, BAND), off(40.0, 1016.0)];
    let templates = json!([
        { "id": "strap", "name": "Strap", "layers": [
            { "name": "Bar", "shape": { "fill": { "solid": format!("{BAR}FF") } }, "frame": frame(120.0, 840.0, 960.0, 150.0), "in": fade(0.2), "out": fade(0.2) },
            { "name": "Name", "text": { "text": "{Name}", "style": style(60.0, "#10141CFF", "left") }, "frame": frame(600.0, 855.0, 460.0, 120.0) },
        ], "fields": [{ "name": "Name", "default": "Name" }] },
        { "id": "clock", "name": "Clock", "layers": [
            { "name": "Block", "shape": { "fill": { "solid": format!("{BLOCK}FF") } }, "frame": frame(1620.0, 60.0, 240.0, 120.0) },
            { "name": "Running", "clock": { "clock": { "count_up": { "format": "mm:ss.f" } }, "style": style(40.0, "#10141CFF", "right") }, "frame": frame(1740.0, 70.0, 110.0, 100.0) },
        ], "fields": [] },
        { "id": "ticker", "name": "Ticker", "layers": [
            { "name": "Band", "shape": { "fill": { "solid": format!("{BAND}FF") } }, "frame": frame(0.0, 1010.0, 1920.0, 70.0) },
            { "name": "Items", "ticker": { "items": { "lines": ticker }, "style": style(36.0, "#FFFFFFFF", "left"), "speed": s(320.0), "separator": "  /  " }, "frame": frame(0.0, 1010.0, 1920.0, 70.0) },
        ], "fields": [] },
    ]);
    let mut rundown = vec![json!({ "id": 1, "name": "Clock", "template": "clock", "layer": 2 }), json!({ "id": 2, "name": "Ticker", "template": "ticker", "layer": 3 })];
    for (n, name) in names.iter().enumerate() {
        rundown.push(json!({ "id": n + 3, "name": name, "template": "strap", "fields": { "Name": name }, "layer": 1 }));
    }
    Graphics { templates, rundown, points }
}

fn write_day(plan: Plan, scale: f64) -> (Vec<Value>, Vec<Value>, Value, Value) {
    let count = sessions(plan.hours);
    let names: Vec<String> = (1..=count).map(|n| if n <= SPEAKERS.len() { SPEAKERS[n - 1].to_string() } else { format!("{} {}", SPEAKERS[(n - 1) % SPEAKERS.len()], (n - 1) / SPEAKERS.len() + 1) }).collect();
    let Graphics { templates, rundown, points } = graphics(plan.size.0, &names, "Coffee is in the foyer\nThe next session starts on the hour\nPlease keep the aisles clear");

    let mut d = Day { universes: plan.universes.max(1), scale, look: DARK, player: [0, 0, 0, 255], set: Map::new(), cues: Vec::new(), steps: Vec::new() };
    let nothing = Air(false, false, false);

    // Doors: half an hour of walk-in.
    d.clip(1, false);
    let c = d.cue("Walk-in", 3.0, None, WALK_IN, &["take/1", "take/2"]);
    d.step("Walk-in", c, 15.0, 600.0, d.expect(Picture::Slide(HOLDING), Air(false, true, true), &points));
    let mut warmer = WALK_IN;
    warmer[SET] = 0.6;
    let c = d.cue("Walk-in, warmer", 10.0, None, warmer, &[]);
    d.step("Walk-in, warmer", c, 22.0, 600.0, d.expect(Picture::Slide(HOLDING), Air(false, true, true), &points));
    d.timed(SET, 10.0);
    d.save();
    warmer[BACK] = 0.5;
    let c = d.cue("Walk-in, last call", 10.0, None, warmer, &[]);
    d.step("Walk-in, last call", c, 22.0, 600.0, d.expect(Picture::Slide(HOLDING), Air(false, true, true), &points));

    for session in 1..=count {
        let speaker = format!("take/{}", session + 2);
        let mut look = d.look;
        look[HOUSE] = 0.4;
        let c = d.cue(&format!("Session {session}: house to half"), 5.0, None, look, &["out"]);
        d.step("House to half", c, 17.0, 30.0, d.expect(Picture::Slide(if session == 1 { HOLDING } else { INTERVAL_SLIDE }), nothing, &points));
        d.timed(HOUSE, 5.0);
        if let Some(step) = d.steps.last_mut() {
            step["clears_graphics"] = json!(true);
        }

        d.clip(3, true);
        let c = d.cue(&format!("Session {session}: sting"), 0.0, None, DARK, &[]);
        d.step("Sting", c, 12.0, 20.0, d.expect(Picture::Film, nothing, &points));

        let (entry, color) = slide(session, 0);
        d.clip(entry, false);
        let c = d.cue(&format!("Session {session}: speaker on"), 2.0, None, SPEAKER, &[&speaker, "take/1"]);
        d.step("Speaker on", c, 14.0, 45.0, d.expect(Picture::Slide(color), Air(true, true, false), &points));
        d.timed(FRONT, 2.0);

        let mut look = SPEAKER;
        look[SET] = 0.55;
        let c = d.cue(&format!("Session {session}: strap out"), 1.0, None, look, &["out/1"]);
        d.step("Strap out", c, 12.0, 240.0, d.expect(Picture::Slide(color), Air(false, true, false), &points));

        for n in 0..TALK_LOOKS {
            let (set, left, right) = TALK[(session + n) % TALK.len()];
            let mut look = d.look;
            (look[SET], look[SIDE_L], look[SIDE_R]) = (set, left, right);
            let (entry, color) = slide(session, 1 + n % 2);
            d.clip(entry, false);
            let c = d.cue(&format!("Session {session}: talk look {}", n + 1), 4.0, None, look, &[]);
            d.step("Talk look", c, 16.0, 210.0, d.expect(Picture::Slide(color), Air(false, true, false), &points));
        }

        d.clip(4, true);
        let c = d.cue(&format!("Session {session}: video roll"), 3.0, None, VIDEO, &[]);
        d.step("Video roll", c, 15.0, 240.0, d.expect(Picture::Film, Air(false, true, false), &points));

        let (entry, color) = slide(session, 0);
        d.clip(entry, false);
        let c = d.cue(&format!("Session {session}: questions"), 3.0, None, QUESTIONS, &[&speaker]);
        d.step("Questions", c, 15.0, 300.0, d.expect(Picture::Slide(color), Air(true, true, false), &points));

        let c = d.cue(&format!("Session {session}: walk-off"), 1.0, None, APPLAUSE, &["out/1"]);
        d.step("Walk-off", c, 12.0, 60.0, d.expect(Picture::Slide(color), Air(false, true, false), &points));

        d.clip(2, false);
        let c = d.cue(&format!("Session {session}: interval"), 5.0, None, INTERVAL, &["take/2"]);
        d.step("Interval", c, 17.0, 240.0, d.expect(Picture::Slide(INTERVAL_SLIDE), Air(false, true, true), &points));

        // A chase round the sides: two cues that follow, and a third to
        // rest on. The third is not on the way from the first to the
        // second (where the sides add up to full), or the step could pass
        // half way through that fade.
        let first = d.cues.len() as u32 + 1;
        for (label, left, right, follow) in [("a", 1.0, 0.0, Some(0.6)), ("b", 0.0, 1.0, Some(0.6)), ("c", 0.6, 0.6, None)] {
            let mut look = d.look;
            (look[SIDE_L], look[SIDE_R]) = (left, right);
            d.cue(&format!("Session {session}: interval chase {label}"), 0.5, follow, look, &[]);
        }
        d.step("Interval chase, two follows", first, 12.0, 300.0, d.expect(Picture::Slide(INTERVAL_SLIDE), Air(false, true, true), &points));
        d.save();
        let mut look = INTERVAL;
        look[SET] = 0.5;
        let c = d.cue(&format!("Session {session}: interval, settle"), 8.0, None, look, &[]);
        d.step("Interval, settle", c, 20.0, 265.0, d.expect(Picture::Slide(INTERVAL_SLIDE), Air(false, true, true), &points));
    }

    d.clip(1, false);
    let c = d.cue("Goodnight", 5.0, None, APPLAUSE, &["out/3"]);
    d.step("Goodnight", c, 17.0, 240.0, d.expect(Picture::Slide(HOLDING), Air(false, true, false), &points));
    // Dark, and told from nothing at all by Player's volume: see the
    // heavy show.
    d.player = [0, 0, 0, 0];
    d.set = json!({ "Clip": 0, "Control": 0, "Intensity": 0, "Volume": 0 }).as_object().cloned().unwrap_or_default();
    let c = d.cue("Blackout", 3.0, None, DARK, &["out"]);
    d.step("Blackout", c, 15.0, 60.0, d.expect(Picture::Black, nothing, &points));
    (d.cues, d.steps, templates, json!(rundown))
}

pub fn show(plan: Plan) -> Value {
    // Once to find how long the holds come to, then again with them
    // scaled so the day is as long as asked.
    let unscaled = held(&write_day(plan, 1.0).1);
    let (cues, steps, templates, rundown) = write_day(plan, plan.hours * 3600.0 / unscaled);
    let patch: Vec<Value> = std::iter::once(json!({ "channel": 50, "name": "Player", "type": "airsplice/player", "mode": "4 channels", "at": { "dmx": { "universe": 1, "address": 1 } } }))
        .chain(slots(plan.universes.max(1)).into_iter().map(|(u, a)| {
            let group = ["Front", "Back", "Side L", "Side R", "House", "Set"][a as usize % GROUPS];
            json!({ "channel": channel(u, a), "name": format!("{group} {u}.{a}"), "type": "airsplice/dimmer", "mode": "1 channel", "at": { "dmx": { "universe": u, "address": a } } })
        }))
        .collect();
    json!({
        "version": 1,
        "player": { "version": 1, "playlist": { "entries": playlist(sessions(plan.hours)) } },
        "graphics": { "version": 1, "width": plan.size.0, "height": plan.size.1, "templates": templates, "rundown": rundown },
        "lighting": {
            "version": 1,
            "output": { "protocol": "artnet", "osc_host": "127.0.0.1", "osc_port": 8100, "msc_device": 127, "msc_format": "all" },
            "patch": patch,
            "cues": cues,
            "types": crate::heavy::types(),
        },
        "display": { "version": 1, "outputs_on": true },
        "test": { "steps": steps },
    })
}

/// One colour over a whole picture, as a PNG.
pub(crate) fn still(path: &Path, size: (u32, u32), color: &str) -> Result<()> {
    let rgb = crate::show::color(color)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), size.0, size.1);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgb.repeat((size.0 * size.1) as usize))?;
    Ok(())
}

/// Write the day into `folder`, with its films (copied from `media`) and
/// its slides (made here); the show's path.
pub fn write(plan: Plan, media: &Path, folder: &Path) -> Result<std::path::PathBuf> {
    std::fs::create_dir_all(folder.join("media"))?;
    for name in ["film.mp4", "heavy.mp4"] {
        std::fs::copy(media.join(name), folder.join("media").join(name)).with_context(|| format!("copying {name}"))?;
    }
    still(&folder.join("media/holding.png"), plan.size, HOLDING)?;
    still(&folder.join("media/interval.png"), plan.size, INTERVAL_SLIDE)?;
    for session in 1..=sessions(plan.hours) {
        for n in 0..3 {
            still(&folder.join(format!("media/slide-{session:02}-{}.png", n + 1)), plan.size, slide(session, n).1)?;
        }
    }
    let path = folder.join("day.airsplice");
    std::fs::write(&path, serde_norway::to_string(&yaml(&show(plan)))?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::{Press, Show};

    fn plan(hours: f64) -> Plan {
        Plan { hours, universes: 2, size: (1280, 720) }
    }

    #[test]
    fn eleven_hours_is_eleven_sessions_and_holds_for_eleven_hours() {
        let v = show(plan(11.0));
        assert_eq!(sessions(11.0), 11);
        let held: f64 = v["test"]["steps"].as_array().unwrap().iter().map(|s| s["hold"].as_f64().unwrap_or(0.0)).sum();
        assert!((held - 11.0 * 3600.0).abs() < 1.0, "{held}");
        // 5 cues outside the sessions, 20 in each.
        assert_eq!(v["lighting"]["cues"].as_array().unwrap().len(), 5 + 11 * 20);
        assert_eq!(v["graphics"]["rundown"].as_array().unwrap().len(), 2 + 11);
        assert_eq!(v["player"]["playlist"]["entries"].as_array().unwrap().len(), 4 + 33);
        assert_eq!(sessions(0.5), 1);
    }

    #[test]
    fn cues_move_only_what_changes_and_steps_expect_what_has_built_up() {
        let v = show(plan(2.0));
        let cues = v["lighting"]["cues"].as_array().unwrap();
        // "Walk-in, warmer" moves the set alone: a sixth of the rig.
        let moved = cues[1]["moves"].as_object().unwrap();
        assert_eq!(moved.len(), slots(2).into_iter().filter(|(_, a)| *a as usize % GROUPS == SET).count());
        // The step after it still expects the house where the first cue
        // put it, and the set where this one did.
        let dmx = &v["test"]["steps"][1]["expect"]["dmx"];
        assert_eq!((dmx[slot(1, HOUSE).to_string()].as_u64(), dmx[slot(1, SET).to_string()].as_u64()), (Some(204), Some(153)));
        assert_eq!(dmx[format!("2/{}", slot(2, SET))].as_u64(), Some(153));
        assert_eq!(v["test"]["steps"][1]["fade"]["slot"], json!(slot(1, SET)));
        // Player's clip is set once and tracks.
        assert!(cues[1]["moves"].get("50").is_none());
        assert_eq!(dmx["1"].as_u64(), Some(1));
    }

    #[test]
    fn the_day_is_a_show_the_tools_and_the_test_can_read() {
        let dir = std::env::temp_dir().join(format!("airsplice-day-{}", std::process::id()));
        let path = write(plan(2.0), &Path::new(env!("CARGO_MANIFEST_DIR")).join("show/media"), &dir).unwrap();
        let show = Show::load(&path).unwrap();
        assert_eq!(show.clips.len(), 4 + 3 * sessions(2.0));
        assert!(show.steps.iter().any(|s| s.press == Press::Save));
        assert!(show.steps.iter().filter(|s| s.press == Press::Go).all(|s| s.cue.is_some()));
        assert!(show.steps.iter().any(|s| s.clears_graphics));
        assert_eq!(show.steps.last().unwrap().name, "Blackout");
        let mut slide = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(dir.join("media/slide-01-1.png")).unwrap())).read_info().unwrap();
        let mut pixels = vec![0; slide.output_buffer_size().unwrap()];
        let info = slide.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width, info.height, &pixels[..6]), (1280, 720, &[255, 0, 0, 255, 0, 0][..]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
