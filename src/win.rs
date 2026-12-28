//! A tool's window on Windows: keys typed into it once it is in front,
//! and what a monitor shows read with GDI.
//!
//! Written from Microsoft's documentation and type-checked on Linux. It
//! has not been run: nothing here is known to work until someone runs it
//! on Windows.
//!
//! Windows has no way to type into a window that is not in front, so the
//! tool's window is brought to the front for each key press, and whatever
//! is typed at the keyboard meanwhile lands in it.

use crate::picture::Picture;
use crate::screen::Key;

/// The key's virtual-key code: VK_SPACE, VK_SHIFT, VK_CONTROL and the
/// letter S, which is its own code.
fn code(key: Key) -> u16 {
    match key {
        Key::Space => 0x20,
        Key::Shift => 0x10,
        Key::Secondary => 0x11,
        Key::S => 0x53,
    }
}

/// What a keyboard does to press `keys` together: each code with whether
/// it goes down, pressed in order and let go in reverse.
fn strokes(keys: &[Key]) -> Vec<(u16, bool)> {
    keys.iter().map(|k| (code(*k), true)).chain(keys.iter().rev().map(|k| (code(*k), false))).collect()
}

/// The picture in a 32 bit DIB as `GetDIBits` gives it: blue, green, red
/// and a spare byte, the bottom row first. None when it is short.
fn picture(width: usize, height: usize, bottom_up: &[u8]) -> Option<Picture> {
    if width == 0 || height == 0 || bottom_up.len() < width * height * 4 {
        return None;
    }
    let mut bgra = Vec::with_capacity(width * height * 4);
    for row in bottom_up[..width * height * 4].chunks_exact(width * 4).rev() {
        bgra.extend_from_slice(row);
    }
    // The spare byte is not alpha: the screen is opaque.
    bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
    Some(Picture { width, height, bgra })
}

/// SHA-1 of `data`, as FIPS 180 sets it out.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    // The message, a 1 bit, zeros to 8 bytes short of a block, and its
    // length in bits.
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5a82_7999),
                20..40 => (b ^ c ^ d, 0x6ed9_eba1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (sum, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(v);
        }
    }
    let mut out = [0u8; 20];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    out
}

/// The id the tools know a monitor by: GPUI's, which is a UUID made
/// from the monitor's device name (`\\.\DISPLAY1`) as `GetMonitorInfoW`
/// gives it, all 32 units of it with the zeros after the name, each unit
/// high byte first. The UUID is of version 5 in the DNS namespace: the
/// SHA-1 of the namespace and the name, cut to 16 bytes and marked.
fn id(device: &[u16; 32]) -> String {
    /// 6ba7b810-9dad-11d1-80b4-00c04fd430c8, from RFC 4122.
    const DNS: [u8; 16] = [0x6b, 0xa7, 0xb8, 0x10, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8];
    let named: Vec<u8> = DNS.into_iter().chain(device.iter().flat_map(|unit| unit.to_be_bytes())).collect();
    let mut b = sha1(&named);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex = |bytes: &[u8]| bytes.iter().map(|v| format!("{v:02x}")).collect::<String>();
    format!("{}-{}-{}-{}-{}", hex(&b[..4]), hex(&b[4..6]), hex(&b[6..8]), hex(&b[8..10]), hex(&b[10..16]))
}

#[cfg(target_os = "windows")]
pub use os::{Monitor, Screen, awake, close, monitors, resume, stop_on_ctrl_c, suspend};

#[cfg(target_os = "windows")]
mod os {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Once, OnceLock};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, bail};
    use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW, ReleaseDC, SRCCOPY, SelectObject};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VK_MENU};
    use windows_sys::Win32::UI::WindowsAndMessaging::{BringWindowToTop, EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MONITORINFOF_PRIMARY, PostMessageW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_MINIMIZE, SW_RESTORE, SetForegroundWindow, SetWindowPos, ShowWindow, WM_CLOSE};
    use windows_sys::core::BOOL;

    use super::{id, picture, strokes};
    use crate::picture::Picture;
    use crate::screen::Key;

    // Stopping a whole process and letting it carry on, from ntdll. These
    // two are not in Microsoft's documentation, though every Windows since
    // XP has them and debuggers and Process Explorer use them. They are
    // used, and not `SuspendThread` on each thread a Toolhelp snapshot
    // lists, because they stop the process in one step: a thread the tool
    // starts while the list is walked would be missed and keep running,
    // and the same list would have to be kept to wake the same threads.
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSuspendProcess(process: HANDLE) -> i32;
        fn NtResumeProcess(process: HANDLE) -> i32;
    }

    /// Stop every thread of the process dead. `process` is a handle that
    /// may suspend it, as a `Child`'s own is.
    pub fn suspend(process: HANDLE) {
        // SAFETY: a handle to a child its owner still holds.
        unsafe { NtSuspendProcess(process) };
    }

    /// Let a process stopped by [`suspend`] carry on.
    pub fn resume(process: HANDLE) {
        // SAFETY: as above.
        unsafe { NtResumeProcess(process) };
    }

    /// Have coordinates and sizes be in real pixels, whatever scale a
    /// monitor is set to. Once is enough, and it must be before the first
    /// of them is asked for.
    fn real_pixels() {
        static ONCE: Once = Once::new();
        // SAFETY: takes a constant. It fails when the program already
        // says what it is aware of, which leaves things as they were.
        ONCE.call_once(|| unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        });
    }

    /// A monitor: its device name, and where it is on the desktop in
    /// pixels.
    pub struct Monitor {
        device: [u16; 32],
        left: i32,
        top: i32,
        width: i32,
        height: i32,
        main: bool,
    }

    impl Monitor {
        /// The id the tools know it by.
        pub fn id(&self) -> String {
            id(&self.device)
        }
    }

    unsafe extern "system" fn each_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the list `monitors` handed to
        // EnumDisplayMonitors, which calls this before it returns. The
        // information is a structure of the size it says it is.
        unsafe {
            let list = &mut *(list as *mut Vec<Monitor>);
            let mut info: MONITORINFOEXW = std::mem::zeroed();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(monitor, (&raw mut info).cast()) != 0 {
                let r = info.monitorInfo.rcMonitor;
                list.push(Monitor { device: info.szDevice, left: r.left, top: r.top, width: r.right - r.left, height: r.bottom - r.top, main: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0 });
            }
        }
        1
    }

    /// The monitors in use, the main one first.
    pub fn monitors() -> Vec<Monitor> {
        real_pixels();
        let mut list: Vec<Monitor> = Vec::new();
        // SAFETY: the list outlives the call, and only the call's own
        // thread touches it.
        unsafe { EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(each_monitor), &raw mut list as LPARAM) };
        // Stable, so the others keep the order Windows gave them.
        list.sort_by_key(|m| !m.main);
        list
    }

    unsafe extern "system" fn each_window(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the list `windows_of` handed to EnumWindows,
        // which calls this before it returns.
        unsafe { (*(list as *mut Vec<HWND>)).push(window) };
        1
    }

    /// The process a window belongs to.
    fn owner(window: HWND) -> u32 {
        let mut pid = 0u32;
        // SAFETY: a window that has gone leaves `pid` 0.
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        pid
    }

    /// Where a window is, if it is still there.
    fn bounds(window: HWND) -> Option<RECT> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: the rectangle is this function's own.
        (unsafe { GetWindowRect(window, &mut r) } != 0).then_some(r)
    }

    /// The process's windows that can be seen, the one in front first:
    /// not the hidden ones a toolkit keeps for itself, nor any of a pixel
    /// or two.
    fn windows_of(pid: u32) -> Vec<HWND> {
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: the list outlives the call, and only the call's own
        // thread touches it.
        unsafe { EnumWindows(Some(each_window), &raw mut all as LPARAM) };
        // SAFETY: asking whether a window shows only reads.
        all.retain(|w| owner(*w) == pid && unsafe { IsWindowVisible(*w) } != 0 && bounds(*w).is_some_and(|r| r.right - r.left > 16 && r.bottom - r.top > 16));
        all
    }

    /// Type `strokes` at the keyboard, to whichever window is in front.
    fn send(strokes: &[(u16, bool)]) -> Result<()> {
        let inputs: Vec<INPUT> = strokes
            .iter()
            .map(|(code, down)| {
                // SAFETY: looks the key up in the keyboard's layout.
                let scan = unsafe { MapVirtualKeyW(*code as u32, MAPVK_VK_TO_VSC) } as u16;
                INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: *code, wScan: scan, dwFlags: if *down { 0 } else { KEYEVENTF_KEYUP }, time: 0, dwExtraInfo: 0 } } }
            })
            .collect();
        // SAFETY: the list is as long, and each of the size, it is told.
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            bail!("Windows took {sent} of {} key events: {}", inputs.len(), std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// Whether `window` becomes the one in front within half a second.
    fn comes_to_front(window: HWND) -> bool {
        let until = Instant::now() + Duration::from_millis(500);
        loop {
            // SAFETY: only reads.
            if unsafe { GetForegroundWindow() } == window {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Bring `window` to the front, where the keyboard's keys go.
    fn front(window: HWND) -> Result<()> {
        // SAFETY: each of these takes a window and does nothing to one
        // that has gone.
        unsafe {
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            if GetForegroundWindow() == window {
                return Ok(());
            }
            SetForegroundWindow(window);
        }
        if comes_to_front(window) {
            return Ok(());
        }
        // Windows lets a program choose the window in front only in some
        // cases, one of them that it made the last key press. So Alt is
        // pressed and let go, which types nothing, and it is asked again.
        send(&[(VK_MENU, true), (VK_MENU, false)])?;
        // SAFETY: as above.
        unsafe { SetForegroundWindow(window) };
        if comes_to_front(window) {
            return Ok(());
        }
        // Still not: the window in front belongs to a program that has not
        // been typed in (a Display filling a monitor, say). A thread that
        // shares the input of the one in front may choose, so this thread
        // joins it for the asking.
        // SAFETY: the threads are joined and parted here; the calls take
        // windows and thread numbers and do nothing to ones that have gone.
        unsafe {
            let me = GetCurrentThreadId();
            let theirs = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
            let joined = theirs != 0 && theirs != me && AttachThreadInput(me, theirs, 1) != 0;
            BringWindowToTop(window);
            SetForegroundWindow(window);
            if joined {
                AttachThreadInput(me, theirs, 0);
            }
        }
        if comes_to_front(window) {
            return Ok(());
        }
        // Last, as taking it from the taskbar and back does.
        // SAFETY: as above.
        unsafe {
            ShowWindow(window, SW_MINIMIZE);
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
        if !comes_to_front(window) {
            bail!("Windows would not bring the tool's window to the front, so no key can be pressed in it");
        }
        Ok(())
    }

    /// Ask the process to close, as the X in each window's corner would.
    pub fn close(pid: u32) {
        for window in windows_of(pid) {
            // SAFETY: posting to a window that has gone does nothing.
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        }
    }

    /// Keep the computer and its screens awake, or with `on` false let
    /// them sleep again. It holds for the thread that asks, for as long
    /// as that thread lives.
    pub fn awake(on: bool) {
        let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
        // SAFETY: takes flags only.
        unsafe { SetThreadExecutionState(state) };
    }

    /// What Ctrl+C sets.
    static STOP: OnceLock<&'static AtomicBool> = OnceLock::new();

    unsafe extern "system" fn on_ctrl(_: u32) -> BOOL {
        if let Some(stop) = STOP.get() {
            stop.store(true, Ordering::Relaxed);
        }
        // Dealt with: Windows does not go on to end the program.
        1
    }

    /// Have Ctrl+C, Ctrl+Break and the console closing set `stop`, and
    /// not end the program where it stands.
    pub fn stop_on_ctrl_c(stop: &'static AtomicBool) {
        if STOP.set(stop).is_ok() {
            // SAFETY: the handler only stores to an atomic. Windows calls
            // it on a thread of its own.
            unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
        }
    }

    pub struct Screen {
        /// The tool's process, which changes when it is started again.
        pid: Arc<AtomicU32>,
        /// The monitor to read, counted from 1 in the order of
        /// [`monitors`].
        monitor: u32,
    }

    impl Screen {
        pub fn of(pid: Arc<AtomicU32>, monitor: u32) -> Screen {
            real_pixels();
            Screen { pid, monitor: monitor.max(1) }
        }

        /// How many windows the tool has showing. A Display's output is
        /// one of them, as its controls are.
        pub fn windows(&self) -> Result<usize> {
            Ok(windows_of(self.pid.load(Ordering::Relaxed)).len())
        }

        /// Nothing to do: a window draws wherever the pointer is, and
        /// `press` brings the tool to the front when it has keys for it.
        pub fn focus(&self) -> Result<()> {
            Ok(())
        }

        /// Bring the tool's main window to the front: where an operator
        /// types, and not the output a Display fills a monitor with.
        pub fn focus_main(&self) -> Result<()> {
            let windows = windows_of(self.pid.load(Ordering::Relaxed));
            let monitors = monitors();
            let fills = |w: &HWND| bounds(*w).is_some_and(|r| monitors.iter().any(|m| r.left <= m.left && r.top <= m.top && r.right >= m.left + m.width && r.bottom >= m.top + m.height));
            // A window with an owner is a dialog or a menu of another.
            // SAFETY: only reads.
            let own = |w: &HWND| unsafe { GetWindow(*w, GW_OWNER) }.is_null();
            let main = windows.iter().find(|w| own(w) && !fills(w)).or_else(|| windows.iter().find(|w| own(w))).or(windows.first());
            front(*main.context("no window is showing")?)
        }

        /// Press the keys in order and let them go in reverse, in the
        /// tool: `[Shift, Space]` is Shift+Space.
        pub fn press(&self, keys: &[Key]) -> Result<()> {
            // SAFETY: only reads.
            let in_front = unsafe { GetForegroundWindow() };
            if in_front.is_null() || owner(in_front) != self.pid.load(Ordering::Relaxed) {
                self.focus_main()?;
            }
            send(&strokes(keys))?;
            // Time for the tool to take them before another window is
            // brought to the front.
            std::thread::sleep(Duration::from_millis(30));
            Ok(())
        }

        /// Keep the tool's windows that fill a monitor above the others
        /// there: a Display given the main monitor shares it with the
        /// tools' own windows, which are brought to the front to be typed
        /// in and would be what is read off it. Typing still goes to the
        /// window in front.
        fn keep_output_on_top(&self) {
            let monitors = monitors();
            for window in windows_of(self.pid.load(Ordering::Relaxed)) {
                if bounds(window).is_some_and(|r| monitors.iter().any(|m| r.left <= m.left && r.top <= m.top && r.right >= m.left + m.width && r.bottom >= m.top + m.height)) {
                    // SAFETY: takes a window and does nothing to one that
                    // has gone; it is neither moved, sized nor typed in.
                    unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
                }
            }
        }

        /// What the monitor shows now.
        pub fn grab(&self) -> Result<Picture> {
            self.keep_output_on_top();
            let monitors = monitors();
            let m = monitors.get(self.monitor as usize - 1).with_context(|| format!("there is no monitor {}", self.monitor))?;
            let (width, height) = (m.width.max(0) as usize, m.height.max(0) as usize);
            let mut pixels = vec![0u8; width * height * 4];
            // SAFETY: each object made here is let go of here. The bitmap
            // is not selected into a device context when its bits are
            // read, as GetDIBits asks, and the buffer has the four bytes
            // a pixel the header asks for.
            let read = unsafe {
                let screen = GetDC(std::ptr::null_mut());
                if screen.is_null() {
                    bail!("the desktop could not be read");
                }
                let memory = CreateCompatibleDC(screen);
                let bitmap = CreateCompatibleBitmap(screen, m.width, m.height);
                let mut read = false;
                if !memory.is_null() && !bitmap.is_null() {
                    let before = SelectObject(memory, bitmap);
                    // With CAPTUREBLT, windows drawn over the others
                    // (layered ones) are in the picture too.
                    let copied = BitBlt(memory, 0, 0, m.width, m.height, screen, m.left, m.top, SRCCOPY | CAPTUREBLT) != 0;
                    SelectObject(memory, before);
                    let mut info: BITMAPINFO = std::mem::zeroed();
                    info.bmiHeader.biSize = std::mem::size_of_val(&info.bmiHeader) as u32;
                    info.bmiHeader.biWidth = m.width;
                    // A height above 0 asks for the bottom row first.
                    info.bmiHeader.biHeight = m.height;
                    info.bmiHeader.biPlanes = 1;
                    info.bmiHeader.biBitCount = 32;
                    info.bmiHeader.biCompression = BI_RGB;
                    read = copied && GetDIBits(screen, bitmap, 0, m.height as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS) == m.height;
                }
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                if !memory.is_null() {
                    DeleteDC(memory);
                }
                ReleaseDC(std::ptr::null_mut(), screen);
                read
            };
            if !read {
                bail!("monitor {} could not be read", self.monitor);
            }
            picture(width, height, &pixels).with_context(|| format!("monitor {} has no size", self.monitor))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_down_in_order_and_come_up_in_reverse() {
        assert_eq!(strokes(&[Key::Shift, Key::Space]), [(0x10, true), (0x20, true), (0x20, false), (0x10, false)]);
        assert_eq!(strokes(&[Key::Secondary, Key::S]), [(0x11, true), (0x53, true), (0x53, false), (0x11, false)]);
        assert_eq!(strokes(&[]), []);
    }

    #[test]
    fn a_bottom_up_picture_is_turned_the_right_way_up() {
        // Two wide and two high: the bottom row first, as a DIB has it.
        let dib = [1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0, 10, 11, 12, 0];
        let p = picture(2, 2, &dib).unwrap();
        assert_eq!((p.width, p.height), (2, 2));
        assert_eq!(p.bgra, [7, 8, 9, 255, 10, 11, 12, 255, 1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(picture(2, 2, &dib[..12]).is_none());
        assert!(picture(0, 2, &dib).is_none());
    }

    #[test]
    fn sha1_is_as_the_standard_has_it() {
        let hex = |bytes: [u8; 20]| bytes.iter().map(|v| format!("{v:02x}")).collect::<String>();
        assert_eq!(hex(sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        // Longer than one block.
        assert_eq!(hex(sha1(&[b'a'; 200])), "e61cfffe0d9195a525fc6cf06ca2d77119c24a40");
    }

    // The id was worked out apart from this code, from the same rule.
    #[test]
    fn a_monitor_has_the_id_gpui_gives_it() {
        let mut device = [0u16; 32];
        for (unit, c) in device.iter_mut().zip(r"\\.\DISPLAY1".encode_utf16()) {
            *unit = c;
        }
        assert_eq!(id(&device), "78692035-3a04-52f3-a2bf-1133155ae828");
    }
}
