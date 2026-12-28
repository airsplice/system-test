//! Watches what Player and Graphics send over OMT, with the tools' own
//! receiver: the latest picture, whether it is changing, the sound, and
//! how steadily pictures arrive.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use airsplice_omt::{Discovery, Received, Receiver};
use anyhow::{Result, bail};

use crate::picture::{Picture, Rgba};

/// How long the colours seen in the middle of the picture are kept, to
/// tell a moving picture from a still one.
const MEMORY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct State {
    /// Which connection this is, counted up at each reconnection: what
    /// an earlier one still has to deliver is ignored.
    generation: u64,
    connected: bool,
    /// Times the connection was lost, and how many of those were this
    /// test's own doing (it stopped the sender).
    losses: u64,
    pardoned: u64,
    pictures: u64,
    last: Option<Instant>,
    latest: Option<Arc<Picture>>,
    middles: VecDeque<(Instant, Rgba)>,
    /// The loudness (root mean square) of the last sound, and when.
    sound: Option<(Instant, f32)>,
    sound_frames: u64,
    window_pictures: u64,
    window_gap: Duration,
    window_start: Option<Instant>,
    /// The sender's own time on the last picture (100 ns), and pictures
    /// that came a frame or more after they were due by it.
    ticks: Option<i64>,
    window_late: u64,
}

/// One sampling window of a stream.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flow {
    pub pictures_a_second: f64,
    pub longest_gap: Duration,
    pub losses: u64,
    /// Pictures the sender skipped: by its own clock, a frame or more
    /// went by without one, while it was sending steadily.
    pub skipped: u64,
}

pub struct Watch {
    name: String,
    sound: bool,
    state: Arc<Mutex<State>>,
    receiver: Option<Receiver>,
}

/// Frames a sender skipped between two of its pictures `ticks` apart
/// (100 ns each) at `rate` a second; none across a pause of half a second
/// or more, which is a still or a stop and not a stumble.
pub fn skipped(ticks: i64, rate: (i32, i32)) -> u64 {
    if rate.0 <= 0 || rate.1 <= 0 || ticks <= 0 {
        return 0;
    }
    let frame = 1e7 * rate.1 as f64 / rate.0 as f64;
    if ticks as f64 >= 5e6 {
        return 0;
    }
    ((ticks as f64 / frame).round() as u64).saturating_sub(1)
}

impl Watch {
    /// Find the source listed as `name` and connect to it, waiting up to
    /// `patience` for it to be announced.
    pub fn connect(discovery: &Discovery, name: &str, sound: bool, patience: Duration) -> Result<Watch> {
        let until = Instant::now() + patience;
        let source = loop {
            if let Some(s) = discovery.sources().into_iter().find(|s| s.name == name) {
                break s;
            }
            if Instant::now() >= until {
                let found: Vec<String> = discovery.sources().into_iter().map(|s| s.name).collect();
                bail!("no OMT source called {name} after {} s; found {found:?}", patience.as_secs());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        let state = Arc::new(Mutex::new(State::default()));
        let receiver = Some(receive(&source, sound, state.clone()));
        Ok(Watch { name: name.to_string(), sound, state, receiver })
    }

    /// Find the sender again and connect to it: after it was restarted it
    /// may be on another port.
    pub fn reconnect(&mut self, discovery: &Discovery, patience: Duration) -> Result<()> {
        self.receiver = None;
        {
            let mut s = self.state.lock().unwrap();
            // Nothing from before says what the new one sends.
            s.generation += 1;
            s.connected = false;
            s.latest = None;
            s.ticks = None;
            s.sound = None;
            s.middles.clear();
        }
        let until = Instant::now() + patience;
        loop {
            // The newest listing: the old one lingers until it times out.
            if let Some(source) = discovery.sources().into_iter().find(|s| s.name == self.name)
                && source.sockets().iter().any(|a| std::net::TcpStream::connect_timeout(a, Duration::from_millis(500)).is_ok())
            {
                self.receiver = Some(receive(&source, self.sound, self.state.clone()));
                return Ok(());
            }
            if Instant::now() >= until {
                bail!("{} did not come back after {} s", self.name, patience.as_secs());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn receive(source: &airsplice_omt::Source, sound: bool, s: Arc<Mutex<State>>) -> Receiver {
    let mine = s.lock().unwrap().generation;
    Receiver::connect(source.sockets(), sound, move |r| {
            if s.lock().unwrap().generation != mine {
                return;
            }
            let now = Instant::now();
            match r {
                Received::Picture { width, height, bgra, rate, ticks } => {
                    let picture = Picture { width, height, bgra };
                    let middle = picture.middle();
                    let mut s = s.lock().unwrap();
                    if let Some(last) = s.last {
                        s.window_gap = s.window_gap.max(now - last);
                    }
                    if let Some(before) = s.ticks.replace(ticks) {
                        s.window_late += skipped(ticks - before, rate);
                    }
                    s.last = Some(now);
                    s.pictures += 1;
                    s.window_pictures += 1;
                    s.latest = Some(Arc::new(picture));
                    if let Some(m) = middle {
                        s.middles.push_back((now, m));
                    }
                    while s.middles.front().is_some_and(|(t, _)| now - *t > MEMORY) {
                        s.middles.pop_front();
                    }
                }
                // Only a receiver that asks for planes is given them, and this one asks for pictures.
                Received::Planes { .. } => {}
                Received::Sound { stereo, .. } => {
                    let rms = if stereo.is_empty() { 0.0 } else { (stereo.iter().map(|v| v * v).sum::<f32>() / stereo.len() as f32).sqrt() };
                    let mut s = s.lock().unwrap();
                    s.sound = Some((now, rms));
                    s.sound_frames += (stereo.len() / 2) as u64;
                }
                Received::Connected(on) => {
                    let mut s = s.lock().unwrap();
                    if s.connected && !on {
                        s.losses += 1;
                    }
                    s.connected = on;
                }
            }
    })
}

impl Watch {
    /// Forget the losses so far: the test itself stopped the sender.
    pub fn pardon(&self) {
        let mut s = self.state.lock().unwrap();
        s.pardoned = s.losses;
    }

    pub fn connected(&self) -> bool {
        self.state.lock().unwrap().connected
    }

    pub fn pictures(&self) -> u64 {
        self.state.lock().unwrap().pictures
    }

    /// The latest picture.
    pub fn latest(&self) -> Option<Arc<Picture>> {
        self.state.lock().unwrap().latest.clone()
    }

    /// How many clearly different colours the middle of the picture has
    /// been since `since` (a few seconds ago at most): one for a still,
    /// more when playing.
    pub fn colors_since(&self, since: Instant) -> usize {
        let s = self.state.lock().unwrap();
        let mut seen: Vec<Rgba> = Vec::new();
        for (_, c) in s.middles.iter().filter(|(t, _)| *t >= since) {
            if !seen.iter().any(|o| o.iter().zip(c).all(|(a, b)| a.abs_diff(*b) <= 40)) {
                seen.push(*c);
            }
        }
        seen.len()
    }

    /// Whether this listens for sound as well as watching.
    pub fn hears_sound(&self) -> bool {
        self.sound
    }

    /// How loud the sound arriving is, if any arrived in the last second.
    pub fn loudness(&self) -> Option<f32> {
        let s = self.state.lock().unwrap();
        s.sound.filter(|(t, _)| t.elapsed() <= Duration::from_secs(1)).map(|(_, rms)| rms)
    }

    /// The flow since this was last asked.
    pub fn take_flow(&self) -> Flow {
        let now = Instant::now();
        let mut s = self.state.lock().unwrap();
        let since = s.window_start.replace(now);
        let rate = since.map_or(0.0, |t| s.window_pictures as f64 / (now - t).as_secs_f64().max(1e-3));
        let flow = Flow { pictures_a_second: rate, longest_gap: s.window_gap, losses: s.losses - s.pardoned, skipped: std::mem::take(&mut s.window_late) };
        s.window_pictures = 0;
        s.window_gap = Duration::ZERO;
        flow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipped_frames_are_counted_by_the_sender_s_clock() {
        let thirty = (30, 1);
        // 100 ns ticks: a frame at 30 a second is 333,333 of them.
        assert_eq!(skipped(333_333, thirty), 0);
        assert_eq!(skipped(400_000, thirty), 0, "a little late is not a frame lost");
        assert_eq!(skipped(666_666, thirty), 1);
        assert_eq!(skipped(1_333_333, thirty), 3);
        assert_eq!(skipped(20_000_000, thirty), 0, "a pause, not a stumble");
        assert_eq!(skipped(333_333, (0, 1)), 0);
        assert_eq!(skipped(417_083, (30000, 1001)), 0);
    }
}
