//! Pressure on the tools while the show runs: what a busy, untidy network
//! and a full house of receivers put them under. None of it should change
//! what is on stage.
//!
//! | Pressure | Does |
//! |---|---|
//! | flood | sends OSC to Player and Graphics, and Art-Net to everything, that they should ignore: unknown addresses, other universes, cut-off and random packets |
//! | viewers | extra OMT receivers on Player and Graphics, each leaving and coming back every few seconds |
//! | feed | rewrites the data file Graphics is reading, several times a second |

use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use airsplice_omt::{Discovery, Received, Receiver};

/// A small, fast random number generator (xorshift), seeded so a run can
/// be repeated.
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Random {
        Random(seed.max(1))
    }

    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// From 0 up to, not including, `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// An OSC string: its bytes, a zero, padded to four.
fn osc_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(text.as_bytes());
    out.push(0);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// An OSC message with one float.
pub fn osc(address: &str, value: f32) -> Vec<u8> {
    let mut out = Vec::new();
    osc_text(&mut out, address);
    osc_text(&mut out, ",f");
    out.extend_from_slice(&value.to_be_bytes());
    out
}

/// An OSC packet a tool should take no notice of. `prefix` is the tool's
/// own (`/airsplice`, `/airsplice/graphics`), so some of them get as far
/// as its own parser.
pub fn stray_osc(r: &mut Random, prefix: &str) -> Vec<u8> {
    match r.below(8) {
        // Addresses that are nobody's, and the tool's own with a word it
        // does not know.
        0 => osc(&format!("/mixer/channel/{}/fader", r.below(64)), 0.5),
        1 => osc(&format!("{prefix}/nonsense/{}", r.below(1000)), 1.0),
        2 => osc(&format!("{prefix}x"), 1.0),
        // A known word with a number no show has, or none at all where
        // one is needed.
        3 => osc(&format!("{prefix}/clipboard/{}", 100_000 + r.below(100_000)), 1.0),
        // Cut off part way.
        4 => {
            let mut p = osc(&format!("{prefix}/nonsense"), 1.0);
            p.truncate(r.below(p.len() as u64) as usize);
            p
        }
        // A type tag promising arguments that are not there.
        5 => {
            let mut p = Vec::new();
            osc_text(&mut p, &format!("{prefix}/nonsense"));
            osc_text(&mut p, ",fffsib");
            p
        }
        // A bundle that says it holds more than it does.
        6 => {
            let mut p = Vec::new();
            osc_text(&mut p, "#bundle");
            p.extend_from_slice(&[0; 8]);
            p.extend_from_slice(&(60_000u32).to_be_bytes());
            p.extend_from_slice(&osc("/nobody", 1.0));
            p
        }
        // Noise, some of it large.
        _ => (0..if r.below(20) == 0 { 8000 } else { r.below(200) }).map(|_| r.next() as u8).collect(),
    }
}

/// An Art-Net packet no tool here should act on.
pub fn stray_artnet(r: &mut Random) -> Vec<u8> {
    let mut p = b"Art-Net\0".to_vec();
    match r.below(5) {
        // ArtPoll.
        0 => p.extend_from_slice(&[0x00, 0x20, 0, 14, 0, 0]),
        // ArtDmx for a universe far from the show's, full of noise.
        1 => {
            p.extend_from_slice(&[0x00, 0x50, 0, 14, r.next() as u8, 0]);
            p.extend_from_slice(&(20_000 + r.below(10_000) as u16).to_le_bytes());
            p.extend_from_slice(&512u16.to_be_bytes());
            p.extend((0..512).map(|_| r.next() as u8));
        }
        // ArtDmx that says it is longer than it is.
        2 => {
            p.extend_from_slice(&[0x00, 0x50, 0, 14, 0, 0]);
            p.extend_from_slice(&(20_000u16).to_le_bytes());
            p.extend_from_slice(&512u16.to_be_bytes());
            p.extend((0..r.below(40)).map(|_| r.next() as u8));
        }
        // An opcode nothing uses.
        3 => p.extend_from_slice(&[r.next() as u8, 0x77, 0, 14, 1, 2, 3, 4]),
        // The name, and nothing after it.
        _ => p.truncate(4 + r.below(5) as usize),
    }
    p
}

pub struct Pressure {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// Packets sent, receivers opened, and feed writes, so far.
    pub packets: Arc<AtomicU64>,
    pub visits: Arc<AtomicU64>,
    pub writes: Arc<AtomicU64>,
}

/// What to press with.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Stray packets a second to each of Player's OSC, Graphics' OSC and
    /// Art-Net; 0 for none.
    pub flood: u32,
    /// Extra receivers on each sender; 0 for none.
    pub viewers: u32,
    /// The data file to keep rewriting; none to leave it.
    pub feed: Option<PathBuf>,
    pub player_osc: u16,
    pub graphics_osc: u16,
    pub lighting_osc: u16,
    pub artnet: u16,
    /// Where stray Art-Net goes: broadcast, or this computer alone.
    pub artnet_to: std::net::Ipv4Addr,
    pub seed: u64,
}

impl Pressure {
    /// Start pressing. `senders` are the OMT sources to visit, as listed.
    pub fn start(plan: &Plan, senders: &[String], discovery: Arc<Mutex<Discovery>>) -> Pressure {
        let stop = Arc::new(AtomicBool::new(false));
        let (packets, visits, writes) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let mut threads = Vec::new();
        let mut spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            if let Ok(t) = std::thread::Builder::new().name(name.into()).spawn(f) {
                threads.push(t);
            }
        };

        if plan.flood > 0 {
            let (stop, packets, plan) = (stop.clone(), packets.clone(), plan.clone());
            spawn("flood", Box::new(move || {
                let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return };
                let _ = socket.set_broadcast(true);
                let mut r = Random::new(plan.seed);
                let player = SocketAddr::from(([127, 0, 0, 1], plan.player_osc));
                let graphics = SocketAddr::from(([127, 0, 0, 1], plan.graphics_osc));
                let lighting = SocketAddr::from(([127, 0, 0, 1], plan.lighting_osc));
                // Where Lighting's own DMX goes, so Player hears it.
                let artnet = SocketAddr::from((plan.artnet_to, plan.artnet));
                // In bursts every 10 ms, as a busy network delivers.
                let burst = (plan.flood / 100).max(1);
                let mut due = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    for _ in 0..burst {
                        let _ = socket.send_to(&stray_osc(&mut r, "/airsplice"), player);
                        let _ = socket.send_to(&stray_osc(&mut r, "/airsplice/graphics"), graphics);
                        let _ = socket.send_to(&stray_osc(&mut r, "/airsplice/lighting"), lighting);
                        let _ = socket.send_to(&stray_artnet(&mut r), artnet);
                        packets.fetch_add(4, Ordering::Relaxed);
                    }
                    due += Duration::from_millis(10);
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                }
            }));
        }

        for (i, sender) in senders.iter().enumerate() {
            for v in 0..plan.viewers {
                let (stop, visits, discovery, sender) = (stop.clone(), visits.clone(), discovery.clone(), sender.clone());
                let mut r = Random::new(plan.seed ^ ((i as u64 + 1) << 32 | (v as u64 + 1)));
                spawn("viewer", Box::new(move || {
                    while !stop.load(Ordering::Relaxed) {
                        let source = discovery.lock().unwrap().sources().into_iter().find(|s| s.name == sender);
                        // Watches for a while, decoding every picture as
                        // a real receiver does, then leaves.
                        let receiver = source.map(|s| Receiver::connect(s.sockets(), v % 2 == 0, drop::<Received>));
                        if receiver.is_some() {
                            visits.fetch_add(1, Ordering::Relaxed);
                        }
                        let stay = Instant::now() + Duration::from_millis(1500 + r.below(6000));
                        while Instant::now() < stay && !stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        drop(receiver);
                        std::thread::sleep(Duration::from_millis(100 + r.below(400)));
                    }
                }));
            }
        }

        if let Some(path) = plan.feed.clone() {
            let (stop, writes) = (stop.clone(), writes.clone());
            spawn("feed", Box::new(move || {
                let mut n = 0u64;
                while !stop.load(Ordering::Relaxed) {
                    n += 1;
                    // Written in place, as a spreadsheet export or a
                    // scoring program does: readers can catch it half
                    // written.
                    if std::fs::write(&path, format!("Team,Score\nHome,{n}\n")).is_ok() {
                        writes.fetch_add(1, Ordering::Relaxed);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }));
        }
        Pressure { stop, threads, packets, visits, writes }
    }
}

impl Drop for Pressure {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_strays() {
        let (mut a, mut b) = (Random::new(7), Random::new(7));
        for _ in 0..200 {
            assert_eq!(stray_osc(&mut a, "/airsplice"), stray_osc(&mut b, "/airsplice"));
            assert_eq!(stray_artnet(&mut a), stray_artnet(&mut b));
        }
    }

    #[test]
    fn stray_art_net_is_never_dmx_for_the_show_s_universes() {
        let mut r = Random::new(99);
        for _ in 0..5000 {
            if let Some(u) = airsplice_dmx::parse_artnet(&stray_artnet(&mut r)) {
                assert!(u.number >= 20_000, "universe {}", u.number);
            }
        }
    }

    #[test]
    fn stray_osc_never_spells_a_command() {
        // Every command either tool takes, by its first word after the
        // prefix.
        let words = ["clip", "play", "pause", "stop", "next", "previous", "intensity", "volume", "mode", "take", "cue", "update", "out", "set"];
        let mut r = Random::new(3);
        for prefix in ["/airsplice", "/airsplice/graphics"] {
            for _ in 0..5000 {
                let p = stray_osc(&mut r, prefix);
                let end = p.iter().position(|b| *b == 0).unwrap_or(p.len());
                let Ok(address) = std::str::from_utf8(&p[..end]) else { continue };
                let Some(rest) = address.strip_prefix(prefix).and_then(|r| r.strip_prefix('/')) else { continue };
                let word = rest.split('/').next().unwrap_or("");
                assert!(!words.contains(&word), "{address}");
            }
        }
    }

    #[test]
    fn an_osc_message_is_padded_to_fours() {
        let p = osc("/a/b", 1.0);
        assert_eq!(p, b"/a/b\0\0\0\0,f\0\0\x3f\x80\0\0");
    }
}
