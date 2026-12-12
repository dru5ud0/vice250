//! Feature categories. Each module returns its own items; the UI shows them as tabs.

use crate::engine::Ctx;

pub mod anims_;
pub mod camera_;
pub mod chaos_;
pub mod entity_;
pub mod extra_;
pub mod models_;
pub mod patches_;
pub mod self_;
pub mod spawn_;   // vehicle spawner on the script-tick trampoline (works: see SPAWN.md)
pub mod teleport_;
pub mod vehicle_;
pub mod weather_;
pub mod world_;
pub mod weapons_;


/// Items that CREATE entities crash this build: our gdb-injected calls run with a
/// swapped script-thread pointer but not inside a real script VM, so any native that
/// allocates a game entity (CREATE_PED / CREATE_VEHICLE / ADD_EXPLOSION) dereferences
/// null and takes the game down (verified twice: exit=65, guest frame eboot+0x537866a
/// and inside CREATE_PED). They are filtered out centrally instead of trusted.
fn unsafe_label(label: &str) -> bool {
    let lower = label.to_ascii_lowercase();
    // Entity creation crashes the emulator (verified): CREATE_PED/VEHICLE/...
    if lower.contains("spawn") || lower.contains("create ped") || lower.contains("create vehicle") {
        return true;
    }

    let l = label.to_ascii_lowercase();
    l.starts_with("explode")
        || l.contains("kill nearby peds with explosions")
        || l.contains("spawn lucia") || l.contains("spawn jason") || l.contains("spawn mandy")
        || l.starts_with("become ")
        || l.starts_with("clear area")
        || l.starts_with("free cam")          // CREATE_CAM allocates a script camera
        || l.starts_with("teleport up")       // drops the player: fall damage killed the player in testing
        || l.starts_with("launch player")     // same fall-damage hazard
        || l.starts_with("launch nearby")     // throws traffic around; falls hurt the player
        || l.starts_with("kill nearby")       // entity-affecting, untested against the crash class
        || l.starts_with("money: add")        // does not touch the wallet (verified: stacks unchanged)
        || l.starts_with("money: fill")       // same
        || l.contains("give cash")            // same
}


// ---------------------------------------------------------------- toggles ---
//
// The feature modules describe a boolean as two items ("God mode ON" / "God mode
// OFF"). A menu should show ONE switch that flips. merge_toggles() folds each
// pair into a single item whose label carries the current state (the renderer
// draws the ON/OFF badge from the label suffix) and whose action flips it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

fn toggle_state() -> &'static Mutex<HashMap<String, bool>> {
    static S: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

fn toggle_labels() -> &'static Mutex<HashMap<String, (&'static str, &'static str)>> {
    static S: OnceLock<Mutex<HashMap<String, (&'static str, &'static str)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// "Infinite health ON (heal + regen)" -> ("infinite health", "Infinite health")
fn split_state(label: &'static str) -> Option<(String, &'static str, bool)> {
    let (base, on) = {
        let mut found = None;
        for marker in [" ON", " OFF"] {
            if let Some(pos) = label.find(marker) {
                let rest = &label[pos + marker.len()..];
                if rest.is_empty() || rest.starts_with(" (") {
                    found = Some((label[..pos].trim_end(), marker == " ON"));
                    break;
                }
            }
        }
        found?
    };
    // drop a trailing parenthetical so "Infinite health ON (heal + regen)" matches "Infinite health OFF"
    let base = match base.rfind(" (") {
        Some(i) if base.ends_with(')') => base[..i].trim_end(),
        _ => base.trim_end(),
    };
    let key = base.to_ascii_lowercase();
    Some((key, base, on))
}

fn paired_labels(key: &str, base: &'static str) -> (&'static str, &'static str) {
    let mut m = toggle_labels().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = m.get(key) { return *v; }
    let on: &'static str = Box::leak(format!("{base} ON").into_boxed_str());
    let off: &'static str = Box::leak(format!("{base} OFF").into_boxed_str());
    m.insert(key.to_string(), (on, off));
    (on, off)
}

fn merge_toggles(items: Vec<crate::engine::Item>) -> Vec<crate::engine::Item> {
    use crate::engine::Item;

    struct Pair { on: Option<Item>, off: Option<Item>, base: &'static str }
    let mut order: Vec<String> = Vec::new();
    let mut pairs: HashMap<String, Pair> = HashMap::new();
    let mut plain: Vec<Item> = Vec::new();

    for it in items {
        match split_state(it.label) {
            Some((key, base, is_on)) => {
                if !pairs.contains_key(&key) {
                    order.push(key.clone());
                    pairs.insert(key.clone(), Pair { on: None, off: None, base });
                }
                let p = pairs.get_mut(&key).unwrap();
                if is_on { p.on = Some(it); } else { p.off = Some(it); }
            }
            None => plain.push(it),
        }
    }

    let mut merged: Vec<Item> = Vec::new();
    for key in order {
        let Some(p) = pairs.remove(&key) else { continue };
        let (on, off) = match (p.on, p.off) {
            (Some(on), Some(off)) => (on, off),
            (a, b) => {
                // only one side exists: leave it alone
                if let Some(x) = a { plain.push(x); }
                if let Some(x) = b { plain.push(x); }
                continue;
            }
        };
        let (label_on, label_off) = paired_labels(&key, p.base);
        let on_run = on.run;
        let off_run = off.run;
        let k = key.clone();
        let run: Box<dyn Fn(&Ctx) -> Result<String, String>> = Box::new(move |c: &Ctx| {
            let cur = {
                let st = toggle_state().lock().unwrap_or_else(|e| e.into_inner());
                *st.get(&k).unwrap_or(&false)
            };
            let res = if cur { off_run(c) } else { on_run(c) };
            {
                let mut st = toggle_state().lock().unwrap_or_else(|e| e.into_inner());
                st.insert(k.clone(), !cur);
            }
            res
        });
        let cur = {
            let st = toggle_state().lock().unwrap_or_else(|e| e.into_inner());
            *st.get(&key).unwrap_or(&false)
        };
        merged.push(Item { label: if cur { label_on } else { label_off }, run });
    }

    merged.extend(plain);
    merged
}


fn safe(items: Vec<crate::engine::Item>) -> Vec<crate::engine::Item> {
    merge_toggles(items).into_iter().filter(|i| !unsafe_label(i.label)).collect()
}

/// Filter only: for categories whose items already carry their own state
/// (PATCHES builds its labels from the launcher's enabled list).
fn safe_plain(items: Vec<crate::engine::Item>) -> Vec<crate::engine::Item> {
    items.into_iter().filter(|i| !unsafe_label(i.label)).collect()
}

pub type Category = (&'static str, fn() -> Vec<crate::engine::Item>);

pub fn categories() -> Vec<Category> {
    // Ordered by how often a menu is actually used, not alphabetically:
    // player first, then what you reach for during play, then world/settings,
    // then cosmetics and diagnostics last (matches the reference menus:
    // Player, Weapons, Vehicle, World, Teleport, Model, Fun, Settings).
    vec![
        ("SELF", || safe(self_::items())),
        ("WEAPONS", || safe(weapons_::items())),
        ("VEHICLES", || safe(vehicle_::items())),
        ("SPAWN", || safe(spawn_::items())),
        ("TELEPORT", || safe(teleport_::items())),
        ("WORLD", || safe(world_::items())),
        ("WEATHER", || safe(weather_::items())),
        ("PATCHES", || safe_plain(patches_::items())),
        ("ENTITY", || safe(entity_::items())),
        ("CAMERA", || safe(camera_::items())),
        ("MODELS", || safe(models_::items())),
        ("ANIMS", || safe(anims_::items())),
        ("CHAOS", || safe(chaos_::items())),
        ("EXTRA", || safe(extra_::items())),
    ]
}
pub fn run(cat: usize, idx: usize, ctx: &Ctx) -> Result<String, String> {
    let cats = categories();
    let (_, f) = cats.get(cat).ok_or("bad category")?;
    let items = f();
    let it = items.get(idx).ok_or("bad item")?;
    (it.run)(ctx)
}
