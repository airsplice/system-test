//! A tool's window on a Mac: keys posted to its process, and what a
//! monitor shows read with `screencapture`.
//!
//! Written from Apple's documentation and type-checked on Linux. It has
//! not been run: nothing here is known to work until someone runs it on a
//! Mac.
//!
//! macOS asks the person at the keyboard for two permissions, both for
//! the program that starts the test (Terminal, iTerm, an IDE), in System
//! Settings > Privacy & Security: Accessibility, to press keys in another
//! app, and Screen Recording, to read what a monitor shows.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{Context as _, Result, bail};

use crate::picture::Picture;
use crate::screen::Key;

type Ref = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
    static kAXTrustedCheckOptionPrompt: Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventPostToPid(pid: i32, event: Ref);
    fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> Ref;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowLayer: Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Ref);
    fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, key_calls: Ref, value_calls: Ref) -> Ref;
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> bool;
    fn CFUUIDCreateString(allocator: Ref, uuid: Ref) -> Ref;
    fn CFStringGetCString(string: Ref, buffer: *mut u8, size: isize, encoding: u32) -> bool;
}

/// The sRGB profile every Mac has.
const SRGB: &str = "/System/Library/ColorSync/Profiles/sRGB Profile.icc";

const SHIFT: u64 = 0x0002_0000;
const COMMAND: u64 = 0x0010_0000;
/// kCFNumberSInt32Type.
const INT32: isize = 3;
/// kCFStringEncodingUTF8.
const UTF8: u32 = 0x0800_0100;
/// kCGWindowListOptionOnScreenOnly.
const ON_SCREEN: u32 = 1;

/// The key's virtual key code on a Mac keyboard; none for a modifier.
fn code(key: Key) -> Option<u16> {
    match key {
        Key::Space => Some(49),
        Key::S => Some(1),
        Key::Shift | Key::Secondary => None,
    }
}

/// The modifier flags `keys` hold down.
fn flags(keys: &[Key]) -> u64 {
    keys.iter().fold(0, |f, k| match k {
        Key::Shift => f | SHIFT,
        Key::Secondary => f | COMMAND,
        _ => f,
    })
}

/// The monitors in use, the main one first.
pub fn monitors() -> Vec<u32> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: the list has room for the 16 it is told of.
    if unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) } != 0 {
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())].to_vec()
}

/// The id the tools know a monitor by: GPUI's, which is the system's
/// UUID for it in lower case.
pub fn uuid(monitor: u32) -> Option<String> {
    // SAFETY: each object made here is released here; the buffer is as
    // long as CFStringGetCString is told.
    unsafe {
        let uuid = CGDisplayCreateUUIDFromDisplayID(monitor);
        if uuid.is_null() {
            return None;
        }
        let text = CFUUIDCreateString(std::ptr::null(), uuid);
        CFRelease(uuid);
        if text.is_null() {
            return None;
        }
        let mut buffer = [0u8; 64];
        let ok = CFStringGetCString(text, buffer.as_mut_ptr(), buffer.len() as isize, UTF8);
        CFRelease(text);
        let end = buffer.iter().position(|b| *b == 0)?;
        ok.then(|| String::from_utf8_lossy(&buffer[..end]).to_lowercase())
    }
}

/// Whether this program may press keys in other apps.
pub fn may_press_keys() -> bool {
    // SAFETY: takes nothing and only reads.
    unsafe { AXIsProcessTrusted() }
}

/// Ask macOS for leave to press keys in other apps, for the app this
/// program runs in (the terminal): macOS shows its own question, with a
/// button that opens the right page of System Settings and the app
/// already in the list there to be switched on. Then the page is opened
/// in any case. True when leave is already given.
pub fn ask_to_press_keys() -> bool {
    // SAFETY: a dictionary of one constant key and value, made, handed to
    // the question and released.
    let trusted = unsafe {
        let (keys, values) = ([kAXTrustedCheckOptionPrompt], [kCFBooleanTrue]);
        let options = CFDictionaryCreate(std::ptr::null(), keys.as_ptr(), values.as_ptr(), 1, &raw const kCFTypeDictionaryKeyCallBacks as Ref, &raw const kCFTypeDictionaryValueCallBacks as Ref);
        let trusted = AXIsProcessTrustedWithOptions(options);
        if !options.is_null() {
            CFRelease(options);
        }
        trusted
    };
    if !trusted {
        let _ = std::process::Command::new("open").arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility").status();
    }
    trusted
}

pub struct Screen {
    /// The tool's process, which changes when it is started again.
    pid: Arc<AtomicU32>,
    /// The monitor to read, counted from 1 as `screencapture -D` does.
    monitor: u32,
}

impl Screen {
    pub fn of(pid: Arc<AtomicU32>, monitor: u32) -> Screen {
        Screen { pid, monitor: monitor.max(1) }
    }

    /// How many ordinary windows the tool has on screen.
    pub fn windows(&self) -> Result<usize> {
        let pid = self.pid.load(Ordering::Relaxed) as i32;
        // SAFETY: the list is released once counted; its values are
        // borrowed from it and read before that.
        unsafe {
            let list = CGWindowListCopyWindowInfo(ON_SCREEN, 0);
            if list.is_null() {
                bail!("the window list could not be read");
            }
            let mut n = 0;
            for i in 0..CFArrayGetCount(list) {
                let window = CFArrayGetValueAtIndex(list, i);
                let number = |key: Ref| {
                    let mut v = 0i32;
                    let value = CFDictionaryGetValue(window, key);
                    (!value.is_null() && CFNumberGetValue(value, INT32, (&raw mut v).cast())).then_some(v)
                };
                // Layer 0 is where apps' own windows are: not the menu
                // bar, the Dock or a status item.
                if number(kCGWindowOwnerPID) == Some(pid) && number(kCGWindowLayer) == Some(0) {
                    n += 1;
                }
            }
            CFRelease(list);
            Ok(n)
        }
    }

    /// Nothing to do: keys go to the tool's process, wherever the
    /// pointer and the front window are.
    pub fn focus(&self) -> Result<()> {
        Ok(())
    }

    pub fn focus_main(&self) -> Result<()> {
        Ok(())
    }

    /// Press the keys together in the tool: `[Shift, Space]` is
    /// Shift+Space.
    pub fn press(&self, keys: &[Key]) -> Result<()> {
        let pid = self.pid.load(Ordering::Relaxed) as i32;
        let held = flags(keys);
        for key in keys.iter().filter_map(|k| code(*k)) {
            for down in [true, false] {
                // SAFETY: the event is made, posted and released here.
                unsafe {
                    let event = CGEventCreateKeyboardEvent(std::ptr::null(), key, down);
                    if event.is_null() {
                        bail!("a key event could not be made");
                    }
                    CGEventSetFlags(event, held);
                    CGEventPostToPid(pid, event);
                    CFRelease(event);
                }
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        }
        Ok(())
    }

    /// What the monitor shows now.
    pub fn grab(&self) -> Result<Picture> {
        let file = std::env::temp_dir().join(format!("airsplice-system-test-{}-{}.png", std::process::id(), self.monitor));
        let status = std::process::Command::new("screencapture").args(["-x", "-t", "png", "-D", &self.monitor.to_string()]).arg(&file).status().context("running screencapture")?;
        if !status.success() {
            bail!("screencapture could not read monitor {}", self.monitor);
        }
        // A capture is in the monitor's own colours, with its profile in
        // the file: on a wide-gamut screen sRGB red (255, 0, 0) reads as
        // (234, 51, 35). Matching the file to sRGB gives back the colours
        // the tools were asked for. Left as it is if that fails.
        let _ = std::process::Command::new("sips").args(["--matchTo", SRGB]).arg(&file).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
        let read = std::io::BufReader::new(std::fs::File::open(&file)?);
        let _ = std::fs::remove_file(&file);
        let mut decoder = png::Decoder::new(read);
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info()?;
        let mut pixels = vec![0; reader.output_buffer_size().context("the capture is too large")?];
        let info = reader.next_frame(&mut pixels)?;
        let step = match info.color_type {
            png::ColorType::Rgba => 4,
            png::ColorType::Rgb => 3,
            other => bail!("the capture is {other:?}, not colour"),
        };
        let (width, height) = (info.width as usize, info.height as usize);
        let bgra = pixels[..width * height * step].chunks_exact(step).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        Ok(Picture { width, height, bgra })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_are_flags_and_the_rest_are_keys() {
        assert_eq!(flags(&[Key::Shift, Key::Space]), SHIFT);
        assert_eq!(flags(&[Key::Secondary, Key::S]), COMMAND);
        assert_eq!((code(Key::Space), code(Key::S), code(Key::Shift)), (Some(49), Some(1), None));
    }
}
