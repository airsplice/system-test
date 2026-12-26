//! The heavy show, made to measure: a rig of whole universes chasing, a
//! 1080p film, graphics on four layers with a ticker, a clock and a data
//! feed, cues that follow each other faster than their fades, and keys
//! hammered. Written as an `.airsplice` file like any other show, so the
//! tools and the test read it the same way.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};

/// How heavy.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    /// Universes of dimmers, each full.
    pub universes: u16,
    /// The size of every picture.
    pub size: (u32, u32),
}

/// JSON as YAML, with whole-number keys as numbers: a cue's moves are by
/// channel number.
pub(crate) fn yaml(v: &Value) -> serde_norway::Value {
    match v {
        Value::Object(m) => serde_norway::Value::Mapping(m.iter().map(|(k, v)| (k.parse::<u64>().map_or_else(|_| k.clone().into(), Into::into), yaml(v))).collect()),
        Value::Array(a) => serde_norway::Value::Sequence(a.iter().map(yaml).collect()),
        other => serde_norway::to_value(other).unwrap_or_default(),
    }
}

/// The dimmers' slots: universe 1 from address 101, clear of Player's
/// channels, and every address of the universes after it.
pub(crate) fn slots(universes: u16) -> Vec<(u16, u16)> {
    (1..=universes.max(1)).flat_map(|u| (if u == 1 { 101 } else { 1 }..=512).map(move |a| (u, a))).collect()
}

/// The channel a dimmer is worked by.
pub(crate) fn channel(universe: u16, address: u16) -> u32 {
    universe as u32 * 1000 + address as u32
}

/// A cue's moves: odd addresses to `odd`, even to `even`, and Player's.
fn moves(universes: u16, odd: f64, even: f64, player: Value) -> Value {
    let mut m = serde_json::Map::new();
    for (u, a) in slots(universes) {
        m.insert(channel(u, a).to_string(), json!({ "Intensity": if a % 2 == 1 { odd } else { even } }));
    }
    if player.as_object().is_some_and(|p| !p.is_empty()) {
        m.insert("50".into(), player);
    }
    Value::Object(m)
}

/// What a step expects of the dimmers: a few slots of every universe.
fn levels(universes: u16, odd: u8, even: u8, player: &[(u16, u8)]) -> Value {
    let mut m = serde_json::Map::new();
    for u in 1..=universes.max(1) {
        for a in if u == 1 { [101, 102, 511, 512] } else { [1, 2, 511, 512] } {
            m.insert(if u == 1 { a.to_string() } else { format!("{u}/{a}") }, json!(if a % 2 == 1 { odd } else { even }));
        }
    }
    for (a, v) in player {
        m.insert(a.to_string(), json!(v));
    }
    Value::Object(m)
}

/// A clip's level on Player's clip channel, 0 to 1.
pub(crate) fn clip(n: u32) -> f64 {
    (n as f64 / 255.0 * 1e6).round() / 1e6
}

/// The fixture types the generated shows patch: a dimmer, and Player.
pub(crate) fn types() -> Value {
    json!([
        { "key": "airsplice/dimmer", "manufacturer": "", "model": "Dimmer", "modes": [{ "name": "1 channel", "protocol": "dmx", "controls": [{ "name": "Intensity", "attribute": "intensity", "dmx": [1], "default": 0 }] }] },
        { "key": "airsplice/player", "manufacturer": "Airsplice", "model": "Player", "modes": [{ "name": "4 channels", "protocol": "dmx", "controls": [
            { "name": "Clip", "attribute": "clip", "dmx": [1], "default": 0 },
            { "name": "Control", "attribute": "media-control", "dmx": [2], "default": 0, "ranges": [
                { "from": 0, "to": 9, "label": "Playlist" }, { "from": 10, "to": 49, "label": "Once, hold" }, { "from": 50, "to": 89, "label": "Loop" },
                { "from": 90, "to": 129, "label": "Once, black" }, { "from": 130, "to": 169, "label": "Pause" }, { "from": 170, "to": 209, "label": "Stop" } ] },
            { "name": "Intensity", "attribute": "intensity", "dmx": [3], "default": 0 },
            { "name": "Volume", "attribute": "volume", "dmx": [4], "default": 255 } ] }] },
    ])
}

pub fn show(load: Load) -> Value {
    let u = load.universes.max(1);
    let (w, h) = load.size;
    // Graphics are laid out for 1920 by 1080 and scaled to the canvas.
    let s = |v: f64| (v * w as f64 / 1920.0).round();
    let frame = |x: f64, y: f64, fw: f64, fh: f64| json!({ "x": s(x), "y": s(y), "w": s(fw), "h": s(fh) });
    let style = |size: f64, color: &str, align: &str| json!({ "size": s(size), "weight": 700, "color": color, "align": align, "valign": "middle" });
    let fade = |d: f64| json!({ "kind": "fade", "duration": d, "easing": "linear" });
    let point = |x: f64, y: f64| json!([s(x) as u64, s(y) as u64]);

    let patch: Vec<Value> = std::iter::once(json!({ "channel": 50, "name": "Player", "type": "airsplice/player", "mode": "4 channels", "at": { "dmx": { "universe": 1, "address": 1 } } }))
        .chain(slots(u).into_iter().map(|(un, a)| json!({ "channel": channel(un, a), "name": format!("Dim {un}.{a}"), "type": "airsplice/dimmer", "mode": "1 channel", "at": { "dmx": { "universe": un, "address": a } } })))
        .collect();

    let osc = |parts: &[&str]| parts.iter().map(|p| format!("/airsplice/graphics/{p}")).collect::<Vec<_>>().join(";");
    let cues = json!([
        { "number": 1, "label": "Open", "fade": 2, "moves": moves(u, 1.0, 0.0, json!({ "Clip": clip(1), "Intensity": 1 })), "osc": osc(&["take/1", "take/4"]) },
        { "number": 2, "label": "Film", "fade": 0, "moves": moves(u, 0.5, 0.5, json!({ "Clip": clip(2), "Control": 0.2745 })), "osc": osc(&["take/2", "take/3"]) },
        { "number": 3, "label": "Chase A", "fade": 0.5, "follow": 0.6, "moves": moves(u, 0.0, 1.0, json!({})), "osc": osc(&["take/5"]) },
        { "number": 4, "label": "Chase B", "fade": 0.5, "follow": 0.6, "moves": moves(u, 1.0, 0.0, json!({})), "osc": osc(&["take/6"]) },
        // Not on the way from A to B (where odd and even add up to full),
        // or the step that waits for C could pass half way through that
        // fade, and the next GO would land a cue short.
        { "number": 5, "label": "Chase C", "fade": 0.5, "moves": moves(u, 0.2, 0.6, json!({})), "osc": osc(&["take/7"]) },
        { "number": 6, "label": "Hold", "fade": 1, "moves": moves(u, 0.25, 0.25, json!({ "Clip": clip(3), "Control": 0, "Intensity": 0.5 })), "osc": osc(&["out/1"]) },
        { "number": 7, "label": "Small film", "fade": 0, "moves": moves(u, 0.25, 0.25, json!({ "Clip": clip(4), "Control": 0.2745, "Intensity": 1 })) },
        { "number": 8, "label": "Blackout", "fade": 1, "moves": moves(u, 0.0, 0.0, json!({ "Clip": 0, "Intensity": 0, "Volume": 0 })), "osc": osc(&["out"]) },
    ]);

    let bar = "#2ED3C2";
    let block = "#FFB000";
    let strap = |id: &str| {
        json!({ "id": id, "name": format!("Strap {id}"), "layers": [
            { "name": "Bar", "shape": { "fill": { "solid": format!("{bar}FF") } }, "frame": frame(120.0, 840.0, 960.0, 150.0), "in": fade(0.2), "out": fade(0.2) },
            { "name": "Edge", "shape": { "fill": { "gradient": { "from": "#FFFFFFFF", "to": "#FFFFFF00", "angle": 0 } } }, "frame": frame(1080.0, 840.0, 240.0, 150.0), "in": fade(0.2), "out": fade(0.2) },
            { "name": "Name", "text": { "text": "{Name}", "style": style(60.0, "#10141CFF", "left") }, "frame": frame(600.0, 855.0, 460.0, 120.0) },
        ], "fields": [{ "name": "Name", "default": "Name" }] })
    };
    let templates = json!([
        strap("strap"),
        { "id": "bug", "name": "Bug", "layers": [
            { "name": "Block", "shape": { "fill": { "solid": format!("{block}FF") } }, "frame": frame(1620.0, 60.0, 240.0, 120.0) },
            { "name": "Running", "clock": { "clock": { "count_up": { "format": "mm:ss.f" } }, "style": style(40.0, "#10141CFF", "right") }, "frame": frame(1740.0, 70.0, 110.0, 50.0) },
            { "name": "Score", "text": { "text": "{Scores:B2}", "style": style(40.0, "#10141CFF", "right") }, "frame": frame(1740.0, 120.0, 110.0, 50.0) },
        ], "fields": [] },
        { "id": "ticker", "name": "Ticker", "layers": [
            { "name": "Band", "shape": { "fill": { "solid": "#10141CC0" } }, "frame": frame(0.0, 1010.0, 1920.0, 70.0) },
            { "name": "Items", "ticker": { "items": { "lines": "The first headline is a long one, to keep the band full\nA second headline follows it\nAnd a third, then round again" }, "style": style(36.0, "#FFFFFFFF", "left"), "speed": s(320.0), "separator": "  /  " }, "frame": frame(0.0, 1010.0, 1920.0, 70.0) },
        ], "fields": [] },
        { "id": "frame", "name": "Frame", "layers": [
            { "name": "Top", "shape": { "fill": { "gradient": { "from": "#7A3CFF80", "to": "#FF3C7A80", "angle": 0 } } }, "frame": frame(0.0, 0.0, 1920.0, 24.0), "in": fade(0.5), "out": fade(0.5) },
            { "name": "Left", "shape": { "fill": { "gradient": { "from": "#7A3CFF80", "to": "#FF3C7A80", "angle": 90 } } }, "frame": frame(0.0, 24.0, 24.0, 960.0), "in": fade(0.5), "out": fade(0.5) },
            { "name": "Star", "shape": { "form": { "star": { "points": 5, "inner": 0.5 } }, "fill": { "solid": "#FFFFFF60" } }, "frame": frame(60.0, 60.0, 120.0, 120.0), "in": { "kind": "scale", "duration": 0.5, "easing": "ease_out" } },
        ], "fields": [] },
    ]);
    let rundown = json!([
        { "id": 1, "name": "Ada Lovelace", "template": "strap", "fields": { "Name": "Ada Lovelace" }, "layer": 1 },
        { "id": 2, "name": "Clock", "template": "bug", "layer": 2 },
        { "id": 3, "name": "Headlines", "template": "ticker", "layer": 3 },
        { "id": 4, "name": "Frame", "template": "frame", "layer": 4 },
        { "id": 5, "name": "Grace Hopper", "template": "strap", "fields": { "Name": "Grace Hopper" }, "layer": 1 },
        { "id": 6, "name": "Hedy Lamarr", "template": "strap", "fields": { "Name": "Hedy Lamarr" }, "layer": 1 },
        { "id": 7, "name": "Radia Perlman", "template": "strap", "fields": { "Name": "Radia Perlman" }, "layer": 1 },
    ]);

    // Where the strap's bar and the bug's block are, and are not.
    let strap_on = json!({ "at": point(300.0, 915.0), "color": bar });
    let strap_off = json!({ "at": point(300.0, 915.0), "clear": true });
    let bug_on = json!({ "at": point(1660.0, 90.0), "color": block });
    let bug_off = json!({ "at": point(1660.0, 90.0), "clear": true });
    // The last cue and no cue at all are both dark. Player's volume
    // channel tells them apart: the last cue turns it down, and with
    // nothing set it is at its default, full. Without that a hammered
    // step would pass before the first of its presses had landed.
    let dark = |volume: u8| json!({ "dmx": levels(u, 0, 0, &[(1, 0), (3, 0), (4, volume)]), "player": { "black": true }, "graphics": [strap_off, bug_off] });
    let steps = json!([
        { "name": "GO 1 Open", "press": "go", "within": 10, "fade": { "slot": 101, "to": 255, "seconds": 2 },
          "expect": { "dmx": levels(u, 255, 0, &[(1, 1), (3, 255)]), "player": { "color": "#FF0000" }, "graphics": [strap_on, bug_off] } },
        { "name": "GO 2 Film", "press": "go", "within": 10,
          "expect": { "dmx": levels(u, 128, 128, &[(1, 2), (2, 70), (3, 255)]), "player": { "playing": true, "sound": true }, "graphics": [strap_on, bug_on] } },
        { "name": "GO 3 Chase, two follows", "press": "go", "within": 10,
          "expect": { "dmx": levels(u, 51, 153, &[(1, 2)]), "player": { "playing": true, "sound": true }, "graphics": [strap_on, bug_on] } },
        { "name": "GO 6 Hold", "press": "go", "within": 10, "fade": { "slot": 102, "to": 64, "seconds": 1 },
          "expect": { "dmx": levels(u, 64, 64, &[(1, 3), (2, 0), (3, 128)]), "player": { "color": "#000080" }, "graphics": [strap_off, bug_on] } },
        { "name": "GO 7 Small film", "press": "go", "within": 10,
          "expect": { "dmx": levels(u, 64, 64, &[(1, 4), (2, 70), (3, 255)]), "player": { "playing": true, "sound": true } } },
        { "name": "GO 8 Blackout", "press": "go", "within": 10, "expect": dark(0) },
        { "name": "BACK hammered to nothing", "press": "back", "times": 12, "every": 0.04, "within": 12, "expect": dark(255) },
        { "name": "GO hammered to the end", "press": "go", "times": 16, "every": 0.04, "within": 20, "expect": dark(0) },
        { "name": "BACK to 7", "press": "back", "within": 10,
          "expect": { "dmx": levels(u, 64, 64, &[(1, 4), (2, 70), (3, 255)]), "player": { "playing": true, "sound": true } } },
        { "name": "BACK hammered to nothing again", "press": "back", "times": 12, "every": 0.04, "within": 12, "expect": { "dmx": levels(u, 0, 0, &[(1, 0), (3, 0), (4, 255)]), "player": { "black": true } } },
    ]);

    json!({
        "version": 1,
        "player": { "version": 1, "playlist": { "entries": ["media/red.png", "media/heavy.mp4", "media/blue.png", "media/film.mp4"] } },
        "graphics": { "version": 1, "width": w, "height": h, "templates": templates, "rundown": rundown, "feeds": [{ "name": "Scores", "path": "scores.csv" }] },
        "lighting": {
            "version": 1,
            "output": { "protocol": "artnet", "osc_host": "127.0.0.1", "osc_port": 8100, "msc_device": 127, "msc_format": "all" },
            "patch": patch,
            "cues": cues,
            "types": types(),
        },
        "display": { "version": 1, "outputs_on": true },
        "test": { "steps": steps },
    })
}

/// Write the heavy show into `folder`, with its media (copied from
/// `media`) and its data feed; the show's path.
pub fn write(load: Load, media: &Path, folder: &Path) -> Result<std::path::PathBuf> {
    std::fs::create_dir_all(folder.join("media"))?;
    for name in ["red.png", "blue.png", "film.mp4", "heavy.mp4"] {
        std::fs::copy(media.join(name), folder.join("media").join(name))?;
    }
    std::fs::write(folder.join("scores.csv"), "Team,Score\nHome,0\n")?;
    let path = folder.join("heavy.airsplice");
    std::fs::write(&path, serde_norway::to_string(&yaml(&show(load)))?)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::Show;

    #[test]
    fn the_heavy_show_is_a_show_the_tools_and_the_test_can_read() {
        let dir = std::env::temp_dir().join(format!("airsplice-heavy-{}", std::process::id()));
        let path = write(Load { universes: 3, size: (1920, 1080) }, &Path::new(env!("CARGO_MANIFEST_DIR")).join("show/media"), &dir).unwrap();
        let show = Show::load(&path).unwrap();
        assert_eq!(show.canvas(), (1920, 1080));
        assert_eq!(show.clips.len(), 4);
        let lighting = show.section("lighting");
        // 412 in universe 1, 512 in each of the other two, and Player.
        assert_eq!(lighting["patch"].as_array().unwrap().len(), 412 + 1024 + 1);
        assert_eq!(lighting["cues"][0]["moves"]["3512"]["Intensity"], 0.0);
        assert!(show.steps.iter().any(|s| s.times > 1));
        // Channel numbers are written as numbers, as the console writes them.
        assert!(std::fs::read_to_string(&path).unwrap().contains("\n      1101:"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_smaller_canvas_scales_the_points() {
        let v = show(Load { universes: 1, size: (1280, 720) });
        assert_eq!(v["test"]["steps"][0]["expect"]["graphics"][0]["at"], json!([200, 610]));
    }
}
