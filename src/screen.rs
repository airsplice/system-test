//! Where a tool's window is, whatever the computer: pressing keys in it
//! and reading what it shows. On Linux each tool has an X server of its
//! own (`x11`); on a Mac and on Windows they share the desktop (`mac`,
//! `win`).

/// A key, as the tools' shortcuts name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Space,
    Shift,
    /// The key shortcuts are made with: Control on Linux and Windows,
    /// Command on a Mac.
    Secondary,
    S,
}

#[cfg(target_os = "macos")]
pub use crate::mac::Screen;
#[cfg(target_os = "windows")]
pub use crate::win::Screen;
#[cfg(target_os = "linux")]
pub use crate::x11::Screen;
