//! What differs between the Mac and Windows: folders, shortcut names, file names on disk, the
//! room the window's own buttons take, and the words for the machine. The Mac is the reference;
//! everywhere else in the app the wording and shortcuts are written the way the Mac shows them.

use std::borrow::Cow;
use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};

use rune::Mods;

const WINDOWS: bool = cfg!(windows);

/// Where the system keeps secrets, by the name its user knows.
pub const VAULT: &str = if WINDOWS { "Credential Manager" } else { "Keychain" };
pub const YOUR_DEVICE: &str = if WINDOWS { "your PC" } else { "your Mac" };
pub const TRASH: &str = if WINDOWS { "Move to Recycle Bin" } else { "Move to Trash" };
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub const REVEAL: &str = if WINDOWS { "Show in File Explorer" } else { "Show in Finder" };

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if WINDOWS { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The folder for the app's own data on Windows: it belongs to this PC, so it never roams.
pub fn windows_data_dir() -> Option<PathBuf> {
    if !WINDOWS {
        return None;
    }
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(home_dir()?.join("AppData").join("Local")))
        .map(|base| base.join("Matilde"))
}

/// Resolve links and relative parts. Windows answers with a \\?\ path, which its own shell and
/// people reading it can't use, so that is written the usual way where it means the same.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let resolved = std::fs::canonicalize(path)?;
    if !WINDOWS {
        return Ok(resolved);
    }
    Ok(resolved.to_str().and_then(plain_windows_path).map(PathBuf::from).unwrap_or(resolved))
}

/// \\?\C:\Notes as C:\Notes and \\?\UNC\server\share as \\server\share. Long paths need the
/// prefix and keep it.
fn plain_windows_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    let plain = match rest.strip_prefix(r"UNC\") {
        Some(share) => format!(r"\\{share}"),
        None if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        None => return None,
    };
    (plain.encode_utf16().count() < 240).then_some(plain)
}

// ---------------------------------------------------------------------------
// Names on disk
// ---------------------------------------------------------------------------

/// Windows refuses some characters a title may contain, such as the question mark in "What
/// now?". They are stored as the private characters other systems use for this too, and read
/// back unchanged, so a synced note keeps its name on every device.
const PRIVATE: u32 = 0xF000;

fn reserved(stem: &str) -> bool {
    let stem = stem.trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
}

fn encode_name(name: &str) -> Cow<'_, str> {
    if matches!(name, "." | "..") {
        return Cow::Borrowed(name);
    }
    let last = name.chars().count().saturating_sub(1);
    let is_reserved = reserved(name.split('.').next().unwrap_or(name));
    let hidden = |index: usize, character: char| {
        matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\')
            || (character as u32) < 0x20 && character != '\0'
            || (index == last && matches!(character, '.' | ' '))
            || (index == 0 && is_reserved)
    };
    if !name.chars().enumerate().any(|(index, character)| hidden(index, character)) {
        return Cow::Borrowed(name);
    }
    name.chars()
        .enumerate()
        .map(|(index, character)| {
            if hidden(index, character) {
                char::from_u32(PRIVATE + character as u32).unwrap_or('_')
            } else {
                character
            }
        })
        .collect()
}

fn decode_name(name: &str) -> String {
    name.chars()
        .map(|character| match (character as u32).checked_sub(PRIVATE) {
            Some(code @ 1..=0x7F) => char::from_u32(code).unwrap_or(character),
            _ => character,
        })
        .collect()
}

/// One part of a note's path as this system stores it.
pub fn disk_name(name: &str) -> Cow<'_, str> {
    if WINDOWS { encode_name(name) } else { Cow::Borrowed(name) }
}

/// The reverse of disk_name for a name read from a folder.
pub fn note_name(name: &str) -> String {
    if WINDOWS { decode_name(name) } else { name.to_string() }
}

/// A workspace-relative path below root.
pub fn disk_path(root: &Path, relative: &str) -> PathBuf {
    if !WINDOWS {
        return root.join(relative);
    }
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(disk_name(part).as_ref());
    }
    path
}

/// A file name to suggest in a save dialog.
pub fn suggested_name(name: &str) -> String {
    if !WINDOWS {
        return name.to_string();
    }
    let name = name.replace('"', "'").replace(['<', '>', ':', '|', '*', '\\'], "-").replace('?', "");
    if reserved(name.split('.').next().unwrap_or(&name)) { format!("_{name}") } else { name }
}

// ---------------------------------------------------------------------------
// The window's own frame
// ---------------------------------------------------------------------------

/// Hide the shadow and the close, minimize and zoom buttons of a window, or bring them back. The
/// system traces a see-through window's shadow around its first picture and keeps that outline
/// while the picture changes, so there is no shadow until the window is filled.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn show_window_frame(number: u32, shown: bool) {
    use rune_objc::runtime::{AnyObject, objc_bool};
    use rune_objc::{class, msg_send, sel};
    // SAFETY: called on the main thread with the app running. Every message is a plain AppKit one,
    // and each object is checked before it is used.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let window: *mut AnyObject = msg_send![app, windowWithWindowNumber: number as isize];
        if window.is_null() {
            return;
        }
        let _: () = msg_send![window, setHasShadow: objc_bool(shown)];
        if shown {
            // Traced again once the filled window has been drawn.
            let nothing: *mut AnyObject = std::ptr::null_mut();
            let _: () = msg_send![window, performSelector: sel!(invalidateShadow), withObject: nothing, afterDelay: 0.2f64];
        }
        for kind in 0usize..3 {
            let button: *mut AnyObject = msg_send![window, standardWindowButton: kind];
            if button.is_null() {
                continue;
            }
            if shown {
                let soft: *mut AnyObject = msg_send![button, animator];
                let _: () = msg_send![soft, setAlphaValue: 1.0f64];
            } else {
                let _: () = msg_send![button, setAlphaValue: 0.0f64];
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Shortcuts
// ---------------------------------------------------------------------------

/// A label with its shortcuts written the way this system writes them.
pub fn keys(label: &str) -> Cow<'_, str> {
    if WINDOWS { windows_keys(label) } else { Cow::Borrowed(label) }
}

fn windows_keys(label: &str) -> Cow<'_, str> {
    if !label.contains(['⌘', '⇧', '⌥', '⌃', '⌫']) {
        return Cow::Borrowed(label);
    }
    let mut out = String::with_capacity(label.len() + 16);
    let mut held = [false; 3];
    let mut rest = label;
    while let Some(character) = rest.chars().next() {
        rest = &rest[character.len_utf8()..];
        match character {
            '⌘' | '⌃' => held[0] = true,
            '⌥' => held[1] = true,
            '⇧' => held[2] = true,
            _ => {
                let any = held.contains(&true);
                for (down, name) in std::mem::take(&mut held).into_iter().zip(["Ctrl+", "Alt+", "Shift+"]) {
                    if down {
                        out.push_str(name);
                    }
                }
                if character == '⌫' {
                    out.push_str("Backspace");
                } else if any && character == 'R' && rest.starts_with("eturn") {
                    out.push_str("Enter");
                    rest = &rest["eturn".len()..];
                } else {
                    out.push(character);
                }
            }
        }
    }
    Cow::Owned(out)
}

/// Whether Control is held as a key of its own. Off the Mac it is the primary key, which Rune
/// reports as cmd and ctrl together, so there it never rules a shortcut out.
pub fn extra_control(mods: Mods) -> bool {
    cfg!(target_os = "macos") && mods.ctrl
}

// ---------------------------------------------------------------------------
// The window's own frame
// ---------------------------------------------------------------------------

/// Left padding of a top bar: room for the Mac's traffic lights, which Windows doesn't have.
pub fn leading_room(mac: f32) -> f32 {
    if WINDOWS { 14.0 } else { mac }
}

thread_local! {
    static TRAILING: Cell<f32> = const { Cell::new(0.0) };
}

/// Note the room the window being drawn gives its own buttons on the right.
pub fn look(trailing: f32) {
    TRAILING.set(if WINDOWS { trailing } else { 0.0 });
}

/// Right padding for a top bar: the Windows minimize, maximize and close buttons.
pub fn trailing_room() -> f32 {
    TRAILING.get()
}

/// Give the windows the icon build.rs puts in the exe, for the taskbar and Alt+Tab. The Mac takes
/// it from the bundle.
pub fn use_app_icon() {
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
}

/// The friendly welcome note, in this system's words.
pub fn welcome_text(text: &str) -> String {
    if !WINDOWS {
        return text.to_string();
    }
    windows_keys(text).replace("on your Mac", "on your PC")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_read_the_windows_way() {
        for (mac, windows) in [
            ("⌘N", "Ctrl+N"),
            ("⇧⌘B", "Ctrl+Shift+B"),
            ("⌥⌘V", "Ctrl+Alt+V"),
            ("Search · ⌘K", "Search · Ctrl+K"),
            ("Show sidebar · ⌘\\", "Show sidebar · Ctrl+\\"),
            ("⌘⌫ in sidebar", "Ctrl+Backspace in sidebar"),
            ("Previous match · ⇧Return", "Previous match · Shift+Enter"),
            ("⌘,", "Ctrl+,"),
            ("Use ⌘B and ⌘I for emphasis.", "Use Ctrl+B and Ctrl+I for emphasis."),
            ("Settings", "Settings"),
        ] {
            assert_eq!(windows_keys(mac), windows);
        }
    }

    #[test]
    fn titles_windows_refuses_survive_the_round_trip() {
        for name in ["What now?.md", "\"Yes\" | <no> *.md", "CON.md", "com1", "Notes.", "Trailing ", "a:b"] {
            let stored = encode_name(name);
            assert_ne!(stored, name);
            assert!(!stored.contains(['<', '>', ':', '"', '|', '?', '*', '\\']), "{name}");
            assert!(!stored.ends_with(['.', ' ']), "{name}");
            assert!(!reserved(stored.split('.').next().unwrap()), "{name}");
            assert_eq!(decode_name(&stored), name);
        }
        for name in ["Berlin.md", "Über — 本当？.md", ".assets", ".", "..", "Console.md", "Letter 2.md"] {
            assert_eq!(encode_name(name), name);
            assert_eq!(decode_name(name), name);
        }
    }

    #[test]
    fn verbatim_paths_are_written_plainly() {
        assert_eq!(plain_windows_path(r"\\?\C:\Notes\a").as_deref(), Some(r"C:\Notes\a"));
        assert_eq!(plain_windows_path(r"\\?\UNC\Mac\Home").as_deref(), Some(r"\\Mac\Home"));
        assert_eq!(plain_windows_path(r"\\?\Volume{1}\a"), None);
        assert_eq!(plain_windows_path(r"C:\Notes"), None);
        assert_eq!(plain_windows_path(&format!(r"\\?\C:\{}", "a".repeat(300))), None);
    }
}
