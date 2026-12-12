//! World, time, weather, traffic and money features.
//!
//! Native hashes below were looked up in research/gta6-menu-base/NATIVES.md and every one of
//! them was grepped in research/gta6-menu-base/src/NativeTable.h (PS5 01.002.001 table).
//! Game globals are raw RVAs relative to crate::call::GUEST_BASE, taken from the same menu base
//! (game.rs already uses the same RVA scheme for LocalPlayerPed).
//!
//! ABI: entity/Ped/Vehicle arguments are 128-bit refs (two u64 slots) - the only natives here
//! that take a Ped are GET_PED_MONEY / SET_PED_MONEY, and those go through Ctx::native_entity.
//! Vector3 arguments are two slots: {x,y} packed into slot0, {z,pad} into slot1.

use crate::call::GUEST_BASE;
use crate::engine::{joaat, Ctx, Item};
use std::sync::atomic::{AtomicI32, Ordering};

// ---- clock / time ----
const SET_CLOCK_TIME: u64 = 0x04D21127C5AD3A60; // int hour, int minute, int second, BOOL b3
const ADD_TO_CLOCK_TIME: u64 = 0x88FE2CC95483DAE3; // int hours, int minutes, int seconds
const GET_CLOCK_HOURS: u64 = 0x3D4E6E6637D30DF7; // -> int
const GET_MS_PER_GAME_MINUTE: u64 = 0x9AFE13AD1B3472ED; // -> int
const SET_MS_PER_GAME_MINUTE: u64 = 0xB7253097FB1124C7; // int ms
const SET_TIME_SCALE: u64 = 0xAF7AB7A9697D509F; // float timeScale

// ---- weather ----
const SET_WEATHER_NOW_PERSIST: u64 = 0x01F6A4A5A6E8B0E5; // Hash, BOOL, BOOL, BOOL, float, BOOL, BOOL
const SET_WEATHER_FROZEN: u64 = 0x247EEB5028B53208; // BOOL
const GET_NEXT_WEATHER_HASH: u64 = 0x09D5557CAEFDE2C9; // -> Hash
const GET_RAIN_LEVEL: u64 = 0x3ECFDDB46CE4A0B3; // -> float
const SET_RAIN: u64 = 0xD97CF029E6C203FA; // float intensity
const LIGHTNING_AT_COORDS: u64 = 0x2E86A683986BCAC8; // Vector3

// ---- world / map / traffic ----
const DISABLE_FAR_ARTIFICIAL_LIGHTS: u64 = 0x953D811632D7B1D0; // BOOL blackout
const REVEAL_FOW_COORD: u64 = 0xA99134918CCB7BFD; // Vector3 coords, Hash p3
const DISABLE_AMBIENT_ROAD_POPULATION: u64 = 0x577DA37A39233D5C; // BOOL, BOOL
const CLEAR_AREA: u64 = 0x15882A4EC477D569; // Vector3 coords, float radius, int flag

// ---- ped money (first arg is a 128-bit Ped ref; use Ctx::native_entity) ----
const GET_PED_MONEY: u64 = 0x45784518C096EBA4; // Ped ref -> Hash (cash on hand)
const SET_PED_MONEY: u64 = 0x797B3E4A563769F1; // Ped ref, int amount

// Game globals, RVA from GUEST_BASE (same units as game::K_LOCAL_PED = 0xDCDBCB0).
const K_WEATHER_COUNT: u64 = 0x0D796A00; // u32 number of weather types (live: 168)
const K_WEATHER_TYPES: u64 = 0x0D796A38; // u64 -> array of { Hash at +0 } stride 0x38
const WEATHER_STRIDE: u64 = 0x38;
const K_DENSITY: [u64; 6] = [
    0x0B14EC60, 0x0B14EC68, 0x0B14EC6C, 0x0B14EC70, 0x0B14EC74, 0x0B14EC78,
];
// kGetInventory(handle) component lookup, disassembled from the live image (RVA 0x1ADFF60).
const K_INV_COMPONENT_ELEM: u64 = 0x0DCECE4C; // u32 element stride
const K_INV_COMPONENT_TABLE: u64 = 0x0DCECE58; // u64 -> u16 component-index table
const K_INV_COMPONENT_MANAGER: u64 = 0x0DCECE68; // u64 -> component manager
const K_CASH_ITEM: u32 = 0x7C407083; // currency_cash item hash (gta6-menu-base kCurrencyCash)

const FOW_STEP: f32 = 200.0; // reference menu reveals the map on a 200 m grid
const CLEAR_RADIUS: f32 = 150.0;

static SAVED_MS_PER_MINUTE: AtomicI32 = AtomicI32::new(0);

fn fbits(v: f32) -> u64 {
    (v as f32).to_bits() as u64
}

/// Pack a Vector3 like the engine's NativeInvoker does: two 8-byte argument slots,
/// slot0 = x | y << 32, slot1 = z | pad << 32.
fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [
        (x.to_bits() as u64) | ((y.to_bits() as u64) << 32),
        z.to_bits() as u64,
    ]
}

// ---------------------------------------------------------------- menu

pub fn items() -> Vec<Item> {
    let mut v = Vec::new();
    v.extend(time_items());
    v.extend(weather_items());
    v.extend(world_items());
    v.extend(money_items());
    v
}

fn time_items() -> Vec<Item> {
    vec![
        Item::new("Set hour 00:00 (midnight)", set_hour_00),
        Item::new("Set hour 01:00", set_hour_01),
        Item::new("Set hour 02:00", set_hour_02),
        Item::new("Set hour 03:00", set_hour_03),
        Item::new("Set hour 04:00", set_hour_04),
        Item::new("Set hour 05:00", set_hour_05),
        Item::new("Set hour 06:00", set_hour_06),
        Item::new("Set hour 07:00", set_hour_07),
        Item::new("Set hour 08:00", set_hour_08),
        Item::new("Set hour 09:00", set_hour_09),
        Item::new("Set hour 10:00", set_hour_10),
        Item::new("Set hour 11:00", set_hour_11),
        Item::new("Set hour 12:00 (noon)", set_hour_12),
        Item::new("Set hour 13:00", set_hour_13),
        Item::new("Set hour 14:00", set_hour_14),
        Item::new("Set hour 15:00", set_hour_15),
        Item::new("Set hour 16:00", set_hour_16),
        Item::new("Set hour 17:00", set_hour_17),
        Item::new("Set hour 18:00", set_hour_18),
        Item::new("Set hour 19:00", set_hour_19),
        Item::new("Set hour 20:00", set_hour_20),
        Item::new("Set hour 21:00", set_hour_21),
        Item::new("Set hour 22:00", set_hour_22),
        Item::new("Set hour 23:00", set_hour_23),
        Item::new("Time: add 1 hour", add_hour),
        Item::new("Time: freeze ON", freeze_time),
        Item::new("Time: freeze OFF", unfreeze_time),
        Item::new("Game speed: normal (1x)", speed_normal),
        Item::new("Game speed: fast (2x)", speed_fast),
        Item::new("Game speed: slow (0.25x)", speed_slow),
        Item::new("Show clock hour (read)", read_hour),
    ]
}

fn weather_items() -> Vec<Item> {
    vec![
        Item::new("Weather: next (game's next type)", weather_next),
        Item::new("Weather: clear", weather_clear),
        Item::new("Weather: rain", weather_rain),
        Item::new("Weather: fog", weather_fog),
        Item::new("Weather: thunder", weather_thunder),
        Item::new("Weather: rain intensity max", rain_max),
        Item::new("Weather: rain intensity zero", rain_zero),
        Item::new("Weather: freeze ON", weather_freeze_on),
        Item::new("Weather: freeze OFF", weather_freeze_off),
        Item::new("Weather: lightning at player", lightning_here),
        Item::new("Show next weather type (read)", read_next_weather),
        Item::new("Show rain level (read)", read_rain_level),
    ]
}

fn world_items() -> Vec<Item> {
    vec![
        Item::new("Blackout ON", blackout_on),
        Item::new("Blackout OFF", blackout_off),
        Item::new("Reveal map fog: 3x3 around player", reveal_map_around),
        Item::new("Reveal map fog: player only (test)", reveal_map_here),
        Item::new("Traffic: stop ambient spawning ON", ambient_traffic_on),
        Item::new("Traffic: stop ambient spawning OFF", ambient_traffic_off),
        Item::new("Freeze traffic ON", freeze_traffic_on),
        Item::new("Freeze traffic OFF", freeze_traffic_off),
        Item::new("Traffic density: up (2x)", density_up),
        Item::new("Traffic density: normal (1x)", density_normal),
        Item::new("Traffic density: down (0.5x)", density_down),
        Item::new("Empty city ON", empty_city_on),
        Item::new("Empty city OFF", empty_city_off),
        Item::new("Show density globals (read)", read_density),
        Item::new("Clear entities around player", clear_area_here),
        Item::new("Show player position (read)", show_position),
        Item::new("Show player ped ref (read)", show_ped_ref),
    ]
}

fn money_items() -> Vec<Item> {
    vec![
        Item::new("Money: show cash (read)", money_show),
        Item::new("Money: read cash stacks (diag)", money_read),
        Item::new("Money: add $10,000", money_add),
        Item::new("Money: fill cash to $100,000", money_fill),
    ]
}

// ---------------------------------------------------------------- time

fn set_hour(c: &Ctx, hour: i32) -> Result<String, String> {
    let h = hour.clamp(0, 23);
    c.ok(SET_CLOCK_TIME, &[h as u64, 0, 0, 0])?;
    Ok(format!("clock set to {h:02}:00"))
}

macro_rules! hour_setters {
    ($($name:ident = $hour:expr),* $(,)?) => {
        $(fn $name(c: &Ctx) -> Result<String, String> { set_hour(c, $hour) })*
    };
}

hour_setters! {
    set_hour_00 = 0, set_hour_01 = 1, set_hour_02 = 2, set_hour_03 = 3,
    set_hour_04 = 4, set_hour_05 = 5, set_hour_06 = 6, set_hour_07 = 7,
    set_hour_08 = 8, set_hour_09 = 9, set_hour_10 = 10, set_hour_11 = 11,
    set_hour_12 = 12, set_hour_13 = 13, set_hour_14 = 14, set_hour_15 = 15,
    set_hour_16 = 16, set_hour_17 = 17, set_hour_18 = 18, set_hour_19 = 19,
    set_hour_20 = 20, set_hour_21 = 21, set_hour_22 = 22, set_hour_23 = 23,
}

fn add_hour(c: &Ctx) -> Result<String, String> {
    c.ok(ADD_TO_CLOCK_TIME, &[1, 0, 0])?;
    Ok("clock advanced by 1 hour".to_string())
}

fn freeze_time(c: &Ctx) -> Result<String, String> {
    let cur = c.native_int(GET_MS_PER_GAME_MINUTE, &[])?;
    if cur > 0 && cur < i32::MAX {
        SAVED_MS_PER_MINUTE.store(cur, Ordering::Relaxed);
    }
    c.ok(SET_MS_PER_GAME_MINUTE, &[0x7FFF_FFFF])?;
    Ok(format!(
        "time frozen (was {cur} ms per game minute); use Time: freeze OFF"
    ))
}

fn unfreeze_time(c: &Ctx) -> Result<String, String> {
    let saved = SAVED_MS_PER_MINUTE.load(Ordering::Relaxed);
    let ms = if saved > 0 { saved } else { 2000 };
    c.ok(SET_MS_PER_GAME_MINUTE, &[ms as u64])?;
    Ok(format!("time running again ({ms} ms per game minute)"))
}

fn time_scale(c: &Ctx, scale: f32) -> Result<String, String> {
    c.ok(SET_TIME_SCALE, &[fbits(scale)])?;
    Ok(format!("game speed {scale:.2}x"))
}

fn speed_normal(c: &Ctx) -> Result<String, String> {
    time_scale(c, 1.0)
}

fn speed_fast(c: &Ctx) -> Result<String, String> {
    time_scale(c, 2.0)
}

fn speed_slow(c: &Ctx) -> Result<String, String> {
    time_scale(c, 0.25)
}

fn read_hour(c: &Ctx) -> Result<String, String> {
    let h = c.native_int(GET_CLOCK_HOURS, &[])?;
    Ok(format!("clock hour = {h}"))
}

// ---------------------------------------------------------------- weather

fn weather_types(c: &Ctx) -> Result<Vec<u32>, String> {
    let count = c
        .read_u32(GUEST_BASE + K_WEATHER_COUNT)
        .ok_or("weather type count not readable (game not loaded?)")?;
    if count == 0 || count > 512 {
        return Err(format!("implausible weather type count {count}"));
    }
    let table = c
        .read_u64(GUEST_BASE + K_WEATHER_TYPES)
        .ok_or("weather type table pointer not readable")?;
    if table == 0 {
        return Err("weather type table pointer is null".to_string());
    }
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as u64 {
        match c.read_u32(table + WEATHER_STRIDE * i) {
            Some(h) => out.push(h),
            None => break,
        }
    }
    if out.is_empty() {
        return Err("weather type table is empty".to_string());
    }
    Ok(out)
}

/// Pick the first weather type name the game actually has, then set that type now (persisting).
fn set_weather_named(c: &Ctx, names: &[&'static str]) -> Result<String, String> {
    let types = weather_types(c)?;
    for name in names {
        let want = joaat(name) as u32;
        if types.contains(&want) {
            c.ok(SET_WEATHER_NOW_PERSIST, &[want as u64, 1, 0, 0, 0, 0, 0])?;
            return Ok(format!("weather '{name}' set (type 0x{want:08X})"));
        }
    }
    Err(format!("no weather type in game table matches {names:?}"))
}

fn weather_next(c: &Ctx) -> Result<String, String> {
    let next = c.native(GET_NEXT_WEATHER_HASH, &[])? as u32;
    if next == 0 {
        return Err("game reports next weather hash 0".to_string());
    }
    c.ok(SET_WEATHER_NOW_PERSIST, &[next as u64, 1, 0, 0, 0, 0, 0])?;
    Ok(format!("weather jumped to next type 0x{next:08X}"))
}

fn weather_clear(c: &Ctx) -> Result<String, String> {
    set_weather_named(c, &["clear", "sunny"])
}

fn weather_rain(c: &Ctx) -> Result<String, String> {
    set_weather_named(c, &["rain"])
}

fn weather_fog(c: &Ctx) -> Result<String, String> {
    set_weather_named(c, &["fog"])
}

fn weather_thunder(c: &Ctx) -> Result<String, String> {
    set_weather_named(c, &["thunder", "thunderstorm"])
}

fn rain_max(c: &Ctx) -> Result<String, String> {
    c.ok(SET_RAIN, &[fbits(1.0)])?;
    Ok("rain intensity 1.0".to_string())
}

fn rain_zero(c: &Ctx) -> Result<String, String> {
    c.ok(SET_RAIN, &[fbits(0.0)])?;
    Ok("rain intensity 0.0".to_string())
}

fn weather_freeze_on(c: &Ctx) -> Result<String, String> {
    c.ok(SET_WEATHER_FROZEN, &[1])?;
    Ok("weather frozen".to_string())
}

fn weather_freeze_off(c: &Ctx) -> Result<String, String> {
    c.ok(SET_WEATHER_FROZEN, &[0])?;
    Ok("weather unfrozen".to_string())
}

fn lightning_here(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    let v = vec3(x, y, z);
    c.ok(LIGHTNING_AT_COORDS, &[v[0], v[1]])?;
    Ok(format!("lightning flash at {x:.0}, {y:.0}, {z:.0}"))
}

fn read_next_weather(c: &Ctx) -> Result<String, String> {
    let h = c.native(GET_NEXT_WEATHER_HASH, &[])? as u32;
    Ok(format!("next weather type hash = 0x{h:08X}"))
}

fn read_rain_level(c: &Ctx) -> Result<String, String> {
    let v = c.native_f32(GET_RAIN_LEVEL, &[])?;
    Ok(format!("rain level = {v:.3}"))
}

// ---------------------------------------------------------------- world

fn blackout_on(c: &Ctx) -> Result<String, String> {
    c.ok(DISABLE_FAR_ARTIFICIAL_LIGHTS, &[1])?;
    Ok("blackout on (far artificial lights disabled)".to_string())
}

fn blackout_off(c: &Ctx) -> Result<String, String> {
    c.ok(DISABLE_FAR_ARTIFICIAL_LIGHTS, &[0])?;
    Ok("blackout off".to_string())
}

fn reveal_fow_at(c: &Ctx, x: f32, y: f32) -> Result<(), String> {
    let v = vec3(x, y, 0.0);
    c.ok(REVEAL_FOW_COORD, &[v[0], v[1], 0])?;
    Ok(())
}

fn reveal_map_around(c: &Ctx) -> Result<String, String> {
    let (x, y, _z) = c.pos().ok_or("player position unavailable")?;
    let mut done = 0i32;
    let mut last_err: Option<String> = None;
    for dy in -1i32..=1 {
        for dx in -1i32..=1 {
            match reveal_fow_at(c, x + dx as f32 * FOW_STEP, y + dy as f32 * FOW_STEP) {
                Ok(()) => done += 1,
                Err(e) => {
                    if last_err.is_none() {
                        last_err = Some(e);
                    }
                }
            }
        }
    }
    if done == 0 {
        return Err(last_err.unwrap_or_else(|| "no fog cells revealed".to_string()));
    }
    Ok(format!(
        "revealed {done} map fog cells around {x:.0}, {y:.0}"
    ))
}

fn reveal_map_here(c: &Ctx) -> Result<String, String> {
    let (x, y, _z) = c.pos().ok_or("player position unavailable")?;
    reveal_fow_at(c, x, y)?;
    Ok(format!("revealed map fog cell at {x:.0}, {y:.0}"))
}

fn ambient_traffic_on(c: &Ctx) -> Result<String, String> {
    c.ok(DISABLE_AMBIENT_ROAD_POPULATION, &[0, 0])?;
    Ok("ambient road population enabled".to_string())
}

fn ambient_traffic_off(c: &Ctx) -> Result<String, String> {
    c.ok(DISABLE_AMBIENT_ROAD_POPULATION, &[1, 0])?;
    Ok("ambient road population disabled (existing cars despawn over time)".to_string())
}

fn freeze_traffic_on(_c: &Ctx) -> Result<String, String> {
    Err("no native found: freeze traffic (FREEZE_ENTITY_POSITION needs a Vehicle ref plus iteration over traffic refs; use Traffic: stop ambient spawning)".to_string())
}

fn freeze_traffic_off(_c: &Ctx) -> Result<String, String> {
    Err(
        "no native found: freeze traffic OFF (same reason; use Traffic: stop ambient spawning OFF)"
            .to_string(),
    )
}

fn density(c: &Ctx, value: f32) -> Result<String, String> {
    let mut ok = 0u32;
    for off in K_DENSITY {
        if c.write_f32(GUEST_BASE + off, value) {
            ok += 1;
        }
    }
    if ok == 0 {
        return Err("population density globals not writable".to_string());
    }
    Ok(format!(
        "density globals {ok}/6 set to {value:.2} (game may refresh them)"
    ))
}

fn density_up(c: &Ctx) -> Result<String, String> {
    density(c, 2.0)
}

fn density_normal(c: &Ctx) -> Result<String, String> {
    density(c, 1.0)
}

fn density_down(c: &Ctx) -> Result<String, String> {
    density(c, 0.5)
}

fn empty_city_on(c: &Ctx) -> Result<String, String> {
    density(c, 0.0)
}

fn empty_city_off(c: &Ctx) -> Result<String, String> {
    density(c, 1.0)
}

fn read_density(c: &Ctx) -> Result<String, String> {
    let mut vals: Vec<String> = Vec::new();
    for off in K_DENSITY {
        match c.read_f32(GUEST_BASE + off) {
            Some(v) => vals.push(format!("{v:.2}")),
            None => vals.push("?".to_string()),
        }
    }
    Ok(format!("density globals = [{}]", vals.join(", ")))
}

fn clear_area_here(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    let v = vec3(x, y, z);
    c.ok(CLEAR_AREA, &[v[0], v[1], fbits(CLEAR_RADIUS), 0])?;
    Ok(format!(
        "cleared entities within {CLEAR_RADIUS:.0} m of player"
    ))
}

fn show_position(c: &Ctx) -> Result<String, String> {
    match c.pos() {
        Some((x, y, z)) => Ok(format!("player at {x:.1}, {y:.1}, {z:.1}")),
        None => Err("player position unavailable".to_string()),
    }
}

fn show_ped_ref(c: &Ctx) -> Result<String, String> {
    let r = c.ped_ref()?;
    Ok(format!("ped ref lo=0x{:016X} hi=0x{:016X}", r[0], r[1]))
}

// ---------------------------------------------------------------- money

fn money_show(c: &Ctx) -> Result<String, String> {
    let v = c.native_entity(GET_PED_MONEY, &[])?;
    Ok(format!("GET_PED_MONEY(ped) = {v} (as signed {})", v as i64))
}

fn money_add(c: &Ctx) -> Result<String, String> {
    let before = c.native_entity(GET_PED_MONEY, &[])? as i64;
    if !(0..=i32::MAX as i64).contains(&before) {
        return Err(format!("GET_PED_MONEY returned implausible value {before}"));
    }
    let want = before.saturating_add(10_000);
    c.native_entity(SET_PED_MONEY, &[want as u64])?;
    let after = c.native_entity(GET_PED_MONEY, &[])? as i64;
    Ok(format!("cash {before} -> {after} (requested {want})"))
}

fn money_fill(c: &Ctx) -> Result<String, String> {
    let before = c.native_entity(GET_PED_MONEY, &[])? as i64;
    c.native_entity(SET_PED_MONEY, &[100_000])?;
    let after = c.native_entity(GET_PED_MONEY, &[])? as i64;
    Ok(format!("cash {before} -> {after} (requested 100000)"))
}

/// Resolve the local player's inventory component pointer by replaying kGetInventory(handle)
/// (RVA 0x1ADFF60) with plain memory reads: component-index table lookup into the component
/// manager's block array. Read-only; returns None when anything looks off.
fn ped_inventory(c: &Ctx) -> Option<u64> {
    let ped = c.ped();
    if ped == 0 {
        return None;
    }
    let handle = c.read_u32(ped + 0x9C)?;
    if handle & 0x003E_0000 != 0x0006_0000 {
        return None;
    }
    let elem = c.read_u32(GUEST_BASE + K_INV_COMPONENT_ELEM)? as u64;
    let table = c.read_u64(GUEST_BASE + K_INV_COMPONENT_TABLE)?;
    let manager = c.read_u64(GUEST_BASE + K_INV_COMPONENT_MANAGER)?;
    if table == 0 || manager == 0 {
        return None;
    }
    let slot = (handle & 0x1FFFF) as u64 * elem + 0x26;
    let word = c.read_u32(table + slot * 2)? & 0xFFFF;
    if word == 0xFFFF {
        return None;
    }
    let block = c.read_u64(manager + 0x260)?;
    let stride = c.read_u64(manager + 0x268)?;
    let comp = block.wrapping_add((word as u64).wrapping_mul(stride));
    if comp == 0 {
        return None;
    }
    let inv = c.read_u64(comp + 0x18)?;
    if inv == 0 {
        return None;
    }
    Some(inv)
}

/// Walk the inventory and collect every currency_cash item stack (amount at item+0x18,
/// location word at item+0x40). Mirrors gta6-menu-base Gta6More::FindCashStacks.
fn cash_stacks(c: &Ctx) -> Result<Vec<(i64, u32)>, String> {
    let inv = ped_inventory(c).ok_or("player inventory not found (game still loading?)")?;
    let v = c
        .read_u64(inv + 0x10)
        .ok_or("inventory data pointer unreadable")?;
    if v == 0 {
        return Err("inventory data pointer is null".to_string());
    }
    let blocks = c
        .read_u32(v + 0x60)
        .ok_or("inventory block count unreadable")?;
    let base = c
        .read_u64(v + 0x68)
        .ok_or("inventory block array unreadable")?;
    if base == 0 || blocks == 0 || blocks > 512 {
        return Err(format!(
            "implausible inventory block layout (blocks={blocks})"
        ));
    }
    let mut out: Vec<(i64, u32)> = Vec::new();
    for b in 0..blocks as u64 {
        let block = base + 400 * b;
        let (w0, w1) = match (c.read_u64(block), c.read_u64(block + 8)) {
            (Some(a), Some(b2)) => (a, b2),
            _ => break,
        };
        for j in 0..16u64 {
            let flag = if j < 8 {
                (w0 >> (8 * j)) & 0xFF
            } else {
                (w1 >> (8 * (j - 8))) & 0xFF
            };
            if (flag as u8 as i8) < 0 {
                continue;
            }
            let group = match c.read_u64(block + 16 + 24 * j + 0x10) {
                Some(g) => g,
                None => continue,
            };
            if group == 0 {
                continue;
            }
            let items = match c.read_u64(group + 8) {
                Some(i) => i,
                None => continue,
            };
            let count = (c.read_u32(group + 0x10).unwrap_or(0) & 0xFFFF) as u64;
            if items == 0 || count == 0 || count > 4096 {
                continue;
            }
            for k in 0..count {
                let item = match c.read_u64(items + 8 * k) {
                    Some(i) => i,
                    None => break,
                };
                if item == 0 {
                    continue;
                }
                let def = c.read_u64(item + 0x38).unwrap_or(0);
                if c.read_u32(def + 8).unwrap_or(0) != K_CASH_ITEM {
                    continue;
                }
                let amount = c.read_u64(item + 0x18).map(|x| x as i64).unwrap_or(0);
                let loc = c.read_u32(item + 0x40).unwrap_or(0);
                out.push((amount, loc));
            }
        }
    }
    Ok(out)
}

fn money_read(c: &Ctx) -> Result<String, String> {
    let mut stacks = cash_stacks(c)?;
    if stacks.is_empty() {
        return Err("no currency_cash stacks in inventory (pick up some cash first)".to_string());
    }
    stacks.sort_by_key(|&(_, loc)| loc);
    let parts: Vec<String> = stacks
        .iter()
        .map(|&(amount, loc)| format!("{amount} (loc 0x{loc:08X})"))
        .collect();
    let total: i64 = stacks.iter().map(|&(amount, _)| amount).sum();
    Ok(format!(
        "{} cash stacks, total {total}: {}",
        stacks.len(),
        parts.join(", ")
    ))
}
