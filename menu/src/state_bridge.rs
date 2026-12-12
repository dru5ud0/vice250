//! Shared state bridge: the menu process writes one small text snapshot per frame;
//! the in-process Vulkan layer (vice250-layer) reads it and renders the phone UI.
//! Path: /dev/shm/vice250-state (tmpfs, atomic rename).

use std::fs;
use std::io::Write;

pub const STATE_PATH: &str = "/dev/shm/vice250-state";

pub struct Snapshot<'a> {
    pub visible: bool,
    pub cat: usize,
    pub sel: usize,
    pub scroll: usize,
    pub cats: &'a [&'a str],
    pub items: &'a [String],
    pub msg: &'a str,
    pub ok: bool,
    pub status: &'a str,
    pub clock: &'a str,
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c == '|' || c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

/// Writes the snapshot atomically (tmp file + rename) so the reader never sees half a frame.
pub fn write(s: &Snapshot) -> std::io::Result<()> {
    let tmp = format!("{STATE_PATH}.tmp");
    let mut out = String::with_capacity(4096);
    out.push_str("v 1\n");
    out.push_str(&format!("visible {}\n", if s.visible { 1 } else { 0 }));
    out.push_str(&format!("cat {}\n", s.cat));
    out.push_str(&format!("sel {}\n", s.sel));
    out.push_str(&format!("scroll {}\n", s.scroll));
    out.push_str(&format!("ok {}\n", if s.ok { 1 } else { 0 }));
    out.push_str(&format!("clock {}\n", clean(s.clock)));
    out.push_str(&format!("status {}\n", clean(s.status)));
    out.push_str(&format!("msg {}\n", clean(s.msg)));
    let cats: Vec<String> = s.cats.iter().map(|c| clean(c)).collect();
    out.push_str(&format!("cats {}\n", cats.join("|")));
    let items: Vec<String> = s.items.iter().map(|i| clean(i)).collect();
    out.push_str(&format!("items {}\n", items.join("|")));
    let mut f = fs::File::create(&tmp)?;
    f.write_all(out.as_bytes())?;
    f.sync_data().ok();
    fs::rename(&tmp, STATE_PATH)?;
    Ok(())
}

/// Convenience for tests/tools: build a snapshot for one category and write it.
pub fn write_category(cat_name: &str) -> std::io::Result<String> {
    let cats: Vec<&str> = crate::features::categories().iter().map(|(n, _)| *n).collect();
    let idx = cats.iter().position(|c| c.eq_ignore_ascii_case(cat_name)).unwrap_or(0);
    let items: Vec<String> = ((crate::features::categories()[idx].1)())
        .iter().map(|i| i.label.to_string()).collect();
    let head: Vec<String> = items.iter().take(6).cloned().collect();
    let s = Snapshot {
        visible: true, cat: idx, sel: 0, scroll: 0,
        cats: &cats, items: &head,
        msg: "ready", ok: true, status: "ped 0x0", clock: "21:53",
    };
    write(&s)?;
    Ok(format!("wrote {} ({} categories, {} items shown)", STATE_PATH, cats.len(), head.len()))
}
