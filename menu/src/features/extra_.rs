//! "EXTRA" category: read-only player/world diagnostics plus the verified safe setters.
//!
//! Nothing here creates, clones or deletes an entity: the natives used are read-only
//! queries plus a few simple state setters that were exercised live on the BC-250 without
//! a crash (SET_ENTITY_INVINCIBLE, SET_ENTITY_HEALTH, SET_CLOCK_TIME).
//! CREATE_PED / CREATE_VEHICLE / ADD_EXPLOSION / CREATE_CAM are deliberately absent: they
//! take this build down because the gdb-injected calls run outside a real script VM.
//!
//! Every native hash below was grepped in research/gta6-menu-base/src/NativeTable.h
//! (PS5 01.002.001, 6472 entries) and cross-checked in NATIVES.md. Live checks against the
//! running emulator:
//!   GET_ENTITY_HEALTH(ped_ref) = 130, GET_ENTITY_MAX_HEALTH(ped_ref) = 130,
//!   GET_ENTITY_MODEL(ped_ref) = 0x6B13B6B43F959856 (Lucia), GET_ENTITY_SPEED = 0.0,
//!   GET_ENTITY_HEADING = 5.457 rad, GET_PLAYER_WANTED_LEVEL = 0, GET_WANTED_SCORE = 0,
//!   IS_PED_IN_ANY_VEHICLE(ped,0,0,0) = 0 (no car), _GET_PED_ARMOUR_SLOT(ped,0..5) = -1.0,
//!   GET_CLOCK_HOURS/MINUTES/SECONDS + day-of-week/day-of-month/month/year are plausible,
//!   _IS_CLOCK_PAUSED = 0, _GET_PED_LIFE_STATE = 0, IS_ENTITY_DEAD = 0,
//!   SET_CLOCK_TIME(12,34,0,0) moved GAME_CLOCK (read back from memory, then restored),
//!   SET_ENTITY_INVINCIBLE ON/OFF ran cleanly, and SET_ENTITY_HEALTH (from the max-health
//!   query) restores health (read back with GET_ENTITY_HEALTH).
//!
//! Deliberately skipped: SET_WEATHER_TYPE_NOW_PERSIST (0x01F6A4A5A6E8B0E5) is in the table
//! and listed as safe, but a call with a weather Hash that IS in this build's 168-type
//! table (rain 0x54A69840, and the current type 0x5C46EF51) never changed 0xD796D10 /
//! 0xD796D14 nor GET_RAIN_LEVEL (0x3ECFDDB46CE4A0B3) over 13 s. No weather setter item is
//! offered rather than reporting a success the game does not apply.
//!
//! ABI: Entity/Ped is a 128-bit script ref = TWO u64 slots (Ctx::ped_ref), extra args
//! follow; a float return arrives as f32 bits in the low 32 bits of return slot 0.
//!
//! Entity pools: both are CPool<T> reached through a pointer global. Pool object:
//! entries base +0x00, stride +0x08 (u32), capacity +0x0C (u32), slot_flags +0x20 (u32*),
//! active_mask +0x28 (u32); a slot is occupied iff ((~slot_flags[i] & active_mask) == 0).
//! Verified live against gta6-menu-base Gta6.cpp ResolveVehicle()/FunNearby() (same
//! layout): vehicle pool global = 0xD827180 (the brief's address; it holds the same pool
//! pointer as the menu base kVehiclePool 0xE799510) and ped pool global = 0xE799518
//! (menu base kPedPool). The PED_POOL_DIRECT address 0xDCCCE80 reads 0 in this build,
//! which is why the pointer global is used; the ped pool was located, so ped counts are
//! included (278 occupied, all entity_type 3, verified live).
//!
//! Game globals are RVAs from crate::call::GUEST_BASE (0x900000000):
//!   0x0DCEC6D0 GAME_CLOCK: 8 x int32 dow, day, month, year, hour, min, sec, ms
//!   0x0A913724 time scale (float, Gta6.cpp kTimeScale)
//!   0x0D796A00 weather type count, 0x0D796A38 weather type table (stride 0x38, hash +0)
//!   0x0D796D10 current weather type index (Gta6More.cpp SetWeather)
//!   0x0B14EC60..0x0B14EC78 six density multiplier floats (Gta6.cpp kDensity)
//!   0x0B194BA0 GAME_STATE_FLAGS (u32, OFFSETS.md; 0 in free roam - reported raw)

use crate::call::GUEST_BASE;
use crate::engine::{joaat, Ctx, Item};
use crate::game::Game;

// ---------------------------------------------------------------- natives --
// Read-only entity / ped queries.
const GET_ENTITY_HEALTH: u64 = 0x158C3F087DC97878; // (Entity) -> int
const GET_ENTITY_MAX_HEALTH: u64 = 0x17CDB10CB8FF5BE9; // (Ped) -> int
const GET_ENTITY_SPEED: u64 = 0x5ACC207E04945AEF; // (Entity) -> float
const GET_ENTITY_HEADING: u64 = 0x91D0AAF83DCF226A; // (Entity) -> float
const GET_ENTITY_MODEL: u64 = 0x6DEF2C9A2589560C; // (Entity) -> 64-bit model key
const IS_ENTITY_DEAD: u64 = 0x18AFB44582A4E077; // (Entity) -> BOOL
const IS_PED_IN_ANY_VEHICLE: u64 = 0xE2DA35F466854298; // (Ped, BOOL, BOOL, BOOL) -> BOOL
const GET_PED_ARMOUR_SLOT: u64 = 0x9B2B5774602469A3; // (Ped, int slot) -> float
const GET_PED_LIFE_STATE: u64 = 0x7B4746AD264EF619; // (Ped) -> int
const GET_PLAYER_WANTED_LEVEL: u64 = 0xF6740262543ACD06; // (Ped) -> int
const GET_WANTED_SCORE: u64 = 0xB7E09B7422A029FE; // (Ped) -> int
const GET_CLOCK_HOURS: u64 = 0x3D4E6E6637D30DF7;
const GET_CLOCK_MINUTES: u64 = 0x47DC2440B1E9DDCE;
const GET_CLOCK_SECONDS: u64 = 0x9D4A0F7F49EFE541;
const GET_CLOCK_DAY_OF_WEEK: u64 = 0x804CFF89B22FD2B3;
const GET_CLOCK_DAY_OF_MONTH: u64 = 0x3ABB7F5A20D02869;
const GET_CLOCK_MONTH: u64 = 0x86154E53D2BB1703;
const GET_CLOCK_YEAR: u64 = 0x73B5B7451EC9235D;
const IS_CLOCK_PAUSED: u64 = 0xE140157F368C1995;
// Safe state setters (simple state changes; live-tested, no entity allocation).
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9; // (Entity, BOOL)
const SET_CLOCK_TIME: u64 = 0x04D21127C5AD3A60; // (int hour, int minute, int second, BOOL)
const SET_ENTITY_HEALTH: u64 = 0x742054EA53D89812; // (Entity, int, Entity 2 slots, BOOL, BOOL)

// --------------------------------------------------------- player models --
// 64-bit ped archetype keys from gta6-menu-base PedModelNames.h (also used by the
// models_ feature in this crate); GET_ENTITY_MODEL returned the Lucia key for the player.
const MODEL_LUCIA: u64 = 0x6B13B6B43F959856;
const MODEL_JASON: u64 = 0xFBF1DAE41545B75D;
const MODEL_MANDY: u64 = 0x95460BFDB3907738;

// ---------------------------------------------------------------- globals --
const K_VEHICLE_POOL: u64 = 0x0D827180; // u64 -> CPool<CVehicle>*
const K_PED_POOL: u64 = 0x0E799518; // u64 -> CPool<CPed>*
const K_GAME_CLOCK: u64 = 0x0DCEC6D0; // 8 x int32
const K_TIME_SCALE: u64 = 0x0A913724; // float
const K_WEATHER_COUNT: u64 = 0x0D796A00; // u32
const K_WEATHER_TYPES: u64 = 0x0D796A38; // u64 -> array, stride 0x38, hash at +0
const K_WEATHER_CURRENT: u64 = 0x0D796D10; // u32 current weather type index
const K_GAME_STATE_FLAGS: u64 = 0x0B194BA0; // u32 (OFFSETS.md)
const K_DENSITY: [u64; 6] = [
    0x0B14EC60, 0x0B14EC68, 0x0B14EC6C, 0x0B14EC70, 0x0B14EC74, 0x0B14EC78,
];
const WEATHER_STRIDE: u64 = 0x38;

// Pool/entity layout (offsets are inside the pool object / entity object).
const POOL_STRIDE: u64 = 0x08;
const POOL_CAPACITY: u64 = 0x0C;
const POOL_SLOT_FLAGS: u64 = 0x20;
const POOL_ACTIVE_MASK: u64 = 0x28;
const ENT_ARCHETYPE: u64 = 0x20; // CBaseModelInfo*
const ENT_POS: u64 = 0x70; // local x, y, z, i16 sector x, i16 sector y
const ARCH_MODEL_KEY: u64 = 0x60; // 64-bit archetype key inside CBaseModelInfo
const MAX_POOL_BYTES: u64 = 8 * 1024 * 1024;
const RINGS: [f32; 3] = [30.0, 100.0, 300.0];

// Names checked against the live weather type table before they are reported/set.
const WEATHER_NAMES: [&str; 20] = [
    "sunny",
    "clear",
    "extrasunny",
    "clouds",
    "cloudy",
    "overcast",
    "rain",
    "drizzle",
    "clearing",
    "thunder",
    "thunderstorm",
    "storm",
    "smog",
    "foggy",
    "fog",
    "misty",
    "haze",
    "hail",
    "hurricane",
    "blizzard",
];

// ---------------------------------------------------------------- helpers --

fn as_i32(v: u64) -> i32 {
    v as u32 as i32
}

fn as_f32(v: u64) -> f32 {
    f32::from_bits(v as u32)
}

fn ent_args(r: [u64; 2], extra: &[u64]) -> Vec<u64> {
    let mut args = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    args
}

fn player_ref(c: &Ctx) -> Result<[u64; 2], String> {
    let r = c.ped_ref()?;
    if r[0] == 0 && r[1] == 0 {
        return Err("player ped ref is null (player not spawned)".to_string());
    }
    Ok(r)
}

/// Runs several natives that all take the player's entity ref in ONE emulator stop.
fn batch_entity(c: &Ctx, calls: &[(u64, &[u64])]) -> Result<Vec<u64>, String> {
    let r = player_ref(c)?;
    let list: Vec<(u64, Vec<u64>)> = calls
        .iter()
        .map(|(h, extra)| (*h, ent_args(r, extra)))
        .collect();
    c.native_batch(&list)
}

fn read_u32(g: &Game, addr: u64) -> Result<u32, String> {
    let mut b = [0u8; 4];
    g.mem
        .read_at(addr, &mut b)
        .map_err(|e| format!("read u32 at {addr:#X}: {e}"))?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64(g: &Game, addr: u64) -> Result<u64, String> {
    let mut b = [0u8; 8];
    g.mem
        .read_at(addr, &mut b)
        .map_err(|e| format!("read u64 at {addr:#X}: {e}"))?;
    Ok(u64::from_le_bytes(b))
}

fn read_f32(g: &Game, addr: u64) -> Result<f32, String> {
    let mut b = [0u8; 4];
    g.mem
        .read_at(addr, &mut b)
        .map_err(|e| format!("read f32 at {addr:#X}: {e}"))?;
    Ok(f32::from_le_bytes(b))
}

fn weather_types(g: &Game) -> Result<Vec<u32>, String> {
    let count = read_u32(g, GUEST_BASE + K_WEATHER_COUNT)?;
    if count == 0 || count > 512 {
        return Err(format!("implausible weather type count {count}"));
    }
    let table = read_u64(g, GUEST_BASE + K_WEATHER_TYPES)?;
    if table == 0 {
        return Err("weather type table is null".to_string());
    }
    let mut raw = vec![0u8; count as usize * WEATHER_STRIDE as usize];
    g.mem
        .read_at(table, &mut raw)
        .map_err(|e| format!("weather table: {e}"))?;
    Ok(raw
        .chunks_exact(WEATHER_STRIDE as usize)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect())
}

fn weather_name(hash: u32) -> &'static str {
    for name in WEATHER_NAMES {
        if joaat(name) as u32 == hash {
            return name;
        }
    }
    ""
}

fn current_hour_minute(g: &Game) -> Result<(i32, i32), String> {
    let mut b = [0u8; 8];
    g.mem
        .read_at(GUEST_BASE + K_GAME_CLOCK + 0x10, &mut b)
        .map_err(|e| format!("clock read: {e}"))?;
    let hour = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let minute = i32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    Ok((hour, minute))
}

fn normalize_deg(mut d: f32) -> f32 {
    while d < 0.0 {
        d += 360.0;
    }
    while d >= 360.0 {
        d -= 360.0;
    }
    d
}

// ------------------------------------------------------------------ pools --

/// One `CPool<T>` with the occupied flags and the whole entry array already read.
struct Pool {
    base: u64,
    stride: usize,
    cap: usize,
    mask: u32,
    flags: Vec<u32>,
    data: Vec<u8>,
}

impl Pool {
    /// ((~slot_flags[i] & active_mask) == 0)
    fn occupied(&self, slot: usize) -> bool {
        (!self.flags[slot] & self.mask) == 0
    }

    fn entity(&self, slot: usize) -> u64 {
        self.base + (slot * self.stride) as u64
    }

    fn occupied_count(&self) -> usize {
        (0..self.cap).filter(|&i| self.occupied(i)).count()
    }

    /// World position of a slot (local cell x 32 + sector), sanity-checked like game::read_pos.
    fn pos(&self, slot: usize) -> Option<(f32, f32, f32)> {
        let off = slot * self.stride + ENT_POS as usize;
        let b = self.data.get(off..off + 16)?;
        let lx = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let ly = f32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        let z = f32::from_le_bytes([b[8], b[9], b[10], b[11]]);
        let sx = i16::from_le_bytes([b[12], b[13]]) as f32;
        let sy = i16::from_le_bytes([b[14], b[15]]) as f32;
        let x = lx + 32.0 * sx;
        let y = ly + 32.0 * sy;
        if !x.is_finite()
            || !y.is_finite()
            || !z.is_finite()
            || x.abs() > 20000.0
            || y.abs() > 20000.0
        {
            return None;
        }
        if !(-1000.0..=10000.0).contains(&z) {
            return None;
        }
        Some((x, y, z))
    }
}

fn load_pool(g: &Game, global_rva: u64, what: &str) -> Result<Pool, String> {
    let pool = read_u64(g, GUEST_BASE + global_rva)?;
    if pool == 0 {
        return Err(format!("{what} pool pointer is null (world not loaded)"));
    }
    let mut h = [0u8; 0x30];
    g.mem
        .read_at(pool, &mut h)
        .map_err(|e| format!("{what} pool header: {e}"))?;
    let base = u64::from_le_bytes(h[0..8].try_into().unwrap());
    let s0 = POOL_STRIDE as usize;
    let c0 = POOL_CAPACITY as usize;
    let f0 = POOL_SLOT_FLAGS as usize;
    let m0 = POOL_ACTIVE_MASK as usize;
    let stride = u32::from_le_bytes(h[s0..s0 + 4].try_into().unwrap());
    let cap = u32::from_le_bytes(h[c0..c0 + 4].try_into().unwrap());
    let flags_ptr = u64::from_le_bytes(h[f0..f0 + 8].try_into().unwrap());
    let mask = u32::from_le_bytes(h[m0..m0 + 4].try_into().unwrap());
    if base == 0 || flags_ptr == 0 || mask == 0 {
        return Err(format!("{what} pool is not initialised"));
    }
    if stride == 0 || stride > 0x1000 || cap == 0 || cap > 20000 {
        return Err(format!(
            "{what} pool header implausible (stride {stride}, cap {cap})"
        ));
    }
    let total = stride as u64 * cap as u64;
    if total > MAX_POOL_BYTES {
        return Err(format!("{what} pool too large ({total} bytes)"));
    }
    let mut fraw = vec![0u8; cap as usize * 4];
    g.mem
        .read_at(flags_ptr, &mut fraw)
        .map_err(|e| format!("{what} slot flags: {e}"))?;
    let mut data = vec![0u8; total as usize];
    g.mem
        .read_at(base, &mut data)
        .map_err(|e| format!("{what} pool entries: {e}"))?;
    let flags = fraw
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    Ok(Pool {
        base,
        stride: stride as usize,
        cap: cap as usize,
        mask,
        flags,
        data,
    })
}

fn player_pos(g: &Game) -> Result<(f32, f32, f32), String> {
    let ped = g.ped_ptr().map_err(|e| format!("player ped: {e}"))?;
    if ped == 0 {
        return Err("player ped is null (player not spawned)".to_string());
    }
    let p = g
        .read_pos(ped)
        .map_err(|e| format!("player position: {e}"))?;
    Ok((p.x, p.y, p.z))
}

fn nearby_counts(pool: &Pool, origin: (f32, f32, f32), skip: u64) -> [u32; 3] {
    let mut counts = [0u32; 3];
    for slot in 0..pool.cap {
        if !pool.occupied(slot) || pool.entity(slot) == skip {
            continue;
        }
        let Some((x, y, z)) = pool.pos(slot) else {
            continue;
        };
        let dx = x - origin.0;
        let dy = y - origin.1;
        let dz = z - origin.2;
        let d2 = dx * dx + dy * dy + dz * dz;
        for (i, ring) in RINGS.iter().enumerate() {
            if d2 <= *ring * *ring {
                counts[i] += 1;
            }
        }
    }
    counts
}

// --------------------------------------------------------------- features --

/// Compact two-line diagnostic: health/armour/wanted/speed/heading/position/in-vehicle
/// plus the game clock and current weather hash.
fn status(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(
        c,
        &[
            (GET_ENTITY_HEALTH, &[]),
            (GET_ENTITY_MAX_HEALTH, &[]),
            (GET_PLAYER_WANTED_LEVEL, &[]),
            (GET_ENTITY_SPEED, &[]),
            (GET_ENTITY_HEADING, &[]),
            (IS_PED_IN_ANY_VEHICLE, &[0, 0, 0]),
            (GET_PED_ARMOUR_SLOT, &[0]),
            (GET_PED_ARMOUR_SLOT, &[1]),
            (GET_PED_ARMOUR_SLOT, &[2]),
            (GET_PED_ARMOUR_SLOT, &[3]),
            (GET_PED_ARMOUR_SLOT, &[4]),
            (GET_PED_ARMOUR_SLOT, &[5]),
        ],
    )?;
    let hp = as_i32(rets[0]);
    let max_hp = as_i32(rets[1]);
    let wanted = as_i32(rets[2]);
    let speed = as_f32(rets[3]);
    let heading = normalize_deg(as_f32(rets[4]).to_degrees());
    let in_veh = as_i32(rets[5]) != 0;
    let mut armour = String::from("none");
    for slot in 0..6 {
        let v = as_f32(rets[6 + slot]);
        if v.is_finite() && v > 0.0 {
            armour = format!("{v:.0}");
            break;
        }
    }
    let (x, y, z) = player_pos(&c.game().ok_or("game not attached")?)?;
    let g = c.game().ok_or("game not attached")?;
    let (hour, minute) = current_hour_minute(&g)?;
    let types = weather_types(&g)?;
    let widx = read_u32(&g, GUEST_BASE + K_WEATHER_CURRENT)? as usize;
    let wx = types.get(widx).copied().unwrap_or(0);
    let line1 =
        format!("hp {hp}/{max_hp} arm {armour} want {wanted} spd {speed:.1} hdg {heading:.0}");
    let line2 = format!(
        "x {x:.2} y {y:.2} z {z:.2} inv {} {hour:02}:{minute:02} wx {wx:08X}",
        if in_veh { 1 } else { 0 }
    );
    Ok(format!("{line1}\n{line2}"))
}

fn position(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c
        .pos()
        .ok_or("player position not readable (player not spawned?)")?;
    Ok(format!("x {x:.2} y {y:.2} z {z:.2}"))
}

fn heading(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(c, &[(GET_ENTITY_HEADING, &[])])?;
    let rad = as_f32(rets[0]);
    Ok(format!(
        "heading {:.1} deg ({rad:.3} rad)",
        normalize_deg(rad.to_degrees())
    ))
}

fn health(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(
        c,
        &[
            (GET_ENTITY_HEALTH, &[]),
            (GET_ENTITY_MAX_HEALTH, &[]),
            (GET_PED_ARMOUR_SLOT, &[0]),
            (GET_PED_ARMOUR_SLOT, &[1]),
            (GET_PED_ARMOUR_SLOT, &[2]),
            (GET_PED_ARMOUR_SLOT, &[3]),
            (GET_PED_ARMOUR_SLOT, &[4]),
            (GET_PED_ARMOUR_SLOT, &[5]),
        ],
    )?;
    let hp = as_i32(rets[0]);
    let max_hp = as_i32(rets[1]);
    let mut armour = String::from("none");
    for slot in 0..6 {
        let v = as_f32(rets[2 + slot]);
        if v.is_finite() && v > 0.0 {
            armour = format!("{v:.0} (slot {slot})");
            break;
        }
    }
    Ok(format!("health {hp}/{max_hp}, armour {armour}"))
}

fn wanted(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(
        c,
        &[(GET_PLAYER_WANTED_LEVEL, &[]), (GET_WANTED_SCORE, &[])],
    )?;
    Ok(format!(
        "wanted level {}, score {}",
        as_i32(rets[0]),
        as_i32(rets[1])
    ))
}

fn speed(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(
        c,
        &[(GET_ENTITY_SPEED, &[]), (IS_PED_IN_ANY_VEHICLE, &[0, 0, 0])],
    )?;
    let mps = as_f32(rets[0]);
    let in_veh = as_i32(rets[1]) != 0;
    Ok(format!(
        "speed {mps:.2} m/s ({:.1} km/h), in vehicle {}",
        mps * 3.6,
        if in_veh { "yes" } else { "no" }
    ))
}

fn model(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(c, &[(GET_ENTITY_MODEL, &[])])?;
    let key = rets[0];
    let name = match key {
        MODEL_LUCIA => " (Lucia)",
        MODEL_JASON => " (Jason)",
        MODEL_MANDY => " (Mandy)",
        _ => "",
    };
    Ok(format!("model key 0x{key:016X}{name}"))
}

fn clock(c: &Ctx) -> Result<String, String> {
    let rets = c.native_batch(&[
        (GET_CLOCK_HOURS, Vec::new()),
        (GET_CLOCK_MINUTES, Vec::new()),
        (GET_CLOCK_SECONDS, Vec::new()),
        (GET_CLOCK_DAY_OF_WEEK, Vec::new()),
        (GET_CLOCK_DAY_OF_MONTH, Vec::new()),
        (GET_CLOCK_MONTH, Vec::new()),
        (GET_CLOCK_YEAR, Vec::new()),
    ])?;
    Ok(format!(
        "{:02}:{:02}:{:02} dow {} day {} month {} year {}",
        as_i32(rets[0]),
        as_i32(rets[1]),
        as_i32(rets[2]),
        as_i32(rets[3]),
        as_i32(rets[4]),
        as_i32(rets[5]),
        as_i32(rets[6])
    ))
}

fn weather(c: &Ctx) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let types = weather_types(&g)?;
    let idx = read_u32(&g, GUEST_BASE + K_WEATHER_CURRENT)? as usize;
    let Some(&hash) = types.get(idx) else {
        return Err(format!(
            "weather index {idx} out of range (count {})",
            types.len()
        ));
    };
    let name = weather_name(hash);
    let suffix = if name.is_empty() {
        String::new()
    } else {
        format!(" ({name})")
    };
    Ok(format!(
        "weather {idx}/{} hash 0x{hash:08X}{suffix}",
        types.len()
    ))
}

fn time_scale(c: &Ctx) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let ts = read_f32(&g, GUEST_BASE + K_TIME_SCALE)?;
    Ok(format!("time scale {ts:.3}x"))
}

fn density(c: &Ctx) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let mut parts = Vec::with_capacity(K_DENSITY.len());
    for rva in K_DENSITY {
        parts.push(format!("{:.2}", read_f32(&g, GUEST_BASE + rva)?));
    }
    Ok(format!("density multipliers {}", parts.join(" ")))
}

fn game_state(c: &Ctx) -> Result<String, String> {
    let r = player_ref(c)?;
    let rets = c.native_batch(&[
        (IS_ENTITY_DEAD, ent_args(r, &[])),
        (GET_PED_LIFE_STATE, ent_args(r, &[])),
        (IS_CLOCK_PAUSED, Vec::new()),
        (IS_PED_IN_ANY_VEHICLE, ent_args(r, &[0, 0, 0])),
    ])?;
    let g = c.game().ok_or("game not attached")?;
    let flags = read_u32(&g, GUEST_BASE + K_GAME_STATE_FLAGS)?;
    Ok(format!(
        "dead {} life {} clockPaused {} inVeh {} flags 0x{flags:08X}",
        as_i32(rets[0]),
        as_i32(rets[1]),
        as_i32(rets[2]),
        as_i32(rets[3])
    ))
}

fn nearby(c: &Ctx, pool_global: u64, what: &str) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let origin = player_pos(&g)?;
    let ped = g.ped_ptr().map_err(|e| format!("player ped: {e}"))?;
    let pool = load_pool(&g, pool_global, what)?;
    let c3 = nearby_counts(&pool, origin, ped);
    Ok(format!(
        "{what} within 30/100/300 m: {}/{}/{}",
        c3[0], c3[1], c3[2]
    ))
}

fn nearby_vehicles(c: &Ctx) -> Result<String, String> {
    nearby(c, K_VEHICLE_POOL, "vehicles")
}

fn nearby_peds(c: &Ctx) -> Result<String, String> {
    nearby(c, K_PED_POOL, "peds")
}

fn pools(c: &Ctx) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let veh = load_pool(&g, K_VEHICLE_POOL, "vehicle")?;
    let ped = load_pool(&g, K_PED_POOL, "ped")?;
    Ok(format!(
        "vehicles {}/{} occupied, peds {}/{}",
        veh.occupied_count(),
        veh.cap,
        ped.occupied_count(),
        ped.cap
    ))
}

fn nearest_vehicle(c: &Ctx) -> Result<String, String> {
    let g = c.game().ok_or("game not attached")?;
    let origin = player_pos(&g)?;
    let pool = load_pool(&g, K_VEHICLE_POOL, "vehicle")?;
    let mut best: Option<(f32, usize)> = None;
    for slot in 0..pool.cap {
        if !pool.occupied(slot) {
            continue;
        }
        let Some((x, y, z)) = pool.pos(slot) else {
            continue;
        };
        let dx = x - origin.0;
        let dy = y - origin.1;
        let dz = z - origin.2;
        let d2 = dx * dx + dy * dy + dz * dz;
        if best.map_or(true, |b| d2 < b.0) {
            best = Some((d2, slot));
        }
    }
    let Some((d2, slot)) = best else {
        return Err("no occupied vehicle slots in the pool".to_string());
    };
    let ent = pool.entity(slot);
    let arch = read_u64(&g, ent + ENT_ARCHETYPE)?;
    if arch == 0 {
        return Err(format!("nearest vehicle at {ent:#X} has a null archetype"));
    }
    let key = read_u64(&g, arch + ARCH_MODEL_KEY)?;
    Ok(format!(
        "nearest vehicle {:.1} m, model key 0x{key:016X}",
        d2.sqrt()
    ))
}

fn set_clock_noon(c: &Ctx) -> Result<String, String> {
    c.ok(SET_CLOCK_TIME, &[12, 0, 0, 0])?;
    let g = c.game().ok_or("game not attached")?;
    let (hour, minute) = current_hour_minute(&g)?;
    Ok(format!(
        "clock set to 12:00 (game reports {hour:02}:{minute:02})"
    ))
}

fn refill_health(c: &Ctx) -> Result<String, String> {
    let rets = batch_entity(c, &[(GET_ENTITY_MAX_HEALTH, &[])])?;
    let max = as_i32(rets[0]);
    let max = if max > 0 && max <= 100000 {
        max as u64
    } else {
        200
    };
    // (Entity, int health, Entity entityKilledBy = 2 slots, BOOL, BOOL)
    c.native_entity(SET_ENTITY_HEALTH, &[max, 0, 0, 0, 0])?;
    Ok(format!("health set to max ({max})"))
}

fn invincible(c: &Ctx, on: bool) -> Result<String, String> {
    c.native_entity(SET_ENTITY_INVINCIBLE, &[if on { 1 } else { 0 }])?;
    Ok(if on {
        "player invincible ON".to_string()
    } else {
        "player invincible OFF".to_string()
    })
}

// ------------------------------------------------------------------ items --

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Status: player and world summary", status),
        Item::new("Info: position x y z", position),
        Item::new("Info: heading in degrees", heading),
        Item::new("Info: health and armour", health),
        Item::new("Info: wanted level and score", wanted),
        Item::new("Info: speed and in-vehicle flag", speed),
        Item::new("Info: player model key", model),
        Item::new("Info: clock time and date", clock),
        Item::new("Info: current weather hash", weather),
        Item::new("Info: time scale multiplier", time_scale),
        Item::new("Info: density multipliers", density),
        Item::new("Info: game state and life flags", game_state),
        Item::new("Info: nearby vehicles 30/100/300 m", nearby_vehicles),
        Item::new("Info: nearby peds 30/100/300 m", nearby_peds),
        Item::new("Info: entity pools occupied", pools),
        Item::new("Info: nearest vehicle distance", nearest_vehicle),
        Item::new("Safe: set clock to 12:00", set_clock_noon),
        Item::new("Safe: refill player health", refill_health),
        Item::new("Safe: player invincible ON", |c| invincible(c, true)),
        Item::new("Safe: player invincible OFF", |c| invincible(c, false)),
    ]
}
