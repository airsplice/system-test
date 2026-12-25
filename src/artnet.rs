//! Hears the DMX Lighting sends: Art-Net, on its own port, shared with the
//! Player under test as a visualiser beside a media server would.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use socket2::{Domain, Socket, Type};

pub const PORT: u16 = 6454;

/// A universe (as Art-Net numbers them, from 0) and its levels, from an
/// ArtDmx packet.
pub fn parse(packet: &[u8]) -> Option<(u16, &[u8])> {
    if packet.len() < 18 || &packet[..8] != b"Art-Net\0" || u16::from_le_bytes([packet[8], packet[9]]) != 0x5000 {
        return None;
    }
    let universe = u16::from_le_bytes([packet[14], packet[15]]);
    let len = u16::from_be_bytes([packet[16], packet[17]]) as usize;
    Some((universe, packet.get(18..18 + len)?))
}

/// sACN's port.
pub const SACN_PORT: u16 = 5568;

/// A universe (numbered from 0 here, though sACN's own start at 1) and
/// its levels, from an sACN (E1.31) data packet. Other start codes than
/// plain levels are passed over.
pub fn parse_sacn(packet: &[u8]) -> Option<(u16, &[u8])> {
    if packet.len() < 126 || &packet[4..16] != b"ASC-E1.17\0\0\0" || packet[18..22] != [0, 0, 0, 4] || packet[40..44] != [0, 0, 0, 2] || packet[125] != 0 {
        return None;
    }
    let universe = u16::from_be_bytes([packet[113], packet[114]]).checked_sub(1)?;
    let count = (u16::from_be_bytes([packet[123], packet[124]]) as usize).checked_sub(1)?;
    Some((universe, packet.get(126..126 + count)?))
}

/// A fade being timed on one slot: when its level first moved, when it
/// reached where it was going, and whether it ever went the wrong way.
#[derive(Clone, Copy, Debug)]
struct Timing {
    universe: u16,
    slot: usize,
    to: u8,
    from: Option<u8>,
    last: u8,
    moved: Option<Instant>,
    arrived: Option<Instant>,
    steady: bool,
    /// The most the level changed from one packet to the next on the way.
    jump: u8,
}

impl Timing {
    /// Take the level of the next packet of the timed universe at `now`.
    ///
    /// The fade starts at its first step towards `to`. Until then the
    /// level may still be finishing the fade before it (armed at 203, the
    /// last step of the one before sends 204: away from `to`, but no part
    /// of this fade); once it has started, a step away is a step back.
    fn hear(&mut self, level: u8, now: Instant) {
        self.from.get_or_insert(level);
        if self.moved.is_none() && level.abs_diff(self.to) < self.last.abs_diff(self.to) {
            self.moved = Some(now);
        }
        if self.moved.is_some() && level.abs_diff(self.to) > self.last.abs_diff(self.to) {
            self.steady = false;
        }
        if self.moved.is_some() && self.arrived.is_none() {
            self.jump = self.jump.max(level.abs_diff(self.last));
        }
        self.last = level;
        if level == self.to && self.moved.is_some() {
            self.arrived = Some(now);
        }
    }
}

/// How a timed fade went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timed {
    /// Seconds from the first packet with a new level to the first at the
    /// level it was going to.
    pub seconds: f64,
    /// It never stepped back towards where it came from.
    pub steady: bool,
    /// How much of the way the biggest step from one packet to the next
    /// was, 0 to 1: a fade sent smoothly goes in many small steps.
    pub jump: f64,
}

/// A packet this long after the one before it is late: DMX goes out every
/// 25 ms.
const LATE: Duration = Duration::from_millis(50);

#[derive(Default)]
struct State {
    timing: Option<Timing>,
    window_late: u64,
    universes: BTreeMap<u16, [u8; 512]>,
    packets: u64,
    last: Option<Instant>,
    /// Since the counts were last taken.
    window_packets: u64,
    window_gap: Duration,
    window_start: Option<Instant>,
}

/// Packets a second and the longest silence, over one sampling window.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cadence {
    pub rate: f64,
    pub longest_gap: Duration,
    /// Packets more than 50 ms after the one before.
    pub late: u64,
}

/// What reads a packet: its universe, from 0, and its levels.
type Parse = fn(&[u8]) -> Option<(u16, &[u8])>;

pub struct Dmx {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Dmx {
    /// Listen for Art-Net on `port`.
    pub fn listen(port: u16) -> Result<Dmx> {
        Dmx::hear(Dmx::socket(port).with_context(|| format!("listening for Art-Net on UDP port {port}"))?, parse)
    }

    /// Listen for sACN sent to the groups of universes 1 to `universes`.
    pub fn listen_sacn(universes: u16) -> Result<Dmx> {
        let socket = Dmx::socket(SACN_PORT).with_context(|| format!("listening for sACN on UDP port {SACN_PORT}"))?;
        for universe in 1..=universes.max(1) {
            let [hi, lo] = universe.to_be_bytes();
            socket.join_multicast_v4(&Ipv4Addr::new(239, 255, hi, lo), &Ipv4Addr::UNSPECIFIED).with_context(|| format!("joining the sACN group of universe {universe}"))?;
        }
        Dmx::hear(socket, parse_sacn)
    }

    /// A socket on `port`, shared with Player, which listens there too:
    /// broadcasts and multicasts are copied to every listener.
    fn socket(port: u16) -> Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(socket2::Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        // macOS and the BSDs need this too, from every socket on the
        // port, as Player sets it: without it the test hears nothing
        // there. Not on Linux, where it would deal packets out between
        // the sockets and not copy them.
        #[cfg(not(target_os = "linux"))]
        socket.set_reuse_port(true)?;
        socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
        Ok(socket.into())
    }

    fn hear(socket: UdpSocket, parse: Parse) -> Result<Dmx> {
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, st) = (state.clone(), stop.clone());
        let thread = std::thread::Builder::new().name("artnet-in".into()).spawn(move || {
            let mut buf = [0u8; 2048];
            while !st.load(Ordering::Relaxed) {
                let Ok((n, _)) = socket.recv_from(&mut buf) else { continue };
                let Some((universe, levels)) = parse(&buf[..n]) else { continue };
                let now = Instant::now();
                let mut s = s.lock().unwrap();
                let slots = s.universes.entry(universe).or_insert([0; 512]);
                slots[..levels.len().min(512)].copy_from_slice(&levels[..levels.len().min(512)]);
                if let Some(t) = s.timing.as_mut().filter(|t| t.universe == universe && t.arrived.is_none()) {
                    let level = levels.get(t.slot).copied().unwrap_or(0);
                    t.hear(level, now);
                }
                s.packets += 1;
                // The cadence is one universe's: every universe is sent
                // each time, so all of them would count each send over.
                if universe != 0 {
                    continue;
                }
                if let Some(last) = s.last {
                    s.window_gap = s.window_gap.max(now - last);
                    if now - last > LATE {
                        s.window_late += 1;
                    }
                }
                s.last = Some(now);
                s.window_packets += 1;
            }
        })?;
        Ok(Dmx { state, stop, thread: Some(thread) })
    }

    /// Packets heard since listening began.
    pub fn packets(&self) -> u64 {
        self.state.lock().unwrap().packets
    }

    /// The level at `address` (from 1) in `universe` (as desks count, from
    /// 1), if that universe has been heard.
    pub fn level(&self, universe: u16, address: u16) -> Option<u8> {
        let s = self.state.lock().unwrap();
        s.universes.get(&universe.checked_sub(1)?).and_then(|u| u.get(address.checked_sub(1)? as usize).copied())
    }

    /// The cadence since this was last asked, counting silence up to now.
    pub fn take_cadence(&self) -> Cadence {
        let now = Instant::now();
        let mut s = self.state.lock().unwrap();
        let since = s.window_start.replace(now);
        let gap = s.window_gap.max(s.last.map_or(Duration::ZERO, |l| now - l));
        let rate = since.map_or(0.0, |t| s.window_packets as f64 / (now - t).as_secs_f64().max(1e-3));
        let late = std::mem::take(&mut s.window_late);
        s.window_packets = 0;
        s.window_gap = Duration::ZERO;
        Cadence { rate, longest_gap: gap, late }
    }

    /// Time the fade about to start on `address` of `universe` (as desks
    /// count them), to level `to`.
    pub fn time_fade(&self, universe: u16, address: u16, to: u8) {
        let mut s = self.state.lock().unwrap();
        let last = s.universes.get(&universe.saturating_sub(1)).map_or(0, |u| u[address.saturating_sub(1) as usize % 512]);
        s.timing = Some(Timing { universe: universe.saturating_sub(1), slot: address.saturating_sub(1) as usize, to, from: None, last, moved: None, arrived: None, steady: true, jump: 0 });
    }

    /// Forget every level heard: the sender was started again, and what
    /// it sent before says nothing of what it sends now.
    pub fn forget(&self) {
        self.state.lock().unwrap().universes.clear();
    }

    /// How the timed fade went, once it has arrived.
    pub fn timed(&self) -> Option<Timed> {
        let t = self.state.lock().unwrap().timing?;
        let way = t.from?.abs_diff(t.to).max(1) as f64;
        Some(Timed { seconds: (t.arrived? - t.moved?).as_secs_f64(), steady: t.steady, jump: t.jump as f64 / way })
    }
}

impl Drop for Dmx {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_remembers_its_biggest_step() {
        let mut t = Timing { universe: 0, slot: 1, to: 200, from: None, last: 0, moved: None, arrived: None, steady: true, jump: 0 };
        let now = Instant::now();
        for level in [0, 10, 20, 120, 130, 200, 200] {
            t.hear(level, now);
        }
        assert_eq!((t.jump, t.from, t.steady), (100, Some(0), true));
    }

    #[test]
    fn an_sacn_data_packet_is_its_universe_from_0_and_its_levels() {
        // As E1.31 lays it out: root, framing, then the levels after
        // their start code.
        let mut p = vec![0u8; 126 + 512];
        p[..4].copy_from_slice(&[0, 0x10, 0, 0]);
        p[4..16].copy_from_slice(b"ASC-E1.17\0\0\0");
        p[18..22].copy_from_slice(&[0, 0, 0, 4]);
        p[40..44].copy_from_slice(&[0, 0, 0, 2]);
        p[113..115].copy_from_slice(&3u16.to_be_bytes());
        p[123..125].copy_from_slice(&513u16.to_be_bytes());
        p[126] = 7;
        p[126 + 511] = 9;
        let (universe, levels) = parse_sacn(&p).unwrap();
        assert_eq!((universe, levels.len(), levels[0], levels[511]), (2, 512, 7, 9));
        // Not levels: another start code. Not sACN: Art-Net.
        p[125] = 0xDD;
        assert!(parse_sacn(&p).is_none());
        assert!(parse_sacn(b"Art-Net\0").is_none());
    }

    fn artdmx(universe: u16, levels: &[u8]) -> Vec<u8> {
        let mut p = b"Art-Net\0".to_vec();
        p.extend_from_slice(&[0x00, 0x50, 0, 14, 0, 0]);
        p.extend_from_slice(&universe.to_le_bytes());
        p.extend_from_slice(&(levels.len() as u16).to_be_bytes());
        p.extend_from_slice(levels);
        p
    }

    #[test]
    fn artdmx_is_parsed_and_other_packets_are_not() {
        assert_eq!(parse(&artdmx(3, &[1, 2, 3])), Some((3, &[1u8, 2, 3][..])));
        assert_eq!(parse(b"Art-Net\0\x00\x20"), None, "ArtPoll");
        let mut short = artdmx(0, &[1, 2, 3]);
        short.truncate(19);
        assert_eq!(parse(&short), None, "shorter than it says");
    }

    #[test]
    fn levels_arrive_by_universe_and_address() {
        // A port of its own: 6454 may have a real Player on it.
        let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dmx = Dmx::listen(port).unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut levels = [0u8; 512];
        (levels[0], levels[100]) = (7, 255);
        tx.send_to(&artdmx(0, &levels), ("127.0.0.1", port)).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        while dmx.packets() == 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!((dmx.level(1, 1), dmx.level(1, 101), dmx.level(1, 2)), (Some(7), Some(255), Some(0)));
        assert_eq!(dmx.level(2, 1), None, "a universe not heard");
        assert_eq!(dmx.level(0, 1), None);
    }

    #[test]
    fn a_fade_is_timed_from_its_first_step_to_its_last() {
        let port = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dmx = Dmx::listen(port).unwrap();
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let send = |level: u8| {
            let mut levels = [0u8; 512];
            levels[4] = level;
            tx.send_to(&artdmx(2, &levels), ("127.0.0.1", port)).unwrap();
            std::thread::sleep(Duration::from_millis(40));
        };
        send(0);
        dmx.time_fade(3, 5, 200);
        assert_eq!(dmx.timed(), None);
        for level in [0, 0, 50, 100, 150, 200, 200] {
            send(level);
        }
        let t = dmx.timed().unwrap();
        assert!(t.steady && (0.1..0.2).contains(&t.seconds), "{t:?}");
        // One that steps back on the way is not steady.
        dmx.time_fade(3, 5, 0);
        for level in [200, 100, 120, 0] {
            send(level);
        }
        assert!(!dmx.timed().unwrap().steady);
    }

    #[test]
    fn the_tail_of_the_fade_before_is_not_a_step_back() {
        let t0 = Instant::now();
        let mut t = Timing { universe: 0, slot: 1, to: 64, from: None, last: 203, moved: None, arrived: None, steady: true, jump: 0 };
        // Cue 5's last step (203 to 204), then the new fade down.
        for level in [203, 204, 204, 190, 120, 64] {
            t.hear(level, t0);
        }
        assert!(t.steady && t.arrived.is_some());
        // A step up once it has begun to fall is still caught.
        let mut t = Timing { universe: 0, slot: 1, to: 64, from: None, last: 203, moved: None, arrived: None, steady: true, jump: 0 };
        for level in [204, 190, 192, 64] {
            t.hear(level, t0);
        }
        assert!(!t.steady);
    }
}
