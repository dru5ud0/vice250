//! Validation probe for the VICE250 mod-menu renderer (temporary bin target).
//!
//! cargo build --release                     (auto-discovered bin)
//! rustc --edition 2021 -O src/bin/render_probe.rs -o /tmp/render_probe
//!
//! Renders 900x620 previews (normal + error/OFF variant + long-label torture),
//! a 1920x1080 and a 640x480 frame, writes PPMs for ffmpeg and asserts the
//! panel opacity contract (alpha = 255 inside, untouched outside).

#[path = "../render.rs"]
mod render;

use render::{render, UiState};
use std::fs::File;
use std::io::{BufWriter, Write};

const GREY: u8 = 118;

fn cats() -> Vec<String> {
    [
        "SELF",
        "TELEPORT",
        "WEAPONS",
        "WORLD",
        "VEHICLES",
        "WEATHER",
        "ANIMS",
        "EXTRA",
        "CAMERA",
        "CHAOS",
        "MODELS",
        "SETTINGS",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn items() -> Vec<String> {
    [
        "God Mode ON",
        "Infinite Health ON",
        "Infinite Stamina OFF",
        "Infinite Focus ON",
        "Armour Refill",
        "Never Wanted",
        "Run Speed x2.0",
        "Freeze Player OFF",
        "Clean Ped",
        "Wanted Level Clear",
        "Reset Player Safehouse",
        "Suicide",
        "Teleport To Waypoint",
        "Save Current Position",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn make_state(cat: usize, sel: usize, scroll: usize, msg: &str, ok: bool, t_ms: u64) -> UiState {
    UiState {
        cat,
        sel,
        scroll,
        cats: cats(),
        items: items(),
        msg: msg.to_string(),
        ok,
        status: "21:53  ·  VICE250".to_string(),
        visible: true,
        t_ms,
    }
}

fn fill_grey(buf: &mut [u8], alpha: u8) {
    for px in buf.chunks_exact_mut(4) {
        px[0] = GREY;
        px[1] = GREY;
        px[2] = GREY;
        px[3] = alpha;
    }
}

fn fill_pattern(buf: &mut [u8], w: usize, h: usize) {
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            buf[i] = ((x * 3 + y * 7) & 0xFF) as u8;
            buf[i + 1] = ((x * 11 + y * 5) & 0xFF) as u8;
            buf[i + 2] = ((x * 17 + y * 13) & 0xFF) as u8;
            buf[i + 3] = 0;
        }
    }
}

fn panel_bbox(w: usize, h: usize) -> (usize, usize, usize, usize) {
    const PW: f32 = 900.0;
    const PH: f32 = 620.0;
    let scale = (w as f32 / PW).min(h as f32 / PH).min(1.0);
    let pw = ((PW * scale).floor() as usize).max(1).min(w);
    let ph = ((PH * scale).floor() as usize).max(1).min(h);
    ((w - pw) / 2, (h - ph) / 2, pw, ph)
}

fn write_ppm(path: &str, buf: &[u8], w: usize, h: usize) -> std::io::Result<()> {
    let f = File::create(path)?;
    let mut out = BufWriter::new(f);
    writeln!(out, "P6")?;
    writeln!(out, "{} {}", w, h)?;
    writeln!(out, "255")?;
    let mut row: Vec<u8> = Vec::with_capacity(w * 3);
    for y in 0..h {
        row.clear();
        for x in 0..w {
            let i = (y * w + x) * 4;
            row.push(buf[i + 2]);
            row.push(buf[i + 1]);
            row.push(buf[i]);
        }
        out.write_all(&row)?;
    }
    out.flush()
}

fn check_opaque(buf: &[u8], before: &[u8], w: usize, h: usize) -> (bool, usize, usize) {
    let (bx, by, bw, bh) = panel_bbox(w, h);
    let mut inside_bad = 0usize;
    let mut outside_bad = 0usize;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let inside = x >= bx && x < bx + bw && y >= by && y < by + bh;
            if inside {
                if buf[i + 3] != 255 {
                    inside_bad += 1;
                }
            } else if buf[i..i + 4] != before[i..i + 4] {
                outside_bad += 1;
            }
        }
    }
    (inside_bad == 0 && outside_bad == 0, inside_bad, outside_bad)
}

fn main() {
    // ---- 1. main preview: 900x620, mid-grey, realistic state ---------------
    let (w, h) = (900usize, 620usize);
    let mut buf = vec![0u8; w * h * 4];
    fill_grey(&mut buf, 0);
    let before = buf.clone();
    let st = make_state(0, 1, 0, "God Mode enabled", true, 350);
    let t0 = std::time::Instant::now();
    render(&mut buf, w, h, &st);
    let first_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = std::time::Instant::now();
    render(&mut buf, w, h, &st);
    let warm_ms = t1.elapsed().as_secs_f64() * 1000.0;
    println!("render timing: cold {:.2} ms (font load + rasterise), warm {:.2} ms (glyph cache)", first_ms, warm_ms);
    write_ppm("/tmp/listmenu.ppm", &buf, w, h).expect("write /tmp/listmenu.ppm");
    let (ok1, in_bad1, out_bad1) = check_opaque(&buf, &before, w, h);
    let (bx, by, bw, bh) = panel_bbox(w, h);
    println!(
        "preview 900x620: panel bbox {}+{} {}x{}, opacity_ok={} (inside_bad={}, outside_bad={})",
        bx, by, bw, bh, ok1, in_bad1, out_bad1
    );
    assert!(ok1, "900x620 opacity contract failed");

    // ---- 2. error variant: OFF badges, scrollbar, warning toast -----------
    let mut st2 = make_state(2, 18, 6, "Infinite Stamina disabled", false, 900);
    st2.items = (0..24)
        .map(|i| {
            let base = [
                "Infinite Ammo",
                "No Reload",
                "One Shot Kill",
                "Vehicle God Mode",
                "Teleport To Marker",
                "Spawn BMX",
            ];
            let name = base[i % base.len()];
            if i % 4 == 1 {
                format!("{} ON", name)
            } else if i % 4 == 3 {
                format!("{} OFF", name)
            } else {
                name.to_string()
            }
        })
        .collect();
    st2.status = "23:58  ·  WEAPONS".to_string();
    let mut buf2 = vec![0u8; w * h * 4];
    fill_grey(&mut buf2, 0);
    render(&mut buf2, w, h, &st2);
    write_ppm("/tmp/listmenu-alt.ppm", &buf2, w, h).expect("write /tmp/listmenu-alt.ppm");
    println!("alt 900x620 -> /tmp/listmenu-alt.ppm (scroll={}, sel={}, 24 items, OFF + toast)", st2.scroll, st2.sel);

    // ---- 3. long-label truncation torture --------------------------------
    let mut st3 = make_state(1, 0, 0, "A very long result message that must be truncated cleanly by the footer instead of running past the panel edge", true, 500);
    st3.cats = vec![
        "SELF".to_string(),
        "TELEPORT".to_string(),
        "WEAPONS".to_string(),
        "WORLD".to_string(),
    ];
    st3.items = vec![
        "Teleport To The Downtown Safehouse With Full Vehicle Armour And A Very Long Extra Tail On This Label ON".to_string(),
        "Extremely Long Item Label That Should Definitely Be Truncated With Three Dots Instead Of Overflowing The Row And Bumping Into The ON Or OFF Badge OFF".to_string(),
        "Short".to_string(),
        "Another Very Very Very Long Entry That Has No Toggle Suffix At All And Keeps Going Well Past The Available Width Of The Row".to_string(),
    ];
    let mut buf3 = vec![0u8; w * h * 4];
    fill_grey(&mut buf3, 0);
    render(&mut buf3, w, h, &st3);
    write_ppm("/tmp/listmenu-long.ppm", &buf3, w, h).expect("write /tmp/listmenu-long.ppm");
    println!("long-label torture -> /tmp/listmenu-long.ppm");

    // ---- 4. in-game frame 1920x1080: panel centred, outside untouched -----
    let (w2, h2) = (1920usize, 1080usize);
    let mut frame = vec![0u8; w2 * h2 * 4];
    fill_pattern(&mut frame, w2, h2);
    let before2 = frame.clone();
    let mut st4 = make_state(4, 2, 0, "", true, 700);
    st4.status = "21:53  ·  VEHICLES".to_string();
    render(&mut frame, w2, h2, &st4);
    write_ppm("/tmp/listmenu-1080.ppm", &frame, w2, h2).expect("write /tmp/listmenu-1080.ppm");
    let (ok2, in_bad2, out_bad2) = check_opaque(&frame, &before2, w2, h2);
    let (bx2, by2, bw2, bh2) = panel_bbox(w2, h2);
    println!(
        "frame 1920x1080: panel bbox {}+{} {}x{}, opacity_ok={} (inside_bad={}, outside_bad={})",
        bx2, by2, bw2, bh2, ok2, in_bad2, out_bad2
    );
    assert!(ok2, "1920x1080 opacity/untouched contract failed");

    // ---- 5. odd sizes: 640x480, 40x40, 1x1 -------------------------------
    for &(sw, sh) in &[(640usize, 480usize), (40usize, 40usize), (1usize, 1usize)] {
        let mut b = vec![0u8; sw * sh * 4];
        fill_pattern(&mut b, sw, sh);
        let before = b.clone();
        let mut stx = make_state(0, 0, 0, "", true, 100);
        stx.items = Vec::new();
        render(&mut b, sw, sh, &stx);
        if sw == 640 {
            write_ppm("/tmp/listmenu-640.ppm", &b, sw, sh).expect("write /tmp/listmenu-640.ppm");
            println!("640x480 downscale -> /tmp/listmenu-640.ppm");
        }
        let (ok, in_bad, out_bad) = check_opaque(&b, &before, sw, sh);
        let (bx, by, bw, bh) = panel_bbox(sw, sh);
        println!(
            "frame {}x{}: panel bbox {}+{} {}x{}, opacity_ok={} (inside_bad={}, outside_bad={})",
            sw, sh, bx, by, bw, bh, ok, in_bad, out_bad
        );
        assert!(ok, "opacity contract failed at {}x{}", sw, sh);
    }

    // ---- 6. hidden state must not touch the frame ------------------------
    let mut hidden = vec![0u8; 64 * 64 * 4];
    fill_pattern(&mut hidden, 64, 64);
    let before_h = hidden.clone();
    let mut sth = make_state(0, 0, 0, "", true, 0);
    sth.visible = false;
    render(&mut hidden, 64, 64, &sth);
    assert!(hidden == before_h, "hidden state modified the frame");
    println!("hidden state: frame untouched (ok)");

    // ---- 7. degenerate buffers must not panic ----------------------------
    let mut one = [0u8; 4];
    let mut short = [0u8; 10];
    let mut stx = make_state(0, 0, 0, "", true, 0);
    stx.visible = true;
    render(&mut one, 1, 1, &stx);
    render(&mut short, 100, 100, &stx);
    render(&mut [], 0, 0, &stx);
    println!("degenerate buffers: no panic (ok)");

    println!("ALL MOD-MENU PROBE CHECKS PASSED");
}
