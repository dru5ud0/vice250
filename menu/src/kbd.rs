//! Vice250 keyboard input.
//!
//! A dependency-free Linux evdev reader for the physical keyboard, used by the
//! phone menu so a search query can be typed.  It scans /dev/input/event* for
//! keyboard nodes (sysfs name containing "Keyboard", or the device exposes the
//! KEY_A capability), skips the DualSense that vice250-layer/src/input.rs
//! already owns, and reads events non-blocking in the same style as that file.
//!
//! Unprivileged reality: udev deliberately does not tag keyboards with
//! "uaccess", so /dev/input/event* keyboard nodes stay root:input 0660 and a
//! normal-user menu process gets EACCES.  When every keyboard node is denied we
//! fall back to polling XQueryKeymap() on $DISPLAY (the Xwayland display the
//! game window already lives on), which needs no privileges and still sees keys
//! while the game's X11 window has focus.  evdev is always preferred when it is
//! readable: it needs no DISPLAY and also works when the window is unfocused.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::raw::{c_char, c_int, c_ulong, c_void};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

const O_NONBLOCK: i32 = 0o4000;
/// struct input_event on x86_64 Linux: timeval (16) + type (2) + code (2) + value (4).
const INPUT_EVENT_SIZE: usize = 24;
const EV_KEY: u16 = 1;

// Linux KEY_* scancodes (<linux/input-event-codes.h>).
const KEY_ESC: u16 = 1;
const KEY_1: u16 = 2;
const KEY_9: u16 = 10;
const KEY_0: u16 = 11;
const KEY_MINUS: u16 = 12;
const KEY_BACKSPACE: u16 = 14;
const KEY_UP: u16 = 103;
const KEY_DOWN: u16 = 108;
const KEY_LEFT: u16 = 105;
const KEY_RIGHT: u16 = 106;
const KEY_ENTER: u16 = 28;
const KEY_KPENTER: u16 = 96;
const KEY_TAB: u16 = 15;
const KEY_A: u16 = 30;
const KEY_L: u16 = 38;
const KEY_SEMICOLON: u16 = 39;
const KEY_APOSTROPHE: u16 = 40;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_Z: u16 = 44;
const KEY_M: u16 = 50;
const KEY_COMMA: u16 = 51;
const KEY_DOT: u16 = 52;
const KEY_SLASH: u16 = 53;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_KPASTERISK: u16 = 55;
const KEY_SPACE: u16 = 57;
const KEY_F1: u16 = 59;

// X11 keysyms accepted from the fallback path (X11/keysymdef.h).
const XK_BACKSPACE: c_ulong = 0xff08;
const XK_ESCAPE: c_ulong = 0xff1b;
const XK_F1: c_ulong = 0xffbe;
const XK_UP: c_ulong = 0xff52;
const XK_DOWN: c_ulong = 0xff54;
const XK_LEFT: c_ulong = 0xff51;
const XK_RIGHT: c_ulong = 0xff53;
const XK_RETURN: c_ulong = 0xff0d;
const XK_TAB: c_ulong = 0xff09;
const XK_KP_MULTIPLY: c_ulong = 0xffaa;
// X keycodes of Shift_L/Shift_R on the standard evdev keymap (42/54 + 8).
const X_SHIFT_L: u16 = 50;
const X_SHIFT_R: u16 = 62;

/// Two interfaces of one USB keyboard can both report a keypress; ignore an
/// identical code seen from another node within this window.
const DEDUPE: Duration = Duration::from_millis(40);

/// One typed key, already translated from a scancode/keysym.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Tab,
    Backspace,
    Escape,
    F1,
}

struct Evdev {
    file: File,
    path: String,
    name: String,
    dead: bool,
}

struct X11State {
    display: *mut c_void,
    last: [u8; 32],
    shift: bool,
}

/// Non-blocking keyboard reader (evdev preferred, X11 keymap fallback).
pub struct Keyboard {
    evdev: Vec<Evdev>,
    x11: Option<X11State>,
    shift: bool,
    last_press: Vec<(u16, Instant)>,
    evdev_denied: Vec<String>,
    retry_at: Option<Instant>,
    description: String,
}

impl Keyboard {
    /// Open the first readable keyboard source; inert (with retry) on failure.
    pub fn open() -> Keyboard {
        let mut kb = Keyboard {
            evdev: Vec::new(),
            x11: None,
            shift: false,
            last_press: Vec::new(),
            evdev_denied: Vec::new(),
            retry_at: None,
            description: String::new(),
        };
        kb.reopen();
        kb
    }

    /// One-line diagnostics for the menu log: path + device name, or why none.
    pub fn describe(&self) -> &str {
        if self.description.is_empty() {
            "none"
        } else {
            &self.description
        }
    }

    /// Human-readable remediation when evdev was denied and X11 is in use.
    pub fn hint(&self) -> Option<String> {
        if !self.evdev.is_empty() || self.x11.is_none() || self.evdev_denied.is_empty() {
            return None;
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        let paths: Vec<&str> = self
            .evdev_denied
            .iter()
            .filter_map(|line| line.split(' ').next())
            .collect();
        Some(format!(
            "keyboard evdev is not readable ({}); using the X11 fallback. Fix: sudo setfacl -m u:{user}:rw {}",
            self.evdev_denied.join("; "),
            paths.join(" ")
        ))
    }

    /// Drain all pending keys without blocking.
    pub fn poll(&mut self) -> Vec<Key> {
        let mut out = Vec::new();
        if let Some(at) = self.retry_at {
            if Instant::now() >= at {
                self.reopen();
            }
        }
        if let Some(x) = self.x11.as_mut() {
            x.poll(&mut out);
        }
        self.poll_evdev(&mut out);
        out
    }

    fn reopen(&mut self) {
        self.evdev_denied.clear();
        self.evdev = Self::open_evdev(&mut self.evdev_denied);
        self.x11 = if self.evdev.is_empty() { X11State::open() } else { None };
        self.description = self.describe_now();
        self.retry_at = if self.evdev.is_empty() && self.x11.is_none() {
            Some(Instant::now() + Duration::from_secs(5))
        } else {
            None
        };
    }

    fn describe_now(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for node in &self.evdev {
            parts.push(format!("evdev {} (\"{}\")", node.path, node.name.trim()));
        }
        if self.x11.is_some() {
            parts.push(format!(
                "x11 keymap fallback (DISPLAY={})",
                std::env::var("DISPLAY").unwrap_or_else(|_| "?".into())
            ));
        }
        if self.x11.is_some() && !self.evdev_denied.is_empty() {
            let paths: Vec<&str> = self
                .evdev_denied
                .iter()
                .filter_map(|line| line.split(' ').next())
                .collect();
            parts.push(format!("evdev denied: {}", paths.join(", ")));
        }
        if parts.is_empty() {
            if self.evdev_denied.is_empty() {
                "none (no keyboard device found under /dev/input)".to_string()
            } else {
                format!("none (evdev denied: {})", self.evdev_denied.join(", "))
            }
        } else {
            parts.join(" + ")
        }
    }

    fn open_evdev(denied: &mut Vec<String>) -> Vec<Evdev> {
        let mut out: Vec<Evdev> = Vec::new();
        let mut candidates: Vec<(u32, String, String)> = Vec::new();
        for (number, path) in event_nodes() {
            let name = sysfs_name(number).unwrap_or_default();
            let lower = name.to_ascii_lowercase();
            if lower.contains("dualsense")
                || lower.contains("sony interactive")
                || lower.contains("gamepad")
                || lower.contains("xbox")
            {
                continue; // input.rs already owns the controller
            }
            if !lower.contains("keyboard") && !sysfs_has_key_a(number) {
                continue;
            }
            candidates.push((number, path, name));
        }
        // Devices whose name says "Keyboard" first, then numeric event order.
        candidates.sort_by_key(|(number, _, name)| {
            (!name.to_ascii_lowercase().contains("keyboard"), *number)
        });
        for (_, path, name) in candidates {
            match OpenOptions::new()
                .read(true)
                .custom_flags(O_NONBLOCK)
                .open(&path)
            {
                Ok(file) => {
                    let mut node = Evdev { file, path, name, dead: false };
                    node.drain();
                    out.push(node);
                }
                Err(e) => denied.push(format!("{path} ({e})")),
            }
        }
        out
    }

    fn poll_evdev(&mut self, out: &mut Vec<Key>) {
        {
            let Keyboard { evdev, shift, last_press, .. } = self;
            for node in evdev.iter_mut() {
                if node.dead {
                    continue;
                }
                let mut buf = [0u8; INPUT_EVENT_SIZE * 64];
                loop {
                    match node.file.read(&mut buf) {
                        Ok(0) => {
                            node.dead = true;
                            break;
                        }
                        Ok(n) => {
                            for chunk in buf[..n].chunks_exact(INPUT_EVENT_SIZE) {
                                evdev_decode(chunk, shift, last_press, out);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            node.dead = true;
                            break;
                        }
                    }
                }
            }
            evdev.retain(|node| !node.dead);
        }
        if self.evdev.is_empty() && self.x11.is_none() {
            self.reopen();
        }
    }
}

impl Evdev {
    /// Drop events queued before we started listening.
    fn drain(&mut self) {
        let mut buf = [0u8; INPUT_EVENT_SIZE * 64];
        while let Ok(n) = self.file.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
    }
}

impl X11State {
    fn open() -> Option<X11State> {
        unsafe {
            let mut display = XOpenDisplay(std::ptr::null());
            if display.is_null() {
                // Started from a bare shell/SSH: recover the standard KWin
                // Xwayland display and its xauth file.
                if std::env::var_os("DISPLAY").is_none() {
                    std::env::set_var("DISPLAY", ":0");
                }
                if std::env::var_os("XAUTHORITY").is_none() {
                    let dir = format!("/run/user/{}", getuid());
                    if let Ok(entries) = fs::read_dir(&dir) {
                        for entry in entries.flatten() {
                            if entry.file_name().to_string_lossy().starts_with("xauth_") {
                                std::env::set_var("XAUTHORITY", entry.path());
                                break;
                            }
                        }
                    }
                }
                display = XOpenDisplay(std::ptr::null());
            }
            if display.is_null() {
                return None;
            }
            let mut last = [0u8; 32];
            XQueryKeymap(display, last.as_mut_ptr() as *mut c_char);
            Some(X11State { display, last, shift: false })
        }
    }

    fn poll(&mut self, out: &mut Vec<Key>) {
        let mut now = [0u8; 32];
        let ok = unsafe { XQueryKeymap(self.display, now.as_mut_ptr() as *mut c_char) };
        if ok == 0 {
            return;
        }
        self.shift = bit(&now, X_SHIFT_L) || bit(&now, X_SHIFT_R);
        for keycode in 8u16..=255 {
            if bit(&now, keycode) && !bit(&self.last, keycode) {
                if let Some(key) = self.decode(keycode as u8) {
                    out.push(key);
                }
            }
        }
        self.last = now;
    }

    fn decode(&self, keycode: u8) -> Option<Key> {
        let level = if self.shift { 1 } else { 0 };
        let sym = unsafe { XkbKeycodeToKeysym(self.display, keycode, 0, level) };
        keysym_to_key(sym)
    }
}

fn keysym_to_key(sym: c_ulong) -> Option<Key> {
    match sym {
        XK_BACKSPACE => Some(Key::Backspace),
        XK_ESCAPE => Some(Key::Escape),
        XK_F1 => Some(Key::F1),
        XK_UP => Some(Key::Up),
        XK_DOWN => Some(Key::Down),
        XK_LEFT => Some(Key::Left),
        XK_RIGHT => Some(Key::Right),
        XK_RETURN => Some(Key::Enter),
        XK_TAB => Some(Key::Tab),
        XK_KP_MULTIPLY => Some(Key::Char('*')),
        s if (0x20..=0x7e).contains(&s) => char::from_u32(s as u32).map(Key::Char),
        _ => None,
    }
}

fn bit(map: &[u8; 32], code: u16) -> bool {
    let index = code as usize;
    map[index / 8] & (1 << (index % 8)) != 0
}

fn evdev_decode(
    bytes: &[u8],
    shift: &mut bool,
    last_press: &mut Vec<(u16, Instant)>,
    out: &mut Vec<Key>,
) {
    let event_type = u16::from_ne_bytes([bytes[16], bytes[17]]);
    if event_type != EV_KEY {
        return;
    }
    let code = u16::from_ne_bytes([bytes[18], bytes[19]]);
    let value = i32::from_ne_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if code == KEY_LEFTSHIFT || code == KEY_RIGHTSHIFT {
        *shift = value != 0;
        return;
    }
    if value != 1 {
        return; // release (0) and autorepeat (2) are not a new keystroke
    }
    let now = Instant::now();
    if last_press
        .iter()
        .any(|(last_code, at)| *last_code == code && now.duration_since(*at) < DEDUPE)
    {
        return;
    }
    last_press.retain(|(_, at)| now.duration_since(*at) < Duration::from_secs(2));
    last_press.push((code, now));
    if let Some(key) = translate(code, *shift) {
        out.push(key);
    }
}

fn letter(base: u8, shift: bool) -> char {
    let ch = base as char;
    if shift {
        ch.to_ascii_uppercase()
    } else {
        ch
    }
}

fn translate(code: u16, shift: bool) -> Option<Key> {
    match code {
        KEY_UP => return Some(Key::Up),
        KEY_DOWN => return Some(Key::Down),
        KEY_LEFT => return Some(Key::Left),
        KEY_RIGHT => return Some(Key::Right),
        KEY_ENTER | KEY_KPENTER => return Some(Key::Enter),
        KEY_TAB => return Some(Key::Tab),
        _ => {}
    }
    let ch = match code {
        KEY_A..=KEY_L => letter(b'a' + (code - KEY_A) as u8, shift),
        KEY_Z..=KEY_M => letter(b"zxcvbnm"[(code - KEY_Z) as usize], shift),
        KEY_1..=KEY_9 => {
            let index = (code - KEY_1) as usize;
            if shift {
                "!@#$%^&*(".chars().nth(index)?
            } else {
                (b'1' + index as u8) as char
            }
        }
        KEY_0 => {
            if shift {
                ')'
            } else {
                '0'
            }
        }
        KEY_SPACE => ' ',
        KEY_SLASH => {
            if shift {
                '?'
            } else {
                '/'
            }
        }
        KEY_KPASTERISK => '*',
        KEY_MINUS => {
            if shift {
                '_'
            } else {
                '-'
            }
        }
        KEY_DOT => {
            if shift {
                '>'
            } else {
                '.'
            }
        }
        KEY_COMMA => {
            if shift {
                '<'
            } else {
                ','
            }
        }
        KEY_SEMICOLON => {
            if shift {
                ':'
            } else {
                ';'
            }
        }
        KEY_APOSTROPHE => {
            if shift {
                '"'
            } else {
                '\''
            }
        }
        _ => {
            return match code {
                KEY_BACKSPACE => Some(Key::Backspace),
                KEY_ESC => Some(Key::Escape),
                KEY_F1 => Some(Key::F1),
                _ => None,
            };
        }
    };
    Some(Key::Char(ch))
}

fn event_nodes() -> Vec<(u32, String)> {
    let mut nodes = Vec::new();
    if let Ok(entries) = fs::read_dir("/dev/input") {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(number) = name
                .strip_prefix("event")
                .and_then(|digits| digits.parse::<u32>().ok())
            else {
                continue;
            };
            nodes.push((number, format!("/dev/input/{name}")));
        }
    }
    nodes.sort_by_key(|(number, _)| *number);
    nodes
}

fn sysfs_name(number: u32) -> Option<String> {
    fs::read_to_string(format!("/sys/class/input/event{number}/device/name"))
        .ok()
        .map(|name| name.trim().to_string())
}

/// True when the KEY_A (30) bit is set in the device's key capability bitmap.
/// sysfs prints the bitmap as 64-bit words, most significant word first.
fn sysfs_has_key_a(number: u32) -> bool {
    let Ok(text) = fs::read_to_string(format!(
        "/sys/class/input/event{number}/device/capabilities/key"
    )) else {
        return false;
    };
    let words: Vec<u64> = text
        .split_whitespace()
        .filter_map(|word| u64::from_str_radix(word, 16).ok())
        .collect();
    const KEY_A_BIT: usize = 30;
    match words.len().checked_sub(1 + KEY_A_BIT / 64) {
        Some(index) => (words[index] >> (KEY_A_BIT % 64)) & 1 == 1,
        None => false,
    }
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut c_void;
    fn XQueryKeymap(display: *mut c_void, keys: *mut c_char) -> c_int;
    fn XkbKeycodeToKeysym(display: *mut c_void, keycode: u8, group: c_int, level: c_int) -> c_ulong;
}

extern "C" {
    fn getuid() -> u32;
}
