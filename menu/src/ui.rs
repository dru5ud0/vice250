//! Vice250 — GTA VI trainer menu for Kyty / BC-250. Purple theme.

use crate::engine::Ctx;
use crate::features;
use std::io::{self, Read, Write};
use std::process::Command;

const W: usize = 62;

// palette (truecolor)
const C_BORDER: (u8, u8, u8) = (139, 92, 246);   // violet-500
const C_BORDER_DIM: (u8, u8, u8) = (76, 29, 149); // violet-900
const C_TITLE: (u8, u8, u8) = (233, 213, 255);    // violet-200
const C_ACCENT: (u8, u8, u8) = (217, 70, 239);    // fuchsia-500
const C_TEXT: (u8, u8, u8) = (196, 181, 253);     // violet-300
const C_DIM: (u8, u8, u8) = (109, 40, 217);       // violet-700
const C_SEL_FG: (u8, u8, u8) = (250, 245, 255);
const C_SEL_BG: (u8, u8, u8) = (109, 40, 217);
const C_OK: (u8, u8, u8) = (134, 239, 172);
const C_ERR: (u8, u8, u8) = (248, 113, 113);
const C_TAB_ON_BG: (u8, u8, u8) = (168, 85, 247);

fn fg(s: &str, c: (u8, u8, u8)) -> String {
    format!("\x1b[38;2;{};{};{}m{}", c.0, c.1, c.2, s)
}
fn fgb(s: &str, c: (u8, u8, u8)) -> String {
    format!("\x1b[1;38;2;{};{};{}m{}", c.0, c.1, c.2, s)
}
fn seg(s: &str, f: (u8, u8, u8), b: (u8, u8, u8)) -> String {
    format!("\x1b[1;38;2;{};{};{};48;2;{};{};{}m{}", f.0, f.1, f.2, b.0, b.1, b.2, s)
}

struct App {
    ctx: Ctx,
    cat: usize,
    sel: usize,
    scroll: usize,
    status: String,
    msg: String,
    msg_err: bool,
}

fn trunc(s: &str, n: usize) -> String { s.chars().take(n).collect() }

impl App {
    fn refresh(&mut self) {
        match self.ctx.pos() {
            Some((x, y, z)) => {
                let ped = self.ctx.ped();
                let v = self.ctx.veh();
                let vin = if v != 0 { "  ⬤ in vehicle" } else { "" };
                self.status = format!("ped {ped:#x}   x {x:.1}  y {y:.1}  z {z:.1}{vin}");
            }
            None => self.status = "player not loaded".to_string(),
        }
    }

    fn exec(&mut self) {
        let cats = features::categories();
        let Some((_, f)) = cats.get(self.cat) else { return };
        let items = f();
        let Some(it) = items.get(self.sel) else { return };
        let label = it.label;
        let started = std::time::Instant::now();
        match (it.run)(&self.ctx) {
            Ok(m) => { self.msg = format!("{} → {}  [{} ms]", label, m, started.elapsed().as_millis()); self.msg_err = false; }
            Err(e) => { self.msg = format!("{} → {}", label, e); self.msg_err = true; }
        }
        self.refresh();
    }

    fn draw(&self) {
        let cats = features::categories();
        let items = (cats[self.cat].1)();
        let (rows, _) = term_size();
        let list_rows = rows.saturating_sub(14).max(3);
        let mut o = String::new();
        o.push_str("\x1b[H\x1b[2J");

        let top = format!("╭{}╮", "─".repeat(W + 2));
        let mid = format!("├{}┤", "─".repeat(W + 2));
        let bot = format!("╰{}╯", "─".repeat(W + 2));
        let line = |inner: String| format!("{} {} {}\n", fg("│", C_BORDER), inner, fg("│", C_BORDER));

        o.push_str(&fg(&top, C_BORDER)); o.push('\n');
        let title = format!("{}  {}", fgb("Vice250", C_TITLE), fg("· GTA VI trainer", C_DIM));
        o.push_str(&line(format!("{}{}", title, " ".repeat(W.saturating_sub(23)))));
        let sub = fg("Kyty / BC-250 · purple build", C_DIM);
        o.push_str(&line(format!("{}{}", sub, " ".repeat(W.saturating_sub(28)))));
        o.push_str(&fg(&mid, C_BORDER_DIM)); o.push('\n');
                let st = trunc(&self.status, W);
        let sp = W.saturating_sub(st.chars().count());
        o.push_str(&line(format!("{}{}", fg(&st, C_TEXT), " ".repeat(sp))));
        o.push_str(&fg(&mid, C_BORDER_DIM)); o.push('\n');

        for row in 0..2 {
            let mut vis = 0usize;
            let mut s = String::new();
            for (i, (name, _)) in cats.iter().enumerate() {
                if i / 6 != row { continue; }
                vis += name.chars().count() + 2;
                if i == self.cat {
                    s.push_str(&seg(&format!(" {} ", name), C_SEL_FG, C_TAB_ON_BG));
                } else {
                    s.push_str(&fg(&format!(" {} ", name), C_DIM));
                }
            }
            if vis > W { vis = W; }
            s.push_str(&" ".repeat(W.saturating_sub(vis)));
            o.push_str(&line(s));
        }
        o.push_str(&fg(&mid, C_BORDER_DIM)); o.push('\n');

        for i in 0..list_rows {
            let idx = self.scroll + i;
            if idx >= items.len() {
                o.push_str(&line(" ".repeat(W)));
                continue;
            }
            let t = trunc(items[idx].label, W - 4);
            let pad = W.saturating_sub(3 + t.chars().count());
            if idx == self.sel {
                o.push_str(&line(seg(&format!(" ▸ {}{}", t, " ".repeat(pad)), C_SEL_FG, C_SEL_BG)));
            } else {
                o.push_str(&line(format!("   {}{}", t, " ".repeat(pad))));
            }
        }

        o.push_str(&fg(&mid, C_BORDER_DIM)); o.push('\n');
        let col = if self.msg_err { C_ERR } else { C_OK };
        let m1 = trunc(&self.msg, W);
        let m2: String = self.msg.chars().skip(W).take(W).collect();
        let p1 = W.saturating_sub(m1.chars().count());
        let p2 = W.saturating_sub(m2.chars().count());
        o.push_str(&line(format!("{}{}", fg(&m1, col), " ".repeat(p1))));
        o.push_str(&line(format!("{}{}", fg(&m2, C_DIM), " ".repeat(p2))));
        o.push_str(&fg(&bot, C_BORDER)); o.push('\n');
        o.push_str(&fg(&format!(
            " ←/→ category   ↑/↓ select   Enter run   r refresh   q quit   [{} items]  ",
            items.len()).chars().take(76).collect::<String>(), C_DIM));
        o.push('\n');
        let _ = io::stdout().write_all(o.as_bytes());
        let _ = io::stdout().flush();
    }
}

fn term_size() -> (usize, usize) {
    match Command::new("stty").arg("size").output() {
        Ok(o) => {
            let t = String::from_utf8_lossy(&o.stdout);
            let mut it = t.split_whitespace();
            (it.next().and_then(|x| x.parse().ok()).unwrap_or(30),
             it.next().and_then(|x| x.parse().ok()).unwrap_or(80))
        }
        Err(_) => (30, 80),
    }
}
fn raw_on() { let _ = Command::new("stty").args(["-echo", "-icanon", "min", "1", "time", "0"]).status(); }
fn raw_off() { let _ = Command::new("stty").arg("sane").status(); }
fn read_byte() -> Option<u8> { let mut b = [0u8; 1]; io::stdin().read_exact(&mut b).ok().map(|_| b[0]) }

fn dump(show_idx: bool) {
    let cats = features::categories();
    let mut total = 0;
    for (name, f) in &cats {
        let items = f();
        total += items.len();
        println!("== {} ({} items) ==", name, items.len());
        for (i, it) in items.iter().enumerate() {
            if show_idx { println!("   {:>3}  {}", i, it.label); } else { println!("   {}", it.label); }
        }
    }
    println!("TOTAL {} items in {} categories", total, cats.len());
}

fn run_one(cat: &str, idx: usize) -> Result<String, String> {
    let ctx = Ctx::attach().ok_or("could not attach (game must run with the ptrace helper)")?;
    let cats = features::categories();
    let pos = cats.iter().position(|(n, _)| n.eq_ignore_ascii_case(cat))
        .ok_or_else(|| format!("no category {cat}"))?;
    let items = (cats[pos].1)();
    let it = items.get(idx).ok_or_else(|| format!("no item {idx} in {cat} ({} items)", items.len()))?;
    let t = std::time::Instant::now();
    match (it.run)(&ctx) {
        Ok(m) => Ok(format!("{} -> {} ({} ms)", it.label, m, t.elapsed().as_millis())),
        Err(e) => Err(format!("{} -> {} ({} ms)", it.label, e, t.elapsed().as_millis())),
    }
}

pub fn run() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.iter().any(|a| a == "--list") { dump(argv.iter().any(|a| a == "--idx")); return; }
    if let Some(i) = argv.iter().position(|a| a == "--run") {
        let cat = argv.get(i + 1).cloned().unwrap_or_default();
        let idx = argv.get(i + 2).and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        match run_one(&cat, idx) { Ok(m) => println!("OK  {m}"), Err(e) => println!("ERR {e}") }
        return;
    }
    let Some(ctx) = Ctx::attach() else {
        eprintln!("Vice250: could not attach. Start the game with the ptrace helper (./leonida-menu.sh).");
        return;
    };
    let mut app = App { ctx, cat: 0, sel: 0, scroll: 0, status: String::new(), msg: String::new(), msg_err: false };
    app.refresh();
    raw_on();
    // dark purple terminal background where the terminal supports OSC 11
    print!("\x1b]11;#14001f\x07\x1b[?1049h\x1b[?25l");
    loop {
        app.draw();
        let Some(k) = read_byte() else { break };
        let ncat = features::categories().len();
        let nitems = (features::categories()[app.cat].1)().len();
        match k {
            b'q' | b'Q' => break,
            b'\r' | b'\n' => app.exec(),
            b'j' => { if nitems > 0 { app.sel = (app.sel + 1).min(nitems - 1); } }
            b'k' => app.sel = app.sel.saturating_sub(1),
            b'l' => { app.cat = (app.cat + 1).min(ncat - 1); app.sel = 0; app.scroll = 0; }
            b'h' => { app.cat = app.cat.saturating_sub(1); app.sel = 0; app.scroll = 0; }
            b'r' => app.refresh(),
            0x1b => {
                let Some(a) = read_byte() else { break };
                if a != b'[' { continue; }
                let Some(b) = read_byte() else { break };
                match b {
                    b'A' => app.sel = app.sel.saturating_sub(1),
                    b'B' => { if nitems > 0 { app.sel = (app.sel + 1).min(nitems - 1); } }
                    b'C' => { app.cat = (app.cat + 1).min(ncat - 1); app.sel = 0; app.scroll = 0; }
                    b'D' => { app.cat = app.cat.saturating_sub(1); app.sel = 0; app.scroll = 0; }
                    _ => {}
                }
            }
            _ => {}
        }
        let (rows, _) = term_size();
        let list_rows = rows.saturating_sub(11).max(3);
        if app.sel < app.scroll { app.scroll = app.sel; }
        if app.sel >= app.scroll + list_rows { app.scroll = app.sel + 1 - list_rows; }
    }
    print!("\x1b[?25h\x1b[?1049l\x1b]111\x07");
    raw_off();
}
