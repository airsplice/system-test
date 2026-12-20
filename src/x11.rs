//! The X server a tool runs on: pressing keys as a keyboard would (the
//! XTEST extension), and reading what is on its screen.

use anyhow::{Context as _, Result, bail};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, ImageFormat, InputFocus, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MapState};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::picture::Picture;
use crate::screen::Key;

fn keysym(key: Key) -> u32 {
    match key {
        Key::Space => 0x20,
        Key::Shift => 0xffe1,
        Key::Secondary => 0xffe3,
        Key::S => 0x73,
    }
}

pub struct Screen {
    conn: RustConnection,
    root: u32,
    size: (u16, u16),
}

impl Screen {
    /// Connect to the X server called `display` (`:90`).
    pub fn connect(display: &str) -> Result<Screen> {
        let (conn, n) = x11rb::connect(Some(display)).with_context(|| format!("connecting to the X server {display}"))?;
        let screen = &conn.setup().roots[n];
        let (root, size) = (screen.root, (screen.width_in_pixels, screen.height_in_pixels));
        Ok(Screen { conn, root, size })
    }

    /// How many windows are showing.
    pub fn windows(&self) -> Result<usize> {
        let tree = self.conn.query_tree(self.root)?.reply()?;
        let mut n = 0;
        for w in tree.children {
            if self.conn.get_window_attributes(w)?.reply().is_ok_and(|a| a.map_state == MapState::VIEWABLE) {
                n += 1;
            }
        }
        Ok(n)
    }

    /// Give the keyboard to the tool's window: with no window manager on
    /// the server, nothing else does.
    pub fn focus(&self) -> Result<()> {
        let tree = self.conn.query_tree(self.root)?.reply()?;
        // The last child is the topmost.
        for w in tree.children.into_iter().rev() {
            if self.conn.get_window_attributes(w)?.reply().is_ok_and(|a| a.map_state == MapState::VIEWABLE) {
                self.conn.set_input_focus(InputFocus::POINTER_ROOT, w, x11rb::CURRENT_TIME)?;
                self.conn.warp_pointer(x11rb::NONE, w, 0, 0, 0, 0, 40, 40)?;
                self.conn.flush()?;
                return Ok(());
            }
        }
        bail!("no window is showing")
    }

    /// Give the keyboard to the tool's first window, its main one: where
    /// an operator types, whatever is in front of it.
    pub fn focus_main(&self) -> Result<()> {
        let tree = self.conn.query_tree(self.root)?.reply()?;
        for w in tree.children {
            let viewable = self.conn.get_window_attributes(w)?.reply().is_ok_and(|a| a.map_state == MapState::VIEWABLE);
            // Not the 1 by 1 windows toolkits keep for themselves.
            if viewable && self.conn.get_geometry(w)?.reply().is_ok_and(|g| g.width > 16 && g.height > 16) {
                self.conn.set_input_focus(InputFocus::POINTER_ROOT, w, x11rb::CURRENT_TIME)?;
                self.conn.flush()?;
                return Ok(());
            }
        }
        bail!("no window is showing")
    }

    fn keycode(&self, keysym: u32) -> Result<u8> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let per = map.keysyms_per_keycode as usize;
        map.keysyms.chunks(per).position(|syms| syms.first() == Some(&keysym)).map(|i| min + i as u8).with_context(|| format!("the keyboard has no key for keysym {keysym:#x}"))
    }

    /// Press the keys in order and let them go in reverse:
    /// `[Shift, Space]` is Shift+Space.
    pub fn press(&self, keys: &[Key]) -> Result<()> {
        let codes = keys.iter().map(|k| self.keycode(keysym(*k))).collect::<Result<Vec<u8>>>()?;
        for c in &codes {
            self.conn.xtest_fake_input(KEY_PRESS_EVENT, *c, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
        }
        for c in codes.iter().rev() {
            self.conn.xtest_fake_input(KEY_RELEASE_EVENT, *c, x11rb::CURRENT_TIME, self.root, 0, 0, 0)?;
        }
        self.conn.flush()?;
        // A reply proves the server took them.
        self.conn.get_input_focus()?.reply()?;
        Ok(())
    }

    /// What is on the screen.
    pub fn grab(&self) -> Result<Picture> {
        let (w, h) = self.size;
        let image = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, w, h, !0)?.reply()?;
        let (w, h) = (w as usize, h as usize);
        if image.data.len() < w * h * 4 {
            bail!("the screen is not 32 bits a pixel ({} bytes for {w}x{h})", image.data.len());
        }
        // The spare byte is not alpha: the screen is opaque.
        let mut bgra = image.data;
        bgra.truncate(w * h * 4);
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        Ok(Picture { width: w, height: h, bgra })
    }
}
