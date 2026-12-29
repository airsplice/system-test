//! The stage as the probes see it, and one step of the show: press a key
//! in Lighting, then wait for everything expected to be there.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::artnet::Dmx;
use crate::omt::Watch;
use crate::picture::{Picture, hex, near};
use crate::show::{self, Expect, PlayerLook, Press, Step};
use crate::screen::{Key, Screen};

/// How far a colour may be from the one expected. OMT's codec is lossy
/// and works in YUV, so a sent colour comes back a few steps off.
const COLOR: u8 = 28;
/// How far a level may be from black or from clear.
const DARK: u8 = 24;
/// The quietest sound that counts as sound.
const QUIET: f32 = 0.005;
/// How far a fade's time on the wire may be from the cue's.
const FADE_SLACK: f64 = 0.3;
/// How much of a fade, in seconds of it, one packet may differ from the
/// one before: more, and the fade is seen to jump.
const STEP_SLACK: f64 = 0.25;

/// Where along the way something expected is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The DMX Lighting sends.
    Dmx = 0,
    /// What Player and Graphics send over OMT.
    Sent = 1,
    /// What the Displays show.
    Shown = 2,
}

pub struct Stage {
    pub dmx: Dmx,
    pub player: Watch,
    /// The second Player, where the rig has one (`festival --screens`).
    pub player2: Option<Watch>,
    pub graphics: Watch,
    pub lighting: Screen,
    /// Press GO and BACK on Lighting's keyboard, not over OSC.
    pub keys: bool,
    pub graphics_screen: Screen,
    /// The Display showing Player, and the one showing Graphics; none
    /// where there is no monitor to give it.
    pub display_player: Option<Screen>,
    pub display_graphics: Option<Screen>,
    /// With a second Player: the Display showing it, and a second Display
    /// showing the first.
    pub display_player2: Option<Screen>,
    pub display_player_b: Option<Screen>,
    /// The graphics canvas, which `expect.graphics` points are in.
    pub canvas: (u32, u32),
}

pub struct Outcome {
    /// Seconds from the last key press to everything expected being
    /// there, or to giving up.
    pub seconds: f64,
    /// Seconds to each link being as expected: DMX, sent, shown. None for
    /// a link the step expects nothing of, or that never got there.
    pub reached: [Option<f64>; 3],
    /// What was still not as expected when the time ran out; empty when
    /// the step passed.
    pub problems: Vec<String>,
}

fn rgb(text: &str) -> [u8; 3] {
    // Checked when the show was loaded.
    show::color(text).unwrap_or_default()
}

impl Stage {
    /// The OMT streams being watched, by the tool's name.
    pub fn watches(&self) -> impl Iterator<Item = (&'static str, &Watch)> {
        [("player", Some(&self.player)), ("player-2", self.player2.as_ref()), ("graphics", Some(&self.graphics))].into_iter().filter_map(|(n, w)| Some((n, w?)))
    }

    /// What is not yet as `expect` says, `since` the key was pressed, and
    /// on which link.
    pub fn problems(&self, expect: &Expect, since: Instant) -> Vec<(Link, String)> {
        let mut out = Vec::new();
        for (slot, want) in &expect.dmx {
            match self.dmx.level(slot.universe, slot.address) {
                Some(got) if got.abs_diff(*want) <= 1 => {}
                Some(got) => out.push((Link::Dmx, format!("DMX {slot} is {got}, not {want}"))),
                None => out.push((Link::Dmx, format!("DMX {slot}: universe {} has not been heard", slot.universe))),
            }
        }
        if let Some(look) = &expect.player {
            let displays = [("Display shows for Player", self.display_player.as_ref()), ("Second Display shows for Player", self.display_player_b.as_ref())];
            self.player_problems(&mut out, since, look, "Player", Some(&self.player), &displays);
        }
        if let Some(look) = &expect.player2 {
            self.player_problems(&mut out, since, look, "Player 2", self.player2.as_ref(), &[("Display shows for Player 2", self.display_player2.as_ref())]);
        }
        if !expect.graphics.is_empty() {
            let sent = self.graphics.latest();
            let shown = self.display_graphics.as_ref().map(|d| d.grab().ok());
            for point in &expect.graphics {
                let at = (point.at[0], point.at[1]);
                let place = format!("at {}, {}", at.0, at.1);
                match sent.as_deref().and_then(|p| p.at(at, self.canvas)) {
                    None => out.push((Link::Sent, format!("Graphics sends no picture {place}"))),
                    Some(c) => {
                        if point.clear && c[3] > DARK {
                            out.push((Link::Sent, format!("Graphics sends {} {place}, not clear", hex(c))));
                        }
                        if let Some(want) = &point.color
                            && (!near([c[0], c[1], c[2]], rgb(want), COLOR) || c[3] < 255 - DARK)
                        {
                            out.push((Link::Sent, format!("Graphics sends {} {place}, not {want}", hex(c))));
                        }
                    }
                }
                // Display shows graphics over black.
                let Some(shown) = &shown else { continue };
                let want = point.color.as_deref().map_or([0, 0, 0], rgb);
                match shown.as_ref().and_then(|p| p.at_fitted(at, self.canvas)) {
                    None => out.push((Link::Shown, format!("Display shows no picture for Graphics {place}"))),
                    Some(c) if !near([c[0], c[1], c[2]], want, COLOR) => out.push((Link::Shown, format!("Display shows {} for Graphics {place}, not {}", hex(c), hex([want[0], want[1], want[2], 255])))),
                    Some(_) => {}
                }
            }
        }
        out
    }

    /// What is not yet as `look` says of a Player, called `who`, in what it
    /// sends (`watch`) and on each of the Displays showing it.
    fn player_problems(&self, out: &mut Vec<(Link, String)>, since: Instant, look: &PlayerLook, who: &str, watch: Option<&Watch>, displays: &[(&str, Option<&Screen>)]) {
        let Some(watch) = watch else {
            out.push((Link::Sent, format!("the rig has no {who}")));
            return;
        };
        let sent = watch.latest();
        let sends = format!("{who} sends");
        let mut both: Vec<(Link, &str, Option<Arc<Picture>>)> = vec![(Link::Sent, &sends, sent)];
        for (what, display) in displays {
            if let Some(display) = display {
                both.push((Link::Shown, what, display.grab().ok().map(Arc::new)));
            }
        }
        for (link, who, picture) in both {
            let Some(p) = picture else {
                out.push((link, format!("{who} no picture")));
                continue;
            };
            if let Some(c) = &look.color
                && let Err(e) = p.is_all(rgb(c), COLOR)
            {
                out.push((link, format!("{who} {e}")));
            }
            if look.black
                && let Err(e) = p.is_all([0, 0, 0], DARK)
            {
                out.push((link, format!("{who} {e}")));
            }
            if look.playing && p.is_all([0, 0, 0], DARK).is_ok() {
                out.push((link, format!("{who} black while a clip should be playing")));
            }
        }
        if look.playing && watch.colors_since(since.max(Instant::now() - Duration::from_secs(3))) < 2 {
            out.push((Link::Sent, format!("{who}'s picture is not changing")));
        }
        if look.sound {
            match watch.loudness() {
                Some(l) if l >= QUIET => {}
                Some(_) => out.push((Link::Sent, format!("{who}'s sound is silence"))),
                None => out.push((Link::Sent, format!("no sound from {who}"))),
            }
        }
    }

    /// Wait up to `patience` from `since` for `expect`; how it went.
    pub fn wait(&self, expect: &Expect, since: Instant, patience: Duration) -> Outcome {
        // The links the step looks at.
        let sent = expect.player.is_some() || expect.player2.is_some() || !expect.graphics.is_empty();
        let shown = expect.player.is_some() && self.display_player.is_some() || expect.player2.is_some() && self.display_player2.is_some() || !expect.graphics.is_empty() && self.display_graphics.is_some();
        let asked = [!expect.dmx.is_empty(), sent, shown];
        let mut reached = [None; 3];
        loop {
            let problems = self.problems(expect, since);
            let seconds = since.elapsed().as_secs_f64();
            for (i, link) in [Link::Dmx, Link::Sent, Link::Shown].into_iter().enumerate() {
                if asked[i] && reached[i].is_none() && !problems.iter().any(|(l, _)| *l == link) {
                    reached[i] = Some(seconds);
                }
            }
            if problems.is_empty() || since.elapsed() >= patience {
                return Outcome { seconds, reached, problems: problems.into_iter().map(|(_, p)| p).collect() };
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    /// Press the step's key in Lighting, as often as it says, and wait
    /// for what it expects.
    pub fn run(&self, step: &Step, expect: &Expect) -> Result<Outcome> {
        if let Some(f) = &step.fade {
            self.dmx.time_fade(f.slot.universe, f.slot.address, f.to);
        }
        for i in 0..step.times.max(1) {
            if i > 0 {
                std::thread::sleep(Duration::from_secs_f64(step.every.max(0.0)));
            }
            self.press(step.press, step.cue)?;
        }
        let pressed = Instant::now();
        let mut outcome = self.wait(expect, pressed, Duration::from_secs_f64(step.within.max(0.1)));
        if let Some(f) = &step.fade
            && outcome.problems.is_empty()
        {
            // The step passes a level one short of the cue's, so the
            // fade's last step may still be on its way.
            let until = Instant::now() + Duration::from_millis(500);
            while self.dmx.timed().is_none() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            match self.dmx.timed() {
                Some(t) if !t.steady => outcome.problems.push(format!("the fade on DMX {} stepped backwards", f.slot)),
                Some(t) if (t.seconds - f.seconds).abs() > FADE_SLACK => outcome.problems.push(format!("the fade on DMX {} took {:.2} s on the wire, not {} s (its biggest step was {:.2} s of the fade)", f.slot, t.seconds, f.seconds, t.jump * f.seconds)),
                Some(t) if t.jump * f.seconds > STEP_SLACK => outcome.problems.push(format!("the fade on DMX {} jumped: one step was {:.2} s of its {} s", f.slot, t.jump * f.seconds, f.seconds)),
                Some(_) => {}
                None => outcome.problems.push(format!("the fade on DMX {} was not seen to start and finish", f.slot)),
            }
        }
        Ok(outcome)
    }

    /// GO or BACK in Lighting: over OSC, as show software would (to
    /// `cue`, if the step names one), or on its keyboard, as an operator
    /// would. Save is pressed in every tool.
    pub fn press(&self, press: Press, cue: Option<u32>) -> Result<()> {
        if press == Press::Save {
            return self.save_everywhere();
        }
        if self.keys {
            self.lighting.focus()?;
            return self.lighting.press(match press {
                Press::Back => &[Key::Shift, Key::Space],
                _ => &[Key::Space],
            });
        }
        let address = match (press, cue) {
            (Press::Back, _) => "/airsplice/lighting/back".to_string(),
            (_, Some(n)) => format!("/airsplice/lighting/go/{n}"),
            (_, None) => "/airsplice/lighting/go".to_string(),
        };
        std::net::UdpSocket::bind("127.0.0.1:0")?.send_to(&crate::pressure::osc(&address, 1.0), ("127.0.0.1", crate::rig::LIGHTING_OSC))?;
        Ok(())
    }

    /// Watch the stage stay as `expect` says for `length`, calling
    /// `tick` about once a second (false from it stops the watch). What
    /// went wrong, if anything stayed wrong for longer than a film's
    /// loop point or one late picture would explain.
    pub fn hold(&self, expect: &Expect, length: Duration, mut tick: impl FnMut() -> bool) -> Vec<String> {
        /// How long something has to stay wrong to count.
        const LASTING: Duration = Duration::from_secs(6);
        let began = Instant::now();
        let mut wrong: Option<Instant> = None;
        let mut found = Vec::new();
        while began.elapsed() < length {
            std::thread::sleep((length - began.elapsed()).min(Duration::from_secs(1)));
            if !tick() {
                break;
            }
            if !found.is_empty() {
                continue;
            }
            let problems = self.problems(expect, began);
            if problems.is_empty() {
                wrong = None;
            } else if wrong.get_or_insert_with(Instant::now).elapsed() >= LASTING {
                let at = crate::report::clock((began.elapsed() - LASTING).as_secs_f64());
                found = problems.into_iter().map(|(_, p)| format!("{at} into the hold: {p}")).collect();
            }
        }
        found
    }

    /// Press Save in Lighting, Graphics and every Display, one straight
    /// after another, as four operators finishing at once would.
    pub fn save_everywhere(&self) -> Result<()> {
        for screen in [Some(&self.lighting), Some(&self.graphics_screen), self.display_player.as_ref(), self.display_graphics.as_ref(), self.display_player2.as_ref(), self.display_player_b.as_ref()].into_iter().flatten() {
            // A Display's controls are behind its full-screen output.
            screen.focus_main()?;
            screen.press(&[Key::Secondary, Key::S])?;
        }
        Ok(())
    }

    /// Keep what every probe sees now, as PNGs named `<prefix>-...`.
    pub fn save_pictures(&self, dir: &Path, prefix: &str) {
        let screens = [("lighting", Some(&self.lighting)), ("graphics", Some(&self.graphics_screen)), ("display-player", self.display_player.as_ref()), ("display-graphics", self.display_graphics.as_ref()), ("display-player-2", self.display_player2.as_ref()), ("display-player-b", self.display_player_b.as_ref())];
        for (name, screen) in screens {
            if let Some(Ok(p)) = screen.map(Screen::grab) {
                let _ = p.save_png(&dir.join(format!("{prefix}-{name}-screen.png")));
            }
        }
        for (name, watch) in self.watches() {
            if let Some(p) = watch.latest() {
                let _ = p.save_png(&dir.join(format!("{prefix}-{name}-omt.png")));
            }
        }
    }
}
