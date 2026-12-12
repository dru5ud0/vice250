//! Vice250 — phone-style in-game overlay for GTA VI on Kyty/BC-250.
//! A borderless X11 window drawn over the game, styled like an in-game phone app,
//! driven by the DualSense (evdev) with keyboard fallback.

#[path = "../call.rs"] mod call;
#[path = "../engine.rs"] mod engine;
#[path = "../features/mod.rs"] mod features;
#[path = "../trampoline.rs"] mod trampoline;
#[path = "../patches.rs"] mod patches;
#[path = "../game.rs"] mod game;
#[path = "../mem.rs"] mod mem;
#[path = "../native.rs"] mod native;
#[path = "../spots.rs"] mod spots;
#[path = "../state_bridge.rs"] mod state_bridge;

use engine::Ctx;
use std::ffi::CString;
use std::fs::File;
use std::io::Read;
use std::os::raw::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::os::unix::io::AsRawFd;

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut c_void;
    fn XDefaultScreen(d: *mut c_void) -> c_int;
    fn XRootWindow(d: *mut c_void, s: c_int) -> c_ulong;
    fn XCreateWindow(d: *mut c_void, p: c_ulong, x: c_int, y: c_int, w: c_uint, h: c_uint,
                     bw: c_uint, depth: c_int, class: c_uint, visual: *mut c_void,
                     mask: c_ulong, attrs: *mut c_void) -> c_ulong;
    fn XMapRaised(d: *mut c_void, w: c_ulong) -> c_int;
    fn XUnmapWindow(d: *mut c_void, w: c_ulong) -> c_int;
    fn XRaiseWindow(d: *mut c_void, w: c_ulong) -> c_int;
    fn XStoreName(d: *mut c_void, w: c_ulong, n: *const c_char) -> c_int;
    fn XSelectInput(d: *mut c_void, w: c_ulong, mask: c_long) -> c_int;
    fn XCreateGC(d: *mut c_void, w: c_ulong, m: c_ulong, v: *mut c_void) -> *mut c_void;
    fn XSetForeground(d: *mut c_void, gc: *mut c_void, p: c_ulong) -> c_int;
    fn XFillRectangle(d: *mut c_void, w: c_ulong, gc: *mut c_void, x: c_int, y: c_int, ww: c_uint, hh: c_uint) -> c_int;
    fn XFillArc(d: *mut c_void, w: c_ulong, gc: *mut c_void, x: c_int, y: c_int, ww: c_uint, hh: c_uint, a1: c_int, a2: c_int) -> c_int;
    fn XDrawString(d: *mut c_void, w: c_ulong, gc: *mut c_void, x: c_int, y: c_int, s: *const c_char, len: c_int) -> c_int;
    fn XLoadQueryFont(d: *mut c_void, n: *const c_char) -> *mut c_void;
    fn XSetFont(d: *mut c_void, gc: *mut c_void, f: *mut c_void) -> c_int;
    fn XFlush(d: *mut c_void) -> c_int;
    fn XNextEvent(d: *mut c_void, ev: *mut c_void) -> c_int;
    fn XPending(d: *mut c_void) -> c_int;
    fn XGrabKey(d: *mut c_void, kc: c_int, mods: c_uint, win: c_ulong, o: c_int, e: c_int, er: c_int) -> c_int;
    fn XStringToKeysym(s: *const c_char) -> c_ulong;
    fn XKeysymToKeycode(d: *mut c_void, k: c_ulong) -> i8;
    fn XSetErrorHandler(h: *mut c_void) -> *mut c_void;
    fn XInternAtom(d: *mut c_void, n: *const c_char, only: c_int) -> c_ulong;
    fn XSetClassHint(d: *mut c_void, w: c_ulong, hint: *mut c_void) -> c_int;
}

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay2() -> c_int; // placeholder (unused)
}

extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
}

const F_SETFL: c_int = 4;
const O_NONBLOCK: c_int = 0o4000;

const CW_BACK_PIXEL: c_ulong = 1 << 1;
const CW_OVERRIDE_REDIRECT: c_ulong = 1 << 9;
const KEY_MASK: c_long = 1;

// palette — phone dark glass with purple accents
const C_SHADOW: c_ulong = 0x0A0014;
const C_BODY: c_ulong = 0x12001E;
const C_GLASS: c_ulong = 0x1C0A2E;
const C_CARD: c_ulong = 0x271041;
const C_EDGE: c_ulong = 0x8B5CF6;
const C_EDGE_DIM: c_ulong = 0x4C1D95;
const C_TITLE: c_ulong = 0xFAF5FF;
const C_TEXT: c_ulong = 0xF3E8FF;
const C_DIM: c_ulong = 0xA78BFA;
const C_ACCENT: c_ulong = 0xD946EF;
const C_SEL: c_ulong = 0x7C3AED;
const C_OK: c_ulong = 0x86EFAC;
const C_ERR: c_ulong = 0xF87171;

const PW: i32 = 460;   // phone width
const PH: i32 = 800;   // phone height

extern "C" fn ignore_err(_d: *mut c_void, _e: *mut c_void) -> c_int { 0 }

struct Gfx { d: *mut c_void, win: c_ulong, gc: *mut c_void }

impl Gfx {
    fn fg(&self, c: c_ulong) { unsafe { XSetForeground(self.d, self.gc, c); } }
    fn rect(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { XFillRectangle(self.d, self.win, self.gc, x, y, w as c_uint, h as c_uint); }
    }
    fn round(&self, x: i32, y: i32, w: i32, h: i32, r: i32) {
        self.rect(x + r, y, w - 2 * r, h);
        self.rect(x, y + r, w, h - 2 * r);
        unsafe {
            XFillArc(self.d, self.win, self.gc, x, y, (2 * r) as c_uint, (2 * r) as c_uint, 90 * 64, 90 * 64);
            XFillArc(self.d, self.win, self.gc, x + w - 2 * r, y, (2 * r) as c_uint, (2 * r) as c_uint, 0, 90 * 64);
            XFillArc(self.d, self.win, self.gc, x, y + h - 2 * r, (2 * r) as c_uint, (2 * r) as c_uint, 180 * 64, 90 * 64);
            XFillArc(self.d, self.win, self.gc, x + w - 2 * r, y + h - 2 * r, (2 * r) as c_uint, (2 * r) as c_uint, 270 * 64, 90 * 64);
        }
    }
    fn text(&self, x: i32, y: i32, s: &str) {
        let c = CString::new(s).unwrap_or_default();
        unsafe { XDrawString(self.d, self.win, self.gc, x, y, c.as_ptr(), s.len() as c_int); }
    }
}

struct Pad { f: Option<File>, l3: bool, r3: bool }

impl Pad {
    fn open() -> Pad {
        let mut p = Pad { f: None, l3: false, r3: false };
        for path in ["/dev/input/event12", "/dev/input/event11", "/dev/input/event10"] {
            if let Ok(f) = File::open(path) {
                unsafe { fcntl(f.as_raw_fd(), F_SETFL, O_NONBLOCK); }
                p.f = Some(f);
                break;
            }
        }
        p
    }
    /// returns events: 0 up, 1 down, 2 left, 3 right, 4 confirm, 5 back, 6 toggle
    fn poll(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let Some(f) = self.f.as_mut() else { return out };
        let mut buf = [0u8; 24 * 32];
        loop {
            match f.read(&mut buf) {
                Ok(n) if n >= 24 => {
                    for chunk in buf[..n].chunks_exact(24) {
                        let typ = u16::from_ne_bytes([chunk[16], chunk[17]]);
                        let code = u16::from_ne_bytes([chunk[18], chunk[19]]);
                        let val = i32::from_ne_bytes([chunk[20], chunk[21], chunk[22], chunk[23]]);
                        if typ != 1 { continue; }
                        match (code, val) {
                            (0x220, 1) => out.push(0), // dpad up
                            (0x221, 1) => out.push(1), // dpad down
                            (0x222, 1) => out.push(2), // dpad left
                            (0x223, 1) => out.push(3), // dpad right
                            (0x130, 1) => out.push(4), // cross
                            (0x131, 1) => out.push(5), // circle
                            (0x13d, 1) => { self.l3 = true; if self.r3 { out.push(6); } }
                            (0x13d, 0) => self.l3 = false,
                            (0x13e, 1) => { self.r3 = true; if self.l3 { out.push(6); } }
                            (0x13e, 0) => self.r3 = false,
                            _ => {}
                        }
                    }
                }
                _ => break,
            }
        }
        out
    }
}

struct App {
    ctx: Ctx, cat: usize, sel: usize, scroll: usize,
    msg: String, ok: bool, status: String,
}

impl App {
    fn refresh(&mut self) {
        match self.ctx.pos() {
            Some((x, y, z)) => {
                let v = if self.ctx.veh() != 0 { " · vehicle" } else { "" };
                self.status = format!("{:.0}, {:.0}, {:.0}{}", x, y, z, v);
            }
            None => self.status = "player not loaded".into(),
        }
    }
    fn run(&mut self) {
        let cats = features::categories();
        let Some((_, f)) = cats.get(self.cat) else { return };
        let items = f();
        let Some(it) = items.get(self.sel) else { return };
        let label = it.label;
        self.msg = format!("{} ...", label);
        let t = std::time::Instant::now();
        match (it.run)(&self.ctx) {
            Ok(m) => { self.msg = format!("{} → {} [{}ms]", label, m, t.elapsed().as_millis()); self.ok = true; }
            Err(e) => { self.msg = format!("{} → {}", label, e); self.ok = false; }
        }
    }
}

fn draw(g: &Gfx, app: &App, rows: usize) {
    // phone shadow + body
    g.fg(C_SHADOW); g.round(18, 12, PW, PH, 46);
    g.fg(C_BODY);   g.round(14, 8, PW, PH, 44);
    g.fg(C_GLASS);  g.round(20, 14, PW - 12, PH - 12, 40);

    // status bar
    g.fg(C_DIM); g.text(44, 44, "Vice250");
    g.fg(C_EDGE_DIM); g.text(PW - 120, 44, "21:53");
    // notch
    g.fg(C_BODY); g.round(PW / 2 - 46 + 14, 16, 92, 18, 9);
    g.fg(C_EDGE_DIM); g.rect(PW / 2 - 20 + 14, 24, 40, 3);

    let cats = features::categories();
    // tabs strip (two rows)
    let mut ty = 84;
    let mut tx = 36;
    for (i, (name, _)) in cats.iter().enumerate() {
        if i > 0 && i % 4 == 0 { tx = 36; ty += 26; }
        let w = (name.len() as i32) * 9 + 12;
        if i == app.cat { g.fg(C_SEL); g.round(tx - 6, ty - 16, w, 22, 11); g.fg(C_TITLE); }
        else { g.fg(C_DIM); }
        g.text(tx, ty, name);
        tx += w + 6;
    }
    let list_top = ty + 22;
    g.fg(C_EDGE_DIM); g.rect(30, list_top - 14, PW - 60, 1);

    let items = (cats[app.cat].1)();
    for r in 0..rows {
        let idx = app.scroll + r;
        if idx >= items.len() { break; }
        let y = list_top + 20 + r as i32 * 27;
        if idx == app.sel {
            g.fg(C_CARD); g.round(28, y - 18, PW - 56, 25, 10);
            g.fg(C_SEL); g.round(28, y - 18, 34, 25, 10);
            g.fg(C_TITLE);
        } else { g.fg(C_TEXT); }
        let l = items[idx].label;
        g.text(72, y, &l[..l.len().min(44)]);
    }

    // footer
    g.fg(C_EDGE_DIM); g.rect(30, PH - 84, PW - 60, 1);
    g.fg(if app.ok { C_OK } else { C_ERR });
    let m = &app.msg;
    g.text(36, PH - 56, &m[..m.len().min(52)]);
    g.fg(C_DIM);
    let mut m2 = String::from("↕ move  ↕  ✕ run  ○ back");
    if m.len() > 52 { m2 = m.chars().skip(52).take(52).collect(); }
    g.text(36, PH - 34, &m2[..m2.len().min(52)]);
    unsafe { XFlush(g.d); }
}

fn main() {
    let Some(mut app) = Ctx::attach().map(|ctx| App { ctx, cat: 0, sel: 0, scroll: 0,
        msg: String::new(), ok: true, status: String::new() }) else {
        eprintln!("Vice250: cannot attach (start the game with the ptrace helper)");
        return;
    };
    app.refresh();
    let mut pad = Pad::open();

    unsafe {
        let dn = CString::new(std::env::var("DISPLAY").unwrap_or(":0".into())).unwrap();
        let d = XOpenDisplay(dn.as_ptr());
        if d.is_null() { return; }
        XSetErrorHandler(ignore_err as *mut c_void);
        let scr = XDefaultScreen(d);
        let root = XRootWindow(d, scr);
        let x = (2560 - (PW + 32)) / 2;
        let y = (1440 - (PH + 24)) / 2;
        let mut at = [0u8; 176];
        at[8..16].copy_from_slice(&(0u64).to_ne_bytes());
        at[64..68].copy_from_slice(&(1u32).to_ne_bytes());
        at[88..92].copy_from_slice(&(1u32).to_ne_bytes());
        let win = XCreateWindow(d, root, x, y, (PW + 32) as u32, (PH + 24) as u32, 0, 0, 1,
                                std::ptr::null_mut(), CW_BACK_PIXEL | CW_OVERRIDE_REDIRECT,
                                at.as_mut_ptr() as *mut c_void);
        XStoreName(d, win, CString::new("Vice250").unwrap().as_ptr());
        XSelectInput(d, win, KEY_MASK);
        let gc = XCreateGC(d, win, 0, std::ptr::null_mut());
        let mut font = std::ptr::null_mut();
        for f in ["-misc-fixed-medium-r-normal--18-*-*-*-*-*-iso10646-1", "9x15", "fixed"] {
            let p = XLoadQueryFont(d, CString::new(f).unwrap().as_ptr());
            if !p.is_null() { font = p; break; }
        }
        if !font.is_null() { XSetFont(d, gc, font); }
        let g = Gfx { d, win, gc };
        let f9 = XKeysymToKeycode(d, XStringToKeysym(CString::new("F9").unwrap().as_ptr()));
        XGrabKey(d, f9 as c_int, 0, root, 0, 1, 1);

        let mut visible = true;
        XMapRaised(d, win);
        let mut ev = [0u8; 192];
        let mut dirty = true;
        let rows = ((PH - 190) / 27) as usize;

        loop {
            if dirty && visible { draw(&g, &app, rows); dirty = false; }
            // keyboard
            while XPending(d) > 0 {
                XNextEvent(d, ev.as_mut_ptr() as *mut c_void);
                let t = i32::from_ne_bytes([ev[0], ev[1], ev[2], ev[3]]);
                if t != 2 { continue; }
                let kc = ev[76];
                if kc == f9 as u8 { visible = !visible;
                    if visible { XMapRaised(d, win); XRaiseWindow(d, win); } else { XUnmapWindow(d, win); }
                    XFlush(d); dirty = true; continue; }
                if !visible { continue; }
                handle(&mut app, kc as u32, rows);
                dirty = true;
            }
            // gamepad
            for e in pad.poll() {
                if e == 6 { visible = !visible;
                    if visible { XMapRaised(d, win); XRaiseWindow(d, win); } else { XUnmapWindow(d, win); }
                    XFlush(d); dirty = true; continue; }
                if !visible { continue; }
                let kc = match e { 0 => 111, 1 => 116, 2 => 114, 3 => 113, 4 => 36, 5 => 9, _ => 0 };
                if kc != 0 { handle(&mut app, kc, rows); dirty = true; }
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
}

fn handle(app: &mut App, kc: u32, rows: usize) {
    let cats = features::categories();
    let n = (cats[app.cat].1)().len();
    match kc {
        111 => if app.sel > 0 { app.sel -= 1; },
        116 => if app.sel + 1 < n { app.sel += 1; },
        113 => if app.cat + 1 < cats.len() { app.cat += 1; app.sel = 0; app.scroll = 0; },
        114 => if app.cat > 0 { app.cat -= 1; app.sel = 0; app.scroll = 0; },
        36 | 104 => { app.run(); app.refresh(); },
        9 => std::process::exit(0),
        _ => return,
    }
    if app.sel < app.scroll { app.scroll = app.sel; }
    if app.sel >= app.scroll + rows { app.scroll = app.sel + 1 - rows; }
}
