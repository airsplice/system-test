//! The show under test: one `.airsplice` file holding every tool's part,
//! and a `test` section saying what should be on stage after each key
//! press. The tools' sections become the state each tool keeps between
//! launches, so they start with the show open.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_norway::Value;

/// The key pressed in Lighting, or Save pressed in every tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    Go,
    Back,
    /// Save in every tool at once, then the show file is checked. Such a
    /// step expects nothing of the stage.
    Save,
}

/// What Player should be sending.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlayerLook {
    /// One colour over the whole picture, `#RRGGBB`.
    pub color: Option<String>,
    pub black: bool,
    /// The picture is changing.
    pub playing: bool,
    /// Sound is arriving and is not silence.
    pub sound: bool,
}

/// A point in the graphics picture, and what should be there.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub at: [u32; 2],
    /// Opaque, in this colour.
    pub color: Option<String>,
    /// Nothing there: fully transparent.
    #[serde(default)]
    pub clear: bool,
}

/// A DMX slot: a universe (as desks count, from 1) and an address in it.
/// Written `101` for universe 1, or `3/101`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slot {
    pub universe: u16,
    pub address: u16,
}

impl std::str::FromStr for Slot {
    type Err = anyhow::Error;

    fn from_str(text: &str) -> Result<Slot> {
        let (universe, address) = match text.split_once('/') {
            Some((u, a)) => (u.trim().parse().ok(), a.trim().parse().ok()),
            None => (Some(1), text.trim().parse().ok()),
        };
        match (universe, address) {
            (Some(universe), Some(address)) if universe >= 1 && (1..=512).contains(&address) => Ok(Slot { universe, address }),
            _ => bail!("not a DMX address like 101 or 3/101: {text}"),
        }
    }
}

impl<'de> Deserialize<'de> for Slot {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Slot, D::Error> {
        // YAML reads `101` as a number and `3/101` as text.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            Number(u64),
            Text(String),
        }
        let text = match Either::deserialize(d)? {
            Either::Number(n) => n.to_string(),
            Either::Text(t) => t,
        };
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Display for Slot {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.universe == 1 { write!(f, "{}", self.address) } else { write!(f, "{}/{}", self.universe, self.address) }
    }
}

/// A fade to time: the slot's level should travel to `to` in `seconds`.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fade {
    pub slot: Slot,
    pub to: u8,
    pub seconds: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Expect {
    /// By slot.
    pub dmx: BTreeMap<Slot, u8>,
    pub player: Option<PlayerLook>,
    /// The second Player, where the rig has one (`festival --screens`).
    pub player2: Option<PlayerLook>,
    pub graphics: Vec<Point>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub name: String,
    pub press: Press,
    /// With `go`: the cue to go to, by number, where a plain GO would go
    /// to the next. A long show names its cues, so one press that went
    /// missing does not put every step after it one cue out. On
    /// Lighting's keyboard (`--keys`) it is a plain GO all the same.
    #[serde(default)]
    pub cue: Option<u32>,
    /// Press it this many times, `every` seconds apart, before looking:
    /// a hand hammering the key.
    #[serde(default = "one")]
    pub times: u32,
    #[serde(default)]
    pub every: f64,
    /// Seconds allowed for everything expected to be there.
    pub within: f64,
    /// Seconds the show then stays like this before the next step, as a
    /// talk or an interval would. The stage is watched all the while: it
    /// has to stay as `expect` says.
    #[serde(default)]
    pub hold: f64,
    /// After this step nothing Graphics shows is left from before it:
    /// the step took everything out. Once Graphics has been restarted,
    /// what it shows is judged again from such a step on.
    #[serde(default)]
    pub clears_graphics: bool,
    /// A fade this press starts, timed on the wire.
    #[serde(default)]
    pub fade: Option<Fade>,
    #[serde(default)]
    pub expect: Expect,
}

fn one() -> u32 {
    1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    steps: Vec<Step>,
}

pub struct Show {
    pub path: PathBuf,
    root: Value,
    pub steps: Vec<Step>,
    /// The playlist's files, in order.
    pub clips: Vec<PathBuf>,
}

/// `#RRGGBB` as red, green and blue.
pub fn color(text: &str) -> Result<[u8; 3]> {
    let hex = text.strip_prefix('#').filter(|h| h.len() == 6).with_context(|| format!("not a colour like #RRGGBB: {text}"))?;
    let n = u32::from_str_radix(hex, 16).with_context(|| format!("not a colour like #RRGGBB: {text}"))?;
    Ok([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// YAML as JSON. YAML allows numbers as keys (a cue's moves are by channel
/// number); JSON has them as text, as the tools' own kept state does.
fn json(v: &Value) -> serde_json::Value {
    match v {
        Value::Null => serde_json::Value::Null,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => n.as_u64().map(Into::into).or_else(|| n.as_i64().map(Into::into)).or_else(|| n.as_f64().map(Into::into)).unwrap_or(serde_json::Value::Null),
        Value::String(s) => s.clone().into(),
        Value::Sequence(s) => s.iter().map(json).collect(),
        Value::Mapping(m) => serde_json::Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let key = match k {
                        Value::String(s) => s.clone(),
                        other => serde_norway::to_string(other).unwrap_or_default().trim().to_string(),
                    };
                    (key, json(v))
                })
                .collect(),
        ),
        Value::Tagged(t) => json(&t.value),
    }
}

impl Show {
    pub fn load(path: &Path) -> Result<Show> {
        let path = crate::rig::canonical(path).with_context(|| format!("no show at {}", path.display()))?;
        // The tools' own reader first: a file they would refuse is no test.
        let doc = airsplice_file::Document::read(&path).with_context(|| format!("{} is not a show the tools can open", path.display()))?;
        let folder = path.parent().unwrap_or(Path::new("."));
        let clips: Vec<PathBuf> = doc.player.as_ref().and_then(|p| p.playlist.as_ref()).map(|l| l.entries.iter().map(|e| e.resolve(folder)).collect()).unwrap_or_default();
        for clip in &clips {
            if !clip.is_file() {
                bail!("the playlist names {}, which is not there", clip.display());
            }
        }
        let root: Value = serde_norway::from_str(&std::fs::read_to_string(&path)?)?;
        for section in ["player", "graphics", "lighting", "display", "test"] {
            if root.get(section).is_none() {
                bail!("{} has no `{section}` section", path.display());
            }
        }
        let test: Test = serde_norway::from_value(root["test"].clone()).context("the show's `test` section")?;
        for step in &test.steps {
            let e = &step.expect;
            for c in e.player.iter().chain(e.player2.iter()).filter_map(|p| p.color.as_deref()).chain(e.graphics.iter().filter_map(|p| p.color.as_deref())) {
                color(c).with_context(|| format!("step {}", step.name))?;
            }
        }
        if test.steps.is_empty() {
            bail!("the show's `test` section has no steps");
        }
        Ok(Show { path, root, steps: test.steps, clips })
    }

    /// A tool's section as that tool keeps it between launches: the same
    /// keys, without the section's version.
    pub fn section(&self, name: &str) -> serde_json::Value {
        let mut v = json(&self.root[name]);
        if let Some(map) = v.as_object_mut() {
            map.remove("version");
        }
        v
    }

    /// The graphics canvas.
    pub fn canvas(&self) -> (u32, u32) {
        let g = &self.root["graphics"];
        (g["width"].as_u64().unwrap_or(1920) as u32, g["height"].as_u64().unwrap_or(1080) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show() -> Show {
        Show::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("show/show.airsplice")).unwrap()
    }

    #[test]
    fn the_show_in_the_repository_loads() {
        let s = show();
        assert_eq!(s.clips.len(), 3);
        assert_eq!(s.canvas(), (1280, 720));
        assert!(s.steps.iter().any(|s| s.press == Press::Back));
    }

    #[test]
    fn a_cue_s_moves_are_keyed_by_text_as_the_console_keeps_them() {
        let l = show().section("lighting");
        assert_eq!(l["cues"][0]["moves"]["50"]["Intensity"], 1);
        assert!(l.get("version").is_none());
    }

    #[test]
    fn slots_are_read_with_and_without_a_universe() {
        let e: Expect = serde_norway::from_str("dmx: {101: 255, 3/7: 12}").unwrap();
        assert_eq!(e.dmx[&Slot { universe: 1, address: 101 }], 255);
        assert_eq!(e.dmx[&Slot { universe: 3, address: 7 }], 12);
        assert_eq!((Slot { universe: 3, address: 7 }.to_string(), Slot { universe: 1, address: 9 }.to_string()), ("3/7".into(), "9".into()));
        assert!("0/1".parse::<Slot>().is_err() && "1/513".parse::<Slot>().is_err() && "x".parse::<Slot>().is_err());
    }

    #[test]
    fn a_second_player_is_expected_like_the_first() {
        let e: Expect = serde_norway::from_str("player: {playing: true}\nplayer2: {color: '#404080'}").unwrap();
        assert!(e.player.unwrap().playing);
        assert_eq!(e.player2.unwrap().color.as_deref(), Some("#404080"));
        assert!(serde_norway::from_str::<Expect>("{}").unwrap().player2.is_none());
    }

    #[test]
    fn colours_are_read() {
        assert_eq!(color("#2ED3C2").unwrap(), [0x2e, 0xd3, 0xc2]);
        assert!(color("2ED3C2").is_err() && color("#12").is_err());
    }
}
