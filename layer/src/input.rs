//! VICE250 payload - dependency-free Linux evdev gamepad reader.
//!
//! A tiny, std-only evdev client for the VICE250 menu layer. It opens a
//! DualSense (or Xbox-style / generic "Gamepad") controller under
//! /dev/input/event* in non-blocking mode and translates button edges into
//! Event values that the menu consumes once per frame.
//!
//! No external crates: the four libc calls needed (open, read, close, fcntl)
//! are declared directly, so this file drops into the cdylib layer without
//! pulling in libc.
//!
//! The reader is passive: it only reads evdev events, never creates a
//! virtual device and never grabs the controller, so it can run alongside
//! the game and its own gamepad handling (SDL, hidraw, ...).

#![allow(dead_code)]

use std::ffi::{c_void, CString};
use std::fs;
use std::io;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Linux input constants (linux/input-event-codes.h, linux/input.h)
// ---------------------------------------------------------------------------

const EV_KEY: u16 = 0x01;
const EV_ABS: u16 = 0x03;

// D-pad as discrete buttons (xpad-style / generic gamepads).
const BTN_DPAD_UP: u16 = 0x220;
const BTN_DPAD_DOWN: u16 = 0x221;
const BTN_DPAD_LEFT: u16 = 0x222;
const BTN_DPAD_RIGHT: u16 = 0x223;

// Face / shoulder / stick / menu buttons.
const BTN_SOUTH: u16 = 0x130; // DualSense cross / Xbox A
const BTN_EAST: u16 = 0x131; // DualSense circle / Xbox B
const BTN_NORTH: u16 = 0x133; // DualSense triangle / Xbox X
const BTN_WEST: u16 = 0x134; // DualSense square / Xbox Y
const BTN_SELECT: u16 = 0x13a;
const BTN_START: u16 = 0x13b;
const BTN_THUMBL: u16 = 0x13d; // L3
const BTN_THUMBR: u16 = 0x13e; // R3
const BTN_TL: u16 = 0x136; // L1
const BTN_TR: u16 = 0x137; // R1

// DualSense reports its d-pad as a hat switch (ABS_HAT0X/Y), not as
// BTN_DPAD_*. Both representations are accepted below.
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;

// open(2) / fcntl(2) constants (x86-64 Linux).
const O_RDONLY: i32 = 0;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0o4000;

// errno values (Linux x86-64). EWOULDBLOCK == EAGAIN.
const EINTR: i32 = 4;
const EAGAIN: i32 = 11;

// Name fragments of controllers this reader knows how to drive.
const NAME_MATCHES: [&str; 3] = ["dualsense", "xbox", "gamepad"];

// Required fallback when no named controller is present.
const FALLBACK_EVENT_NUM: u32 = 12;

// Highest key code we keep press state for (BTN_DPAD_* live at 0x220..0x223).
const KEY_STATE_LEN: usize = 0x240;

// struct input_event is 24 bytes on x86-64.
const INPUT_EVENT_SIZE: usize = 24;
const EVENTS_PER_READ: usize = 64;

// Minimum gap between two Toggle combos. Holding a combo can never re-fire
// because the per-combo latches clear only on release; this timer also
// rejects a release / re-press inside a quarter second.
const TOGGLE_DEBOUNCE_US: u64 = 250_000;

// Retry cadence for a controller that was missing or went to sleep.
const REOPEN_INTERVAL: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// libc FFI (deliberately no dependency on the libc crate)
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn open(path: *const i8, flags: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// One menu-level action produced by the controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    Toggle,
    CategoryPrev,
    CategoryNext,
    None,
}

/// Non-blocking reader for one evdev controller node.
pub struct Pad {
    fd: i32,
    path: String,
    name: String,
    pressed: [bool; KEY_STATE_LEN],
    l3_r3_latch: bool, r3_last_press: Option<Instant>,
    start_select_latch: bool,
    last_toggle_us: u64,
    hat_x: i32,
    hat_y: i32,
    retry_at: Option<Instant>,
}

impl Pad {
    /// Open the first controller found under /dev/input/event*.
    ///
    /// Preference order: any device whose sysfs name contains "DualSense",
    /// "Xbox" or "Gamepad" (first in numeric event order), then the required
    /// fallback /dev/input/event12. On failure an inert Pad is returned so the
    /// layer keeps working with menu input disabled.
    pub fn open() -> Pad {
        // A specific node can be forced (tests, or a pad the name scan misses).
        if let Ok(path) = std::env::var("KYTY_VICE250_PAD") {
            if !path.trim().is_empty() {
                if let Some(pad) = Self::from_path(path.trim()) {
                    return pad;
                }
                eprintln!("250cc-input: KYTY_VICE250_PAD={path} could not be opened; falling back to scan");
            }
        }
        if let Some(pad) = Self::scan() {
            return pad;
        }
        eprintln!(
            "250cc-input: no controller found (looked for DualSense/Xbox/Gamepad under /dev/input, then /dev/input/event{}); menu navigation disabled",
            FALLBACK_EVENT_NUM
        );
        let mut pad = Pad::inert();
        pad.retry_at = Some(Instant::now());
        pad
    }

    /// Path of the evdev node in use (diagnostics; empty for an inert pad).
    pub fn device_path(&self) -> &str {
        &self.path
    }

    /// Kernel device name read from sysfs (diagnostics; may be empty).
    pub fn device_name(&self) -> &str {
        &self.name
    }

    /// True while a readable evdev node is attached.
    pub fn is_open(&self) -> bool {
        self.fd >= 0
    }

    /// Drain all pending input without blocking and return the menu events.
    ///
    /// Safe to call once per frame: with O_NONBLOCK set it never waits for
    /// the controller and returns an empty Vec when nothing happened.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        if self.fd < 0 {
            self.try_reopen();
            if self.fd < 0 {
                return out;
            }
        }
        let mut buf = [0u8; INPUT_EVENT_SIZE * EVENTS_PER_READ];
        loop {
            let n = unsafe { read(self.fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n < 0 {
                let errno = io::Error::last_os_error().raw_os_error().unwrap_or(0);
                match errno {
                    EINTR => continue,
                    EAGAIN => break,
                    _ => {
                        // ENODEV / EIO / ...: the controller went away. Keep the
                        // remembered path and try to reopen it later.
                        self.shutdown();
                        break;
                    }
                }
            }
            if n == 0 {
                break; // EOF: node disappeared
            }
            let len = n as usize;
            let mut off = 0usize;
            while off + INPUT_EVENT_SIZE <= len {
                let ev = decode_event(&buf[off..off + INPUT_EVENT_SIZE]);
                off += INPUT_EVENT_SIZE;
                self.handle_event(&ev, &mut out);
            }
        }
        out
    }

    // -- construction / lifecycle ------------------------------------------

    fn inert() -> Pad {
        Pad {
            fd: -1,
            path: String::new(),
            name: String::new(),
            pressed: [false; KEY_STATE_LEN],
            l3_r3_latch: false, r3_last_press: None,
            start_select_latch: false,
            last_toggle_us: 0,
            hat_x: 0,
            hat_y: 0,
            retry_at: None,
        }
    }

    /// Open one explicit evdev node (used by KYTY_VICE250_PAD).
    fn from_path(path: &str) -> Option<Pad> {
        let c = std::ffi::CString::new(path).ok()?;
        let fd = unsafe { open(c.as_ptr(), O_RDONLY | O_NONBLOCK) };
        if fd < 0 {
            return None;
        }
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("event"))
            .and_then(|n| n.parse::<u32>().ok())
            .and_then(sysfs_device_name)
            .unwrap_or_default();
        Some(Pad::with_fd(fd, path.to_string(), name))
    }

    fn with_fd(fd: i32, path: String, name: String) -> Pad {
        let mut pad = Pad::inert();
        pad.fd = fd;
        pad.path = path;
        pad.name = name;
        pad
    }

    fn scan() -> Option<Pad> {
        let mut candidates: Vec<(String, String)> = Vec::new();
        for (num, path) in event_nodes() {
            if let Some(name) = sysfs_device_name(num) {
                let lower = name.to_ascii_lowercase();
                if NAME_MATCHES.iter().any(|needle| lower.contains(needle)) {
                    candidates.push((path, name));
                }
            }
        }
        let fallback_path = format!("/dev/input/event{}", FALLBACK_EVENT_NUM);
        if !candidates.iter().any(|(path, _)| *path == fallback_path) {
            let name = sysfs_device_name(FALLBACK_EVENT_NUM).unwrap_or_default();
            candidates.push((fallback_path, name));
        }
        for (path, name) in candidates {
            if let Some(fd) = open_nonblocking(&path) {
                let mut pad = Pad::with_fd(fd, path, name);
                pad.drain_stale();
                return Some(pad);
            }
        }
        None
    }

    /// Discard events queued before we started listening, so a button that was
    /// already held (or a stale release) cannot trigger a menu action.
    fn drain_stale(&mut self) {
        let mut buf = [0u8; INPUT_EVENT_SIZE * EVENTS_PER_READ];
        loop {
            let n = unsafe { read(self.fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }

    fn shutdown(&mut self) {
        if self.fd >= 0 {
            unsafe {
                close(self.fd);
            }
            self.fd = -1;
        }
        self.retry_at = Some(Instant::now() + REOPEN_INTERVAL);
    }

    fn try_reopen(&mut self) {
        if let Some(at) = self.retry_at {
            if Instant::now() < at {
                return;
            }
        }
        match Self::scan() {
            Some(pad) => *self = pad,
            None => self.retry_at = Some(Instant::now() + REOPEN_INTERVAL),
        }
    }

    // -- event interpretation ----------------------------------------------

    fn handle_event(&mut self, ev: &InputEvent, out: &mut Vec<Event>) {
        match ev.type_ {
            EV_KEY => self.handle_key(ev.code, ev.value, timestamp_us(ev), out),
            EV_ABS => self.handle_abs(ev.code, ev.value, timestamp_us(ev), out),
            _ => {}
        }
    }

    fn handle_key(&mut self, code: u16, value: i32, ts_us: u64, out: &mut Vec<Event>) {
        match value {
            0 => {
                // Release: no menu event, but re-arm the toggle combos.
                self.set_pressed(code, false);
                if code == BTN_THUMBR {
                    self.l3_r3_latch = false;
                }
                if code == BTN_START || code == BTN_SELECT {
                    self.start_select_latch = false;
                }
            }
            1 => {
                self.set_pressed(code, true);
                match code {
                    BTN_DPAD_UP => out.push(Event::Up),
                    BTN_DPAD_DOWN => out.push(Event::Down),
                    BTN_DPAD_LEFT => out.push(Event::Left),
                    BTN_DPAD_RIGHT => out.push(Event::Right),
                    BTN_TL => out.push(Event::CategoryPrev),
                    BTN_TR => out.push(Event::CategoryNext),
                    BTN_SOUTH => out.push(Event::Confirm),
                    BTN_EAST => out.push(Event::Back),
                    _ => {}
                }
                // Double-tap R3 -> Toggle (easy to find on a controller).
                if code == BTN_THUMBR {
                    let now = Instant::now();
                    if let Some(t) = self.r3_last_press {
                        if now.duration_since(t) < std::time::Duration::from_millis(400) {
                            self.push_toggle(ts_us, out);
                            self.r3_last_press = None;
                        } else {
                            self.r3_last_press = Some(now);
                        }
                    } else {
                        self.r3_last_press = Some(now);
                    }
                }
                // D-pad Left + R3 -> Toggle, once per press combo (debounced latch).
                // This avoids the in-game L3/R3 stick-click conflict.
                if self.hat_x == -1 && self.is_pressed(BTN_THUMBR) && !self.l3_r3_latch {
                    self.l3_r3_latch = true;
                    self.push_toggle(ts_us, out);
                }
                // START+SELECT -> Toggle, alternative to D-pad Left + R3.
                if self.is_pressed(BTN_START)
                    && self.is_pressed(BTN_SELECT)
                    && !self.start_select_latch
                {
                    self.start_select_latch = true;
                    self.push_toggle(ts_us, out);
                }
            }
            2 => {} // value 2 == autorepeat: state already latched, ignore
            _ => {}
        }
    }

    fn handle_abs(&mut self, code: u16, value: i32, ts_us: u64, out: &mut Vec<Event>) {
        match code {
            ABS_HAT0X => {
                let v = value.clamp(-1, 1);
                if v != self.hat_x {
                    self.hat_x = v;
                    if v == -1 && self.is_pressed(BTN_THUMBR) {
                        // D-pad Left + R3 is the menu toggle: do not also navigate.
                        if !self.l3_r3_latch {
                            self.l3_r3_latch = true;
                            self.push_toggle(ts_us, out);
                        }
                    } else {
                        match v {
                            -1 => out.push(Event::Left),
                            1 => out.push(Event::Right),
                            _ => {}
                        }
                        if v == 0 {
                            self.l3_r3_latch = false;
                        }
                    }
                }
            }
            ABS_HAT0Y => {
                let v = value.clamp(-1, 1);
                if v != self.hat_y {
                    self.hat_y = v;
                    match v {
                        -1 => out.push(Event::Up),
                        1 => out.push(Event::Down),
                        _ => {}
                    }
                }
            }
            _ => {} // sticks and triggers are not used by the menu
        }
    }

    fn push_toggle(&mut self, ts_us: u64, out: &mut Vec<Event>) {
        if self.last_toggle_us != 0
            && ts_us.saturating_sub(self.last_toggle_us) < TOGGLE_DEBOUNCE_US
        {
            return;
        }
        self.last_toggle_us = ts_us;
        out.push(Event::Toggle);
    }

    fn set_pressed(&mut self, code: u16, down: bool) {
        if let Some(slot) = self.pressed.get_mut(code as usize) {
            *slot = down;
        }
    }

    fn is_pressed(&self, code: u16) -> bool {
        self.pressed.get(code as usize).copied().unwrap_or(false)
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe {
                close(self.fd);
            }
            self.fd = -1;
        }
    }
}

// ---------------------------------------------------------------------------
// Wire format / device discovery helpers
// ---------------------------------------------------------------------------

/// Linux struct input_event (24 bytes on x86-64), native endian.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct InputEvent {
    sec: i64,
    usec: i64,
    type_: u16,
    code: u16,
    value: i32,
}

const _: () = assert!(std::mem::size_of::<InputEvent>() == INPUT_EVENT_SIZE);

fn decode_event(bytes: &[u8]) -> InputEvent {
    debug_assert!(bytes.len() >= INPUT_EVENT_SIZE);
    // read_unaligned: the read buffer is a byte array with alignment 1.
    unsafe { std::ptr::read_unaligned(bytes.as_ptr() as *const InputEvent) }
}

fn timestamp_us(ev: &InputEvent) -> u64 {
    let sec = ev.sec.max(0) as u64;
    let usec = ev.usec.clamp(0, 999_999) as u64;
    sec.saturating_mul(1_000_000).saturating_add(usec)
}

/// All /dev/input/eventN nodes, sorted numerically (event0, event1, ...).
fn event_nodes() -> Vec<(u32, String)> {
    let mut nodes = Vec::new();
    if let Ok(entries) = fs::read_dir("/dev/input") {
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            let Some(number) = file_name
                .strip_prefix("event")
                .and_then(|digits| digits.parse::<u32>().ok())
            else {
                continue;
            };
            nodes.push((number, format!("/dev/input/{}", file_name)));
        }
    }
    nodes.sort_by_key(|(number, _)| *number);
    nodes
}

fn sysfs_device_name(event_number: u32) -> Option<String> {
    let path = format!("/sys/class/input/event{}/device/name", event_number);
    fs::read_to_string(path)
        .ok()
        .map(|name| name.trim().to_string())
}

/// open(path, O_RDONLY) + fcntl(O_NONBLOCK). Returns None on any failure.
fn open_nonblocking(path: &str) -> Option<i32> {
    let c_path = CString::new(path).ok()?;
    let fd = unsafe { open(c_path.as_ptr(), O_RDONLY) };
    if fd < 0 {
        return None;
    }
    let flags = unsafe { fcntl(fd, F_GETFL) };
    if flags < 0 || unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) } < 0 {
        unsafe {
            close(fd);
        }
        return None;
    }
    Some(fd)
}

// ---------------------------------------------------------------------------
// Tests (no device needed; run with: rustc --test src/input.rs -o /tmp/input_tests)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ts_us: u64, code: u16, value: i32) -> InputEvent {
        InputEvent {
            sec: (ts_us / 1_000_000) as i64,
            usec: (ts_us % 1_000_000) as i64,
            type_: EV_KEY,
            code,
            value,
        }
    }

    fn abs(ts_us: u64, code: u16, value: i32) -> InputEvent {
        InputEvent {
            sec: (ts_us / 1_000_000) as i64,
            usec: (ts_us % 1_000_000) as i64,
            type_: EV_ABS,
            code,
            value,
        }
    }

    fn feed(pad: &mut Pad, ev: InputEvent) -> Vec<Event> {
        let mut out = Vec::new();
        pad.handle_event(&ev, &mut out);
        out
    }

    fn tap(pad: &mut Pad, code: u16) -> Vec<Event> {
        let mut out = feed(pad, key(0, code, 1));
        out.extend(feed(pad, key(0, code, 0)));
        out
    }

    #[test]
    fn input_event_layout_is_24_bytes() {
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
    }

    #[test]
    fn decodes_native_24_byte_record() {
        let mut raw = [0u8; INPUT_EVENT_SIZE];
        raw[0..8].copy_from_slice(&7i64.to_ne_bytes());
        raw[8..16].copy_from_slice(&123_456i64.to_ne_bytes());
        raw[16..18].copy_from_slice(&EV_KEY.to_ne_bytes());
        raw[18..20].copy_from_slice(&BTN_SOUTH.to_ne_bytes());
        raw[20..24].copy_from_slice(&1i32.to_ne_bytes());
        let ev = decode_event(&raw);
        assert_eq!(ev.sec, 7);
        assert_eq!(ev.usec, 123_456);
        assert_eq!(ev.type_, EV_KEY);
        assert_eq!(ev.code, BTN_SOUTH);
        assert_eq!(ev.value, 1);
        assert_eq!(timestamp_us(&ev), 7_123_456);
        let mut pad = Pad::inert();
        assert_eq!(feed(&mut pad, ev), vec![Event::Confirm]);
    }

    #[test]
    fn dpad_buttons_map_to_directions() {
        let mut pad = Pad::inert();
        assert_eq!(tap(&mut pad, BTN_DPAD_UP), vec![Event::Up]);
        assert_eq!(tap(&mut pad, BTN_DPAD_DOWN), vec![Event::Down]);
        assert_eq!(tap(&mut pad, BTN_DPAD_LEFT), vec![Event::Left]);
        assert_eq!(tap(&mut pad, BTN_DPAD_RIGHT), vec![Event::Right]);
    }

    #[test]
    fn face_buttons_and_autorepeat() {
        let mut pad = Pad::inert();
        assert_eq!(tap(&mut pad, BTN_SOUTH), vec![Event::Confirm]);
        assert_eq!(tap(&mut pad, BTN_EAST), vec![Event::Back]);
        for code in [BTN_NORTH, BTN_WEST, BTN_TL, BTN_TR, BTN_THUMBL] {
            assert!(
                tap(&mut pad, code).is_empty(),
                "code {code:#x} must not map to a menu event"
            );
        }
        // value 2 (autorepeat) and value 0 (release) produce nothing
        assert!(feed(&mut pad, key(0, BTN_SOUTH, 2)).is_empty());
        assert!(feed(&mut pad, key(0, BTN_SOUTH, 0)).is_empty());
    }

    #[test]
    fn dpad_left_plus_r3_toggles_once_per_combo() {
        let mut pad = Pad::inert();
        assert!(feed(&mut pad, key(1_000_000, BTN_THUMBL, 1)).is_empty());
        assert_eq!(
            feed(&mut pad, key(1_010_000, BTN_THUMBR, 1)),
            vec![Event::Toggle]
        );
        // held / autorepeat never repeats the toggle
        assert!(feed(&mut pad, key(1_020_000, BTN_THUMBR, 2)).is_empty());
        assert!(feed(&mut pad, key(1_030_000, BTN_THUMBR, 1)).is_empty());
        // release one button, press it again (L3 still held) -> new combo
        assert!(feed(&mut pad, key(1_040_000, BTN_THUMBR, 0)).is_empty());
        assert_eq!(
            feed(&mut pad, key(1_300_000, BTN_THUMBR, 1)),
            vec![Event::Toggle]
        );
        // release + re-press inside the 250 ms debounce window is swallowed
        assert!(feed(&mut pad, key(1_310_000, BTN_THUMBR, 0)).is_empty());
        assert!(feed(&mut pad, key(1_320_000, BTN_THUMBR, 1)).is_empty());
    }

    #[test]
    fn start_plus_select_also_toggles() {
        let mut pad = Pad::inert();
        assert!(feed(&mut pad, key(2_000_000, BTN_START, 1)).is_empty());
        assert_eq!(
            feed(&mut pad, key(2_010_000, BTN_SELECT, 1)),
            vec![Event::Toggle]
        );
        assert!(feed(&mut pad, key(2_020_000, BTN_SELECT, 0)).is_empty());
        assert_eq!(
            feed(&mut pad, key(2_300_000, BTN_SELECT, 1)),
            vec![Event::Toggle]
        );
    }

    #[test]
    fn dualsense_hat_dpad_is_supported() {
        let mut pad = Pad::inert();
        assert_eq!(feed(&mut pad, abs(0, ABS_HAT0Y, -1)), vec![Event::Up]);
        assert!(feed(&mut pad, abs(0, ABS_HAT0Y, -1)).is_empty());
        assert!(feed(&mut pad, abs(0, ABS_HAT0Y, 0)).is_empty());
        assert_eq!(feed(&mut pad, abs(1, ABS_HAT0Y, 1)), vec![Event::Down]);
        assert!(feed(&mut pad, abs(1, ABS_HAT0Y, 0)).is_empty());
        assert_eq!(feed(&mut pad, abs(2, ABS_HAT0X, -1)), vec![Event::Left]);
        assert!(feed(&mut pad, abs(2, ABS_HAT0X, 0)).is_empty());
        assert_eq!(feed(&mut pad, abs(3, ABS_HAT0X, 1)), vec![Event::Right]);
    }

    #[test]
    fn poll_reads_24_byte_records_from_fd() {
        use std::io::Write;
        use std::os::unix::io::IntoRawFd;
        use std::os::unix::net::UnixStream;

        // A socketpair exercises the real read(2) loop of poll(): the bytes
        // are exactly the 24-byte native records an evdev node delivers.
        let (mut writer, reader) = UnixStream::pair().expect("socketpair");
        let fd = reader.into_raw_fd();
        let flags = unsafe { fcntl(fd, F_GETFL) };
        assert!(flags >= 0);
        assert!(unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) } >= 0);
        let mut pad = Pad::with_fd(fd, "/dev/input/socketpair".to_string(), "socketpair test".to_string());

        let mut emit = |typ: u16, code: u16, value: i32| {
            let mut raw = [0u8; INPUT_EVENT_SIZE];
            raw[0..8].copy_from_slice(&1_700_000_000i64.to_ne_bytes());
            raw[16..18].copy_from_slice(&typ.to_ne_bytes());
            raw[18..20].copy_from_slice(&code.to_ne_bytes());
            raw[20..24].copy_from_slice(&value.to_ne_bytes());
            writer.write_all(&raw).expect("write event");
        };
        emit(EV_KEY, BTN_SOUTH, 1); // Confirm
        emit(EV_KEY, 0x00, 0); // EV_SYN, ignored
        emit(EV_KEY, BTN_SOUTH, 2); // autorepeat, ignored
        emit(EV_KEY, BTN_SOUTH, 0); // release, ignored
        emit(EV_KEY, BTN_EAST, 1); // Back
        emit(EV_KEY, BTN_DPAD_LEFT, 1); // Left

        assert_eq!(
            pad.poll(),
            vec![Event::Confirm, Event::Back, Event::Left]
        );
        // non-blocking: no more data => empty, does not hang
        assert!(pad.poll().is_empty());
        assert!(pad.is_open());
    }

    #[test]
    fn unknown_events_are_ignored() {
        let mut pad = Pad::inert();
        // stick axis
        assert!(feed(&mut pad, abs(0, 0x00, 1234)).is_empty());
        // EV_SYN
        assert!(
            feed(
                &mut pad,
                InputEvent {
                    sec: 0,
                    usec: 0,
                    type_: 0,
                    code: 0,
                    value: 0,
                }
            )
            .is_empty()
        );
        // unknown key code
        assert!(feed(&mut pad, key(0, 0x2ff, 1)).is_empty());
    }
}
