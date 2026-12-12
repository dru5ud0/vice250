//! PATCHES category: VI-Patch selection (next game start) + LIVE single-byte toggles.
//!
//! Selection: Kyty's launcher reads PPSA38500.xml and treats the names in
//! PPSA38500.xml.enabled as ON. That is a file edit and always takes effect on
//! the next start (patches::toggle).
//!
//! Live: the catalogue only contains TWO patches whose applied form is a single
//! byte, and both are usually enabled at launch:
//!   "Close Game error fix"  guest 0x9065743B2  original 0x20  patched 0x01
//!   "No depth of field"     guest 0x9040252BB  original 0x02  patched 0x00
//! They are toggled in place through crate::trampoline::patch_byte (guarded
//! 1-byte /proc/pid/mem store, read back, no thread stop; see PATCHES.md for the
//! address mapping, the eboot.bin originals and the live-test evidence).
//! Every other patch in the catalogue is multi-byte; live-reverting those
//! crashed the game in the earlier experiment and they stay next-launch only.

use crate::engine::{Ctx, Item};
use crate::patches;
use std::sync::{Mutex, OnceLock};
static SEEN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

struct Entry { name: String, on: &'static str, off: &'static str }

fn entries() -> &'static [Entry] {
    static E: OnceLock<Vec<Entry>> = OnceLock::new();
    E.get_or_init(|| {
        let _ = SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
        patches::list()
            .into_iter()
            .map(|(name, _)| {
                // dedupe: the catalogue has many "HSgod ..." variants whose
                // truncated prefixes would otherwise collide
                let mut short: String = if name.chars().count() > 52 {
                    let mut s: String = name.chars().take(49).collect();
                    s.push_str("...");
                    s
                } else { name.clone() };
                {
                    let mut seen = 1usize;
                    while !SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new())).lock().map(|m| !m.contains(&short)).unwrap_or(true) {
                        seen += 1;
                        let base: String = if name.chars().count() > 44 {
                            name.chars().take(41).collect()
                        } else { name.clone() };
                        short = format!("{base} ({seen})");
                    }
                    if let Ok(mut m) = SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new())).lock() { m.insert(short.clone()); }
                } // dedupe
                let on: &'static str = Box::leak(format!("{short} ON").into_boxed_str());
                let off: &'static str = Box::leak(format!("{short} OFF").into_boxed_str());
                Entry { name, on, off }
            })
            .collect()
    })
}

fn live_toggle(c: &Ctx, addr: u64, patched: u8, original: u8, name: &str) -> Result<String, String> {
    let cur = crate::trampoline::read_guest_byte(c.pid, addr)
        .map_err(|e| format!("Live: {name}: cannot read {addr:#x}: {e}"))?;
    if cur == patched {
        crate::trampoline::patch_byte_revert(c.pid, addr, patched, original)
            .map_err(|e| format!("Live: {name}: revert failed: {e}"))?;
        Ok(format!("Live: {name} -> OFF (original {original:#04x} restored)"))
    } else if cur == original {
        crate::trampoline::patch_byte(c.pid, addr, original, patched)
            .map_err(|e| format!("Live: {name}: apply failed: {e}"))?;
        Ok(format!("Live: {name} -> ON (patched {patched:#04x})"))
    } else {
        Err(format!(
            "Live: {name}: byte at {addr:#x} is {cur:#04x}, neither patched {patched:#04x} nor original {original:#04x}"
        ))
    }
}

pub fn items() -> Vec<Item> {
    // live single-byte toggles first: they are the ones that act immediately
    let mut out: Vec<Item> = Vec::new();
    out.push(Item::new("Live: Close Game error fix", |c: &Ctx| {
        live_toggle(c, 0x9065743B2, 0x01, 0x20, "Close Game error fix")
    }));
    out.push(Item::new("Live: No depth of field", |c: &Ctx| {
        live_toggle(c, 0x9040252BB, 0x00, 0x02, "No depth of field")
    }));
    let state = patches::list();
    for e in entries() {
        let on = state.iter().find(|(n, _)| *n == e.name).map(|(_, b)| *b).unwrap_or(false);
        let label = if on { e.on } else { e.off };
        let name: &'static str = Box::leak(e.name.clone().into_boxed_str());
        out.push(Item::new(label, move |_ctx: &Ctx| patches::toggle(name)));
    }
    out
}
