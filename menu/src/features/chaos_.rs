//! FUN / CHAOS: explosions, launches and clearing the area around the player.
//!
//! Every native hash below was looked up in research/gta6-menu-base/NATIVES.md and then
//! grep-verified in research/gta6-menu-base/src/NativeTable.h (PPSA38500 01.002.001) and in this
//! crate's generated src/natives_table.rs, so no hash here is invented.
//!
//! ABI, verified live by the other feature modules:
//!   - a Ped/Vehicle/Entity argument is a 128-bit script entity ref, i.e. TWO u64 slots; the
//!     player ref comes from Ctx::ped_ref, other refs from natives such as GET_CLOSEST_VEHICLE;
//!   - a Vector3 argument is TWO slots: {x_bits | (y_bits << 32)}, then {z_bits, 0};
//!   - floats are passed as their f32 bits, bools as 0/1.
//!
//! The vehicle and ped pools are read straight out of game memory (read-only) so the menu can
//! act on entities it holds no script ref for. Layout, checked against the running Kyty image:
//!   - RVA 0xD827180 points at the CVehicle pool (PS5 VA 0x0DC27180 minus 0x400000);
//!   - RVA 0xE799500 is the entity pool registry: +0x10 CVehicle pool, +0x18 CPed pool;
//!   - pool struct: entries +0x00, stride +0x08, capacity +0x0C, slot flags +0x20,
//!     active mask +0x28; a slot is occupied when (~flags[i] & mask) == 0;
//!   - entity: kind byte +0x30 (2 = CVehicle, 3 = CPed), local xyz +0x70, cell x/y i16 at
//!     +0x7C/+0x7E, world = local + 32 * cell.
//! Live readings: vehicle pool stride 0x100 capacity 700 (every occupied slot kind 2), ped pool
//! stride 0x100 capacity 600 (every occupied slot kind 3).

use crate::call::GUEST_BASE;
use crate::engine::{Ctx, Item};

// ---------------------------------------------------------------------------
// Natives (grep-verified hashes)
// ---------------------------------------------------------------------------

/// ADD_EXPLOSION(Vector3 coords, int explosionType, float damageScale, BOOL isAudible,
/// BOOL isInvisible, float cameraShake) - fire namespace.
const ADD_EXPLOSION: u64 = 0x6256DACF8290A709;
/// CLEAR_AREA(Vector3 coords, float radius, int flag) - misc namespace.
const CLEAR_AREA: u64 = 0x15882A4EC477D569;
/// SET_ENTITY_VELOCITY(Entity entity, Vector3 coords) - entity namespace.
const SET_ENTITY_VELOCITY: u64 = 0x91692E90E3664484;
/// GET_CLOSEST_VEHICLE(Vector3 coords, float radius, Hash modelHash, int flags) -> Vehicle.
const GET_CLOSEST_VEHICLE: u64 = 0xC9BAE7E4AD0BA2FC;

// Explosion type ids follow the GTA V / series ordering. The reference menu base only exercises
// 7 (car blast) and 1 (used for peds) in its own ExplodeAll, so those are the two with evidence
// for this build; the exact numbering of the rest is untested here.
const EXPLOSION_PED: u64 = 1;
const EXPLOSION_VEHICLE: u64 = 7;

// ---------------------------------------------------------------------------
// Game globals and pool layout (RVA from crate::call::GUEST_BASE)
// ---------------------------------------------------------------------------

/// Pool pointer global for CVehicle (PS5 VA 0x0DC27180).
const K_VEHICLE_POOL: u64 = 0x0D82_7180;
/// Entity pool registry (PS5 VA 0x0EB99500): +0x10 vehicles, +0x18 peds.
const K_ENTITY_POOLS: u64 = 0x0E79_9500;
const ENTITY_POOLS_VEHICLES: u64 = 8 * 2;
const ENTITY_POOLS_PEDS: u64 = 8 * 3;

const POOL_ENTRIES: u64 = 0x00;
const POOL_STRIDE: u64 = 0x08;
const POOL_CAPACITY: u64 = 0x0C;
const POOL_FLAGS: u64 = 0x20;
const POOL_ACTIVE_MASK: u64 = 0x28;

const ENT_KIND: u64 = 0x30;
const ENT_FORWARD: u64 = 0x50;
const ENT_POS: u64 = 0x70;

const KIND_VEHICLE: u8 = 2;
const KIND_PED: u8 = 3;

/// The live pool's active mask is 0x1FFFF (17 "free" bits per slot); reject anything wilder.
const MAX_ACTIVE_MASK: u32 = 0x1_FFFF;

// ---------------------------------------------------------------------------
// Tuning
// ---------------------------------------------------------------------------

const NEAR_RADIUS: f32 = 60.0;
const BLAST_VEHICLES: usize = 12;
const BLAST_PEDS: usize = 16;
const LAUNCH_VEHICLES: usize = 3;
const CLEAR_RADIUS_WIDE: f32 = 150.0;
const CLEAR_RADIUS_SMALL: f32 = 25.0;
const LAUNCH_UP_SPEED: f32 = 24.0;
const LAUNCH_FORWARD_SPEED: f32 = 30.0;
const LAUNCH_FORWARD_LIFT: f32 = 12.0;
const VEHICLE_LAUNCH_SPEED: f32 = 20.0;
const EXPLODE_AHEAD_DISTANCE: f32 = 10.0;

// ---------------------------------------------------------------------------
// Menu
// ---------------------------------------------------------------------------

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Explode at player position", explode_here),
        Item::new("Explode 10 m ahead of player", explode_ahead),
        Item::new("Explode all nearby vehicles (max 12)", explode_vehicles),
        Item::new("Kill nearby peds with explosions (max 16)", kill_peds),
        Item::new("Launch player straight up", launch_player_up),
        Item::new("Launch player forward", launch_player_forward),
        Item::new("Launch nearby vehicles (max 3)", launch_vehicles),
        Item::new("Clear area: 150 m around player", clear_wide),
        Item::new("Clear area: 25 m around player", clear_small),
        Item::new("Show nearby vehicle count (read)", show_vehicles),
        Item::new("Show nearby ped count (read)", show_peds),
    ]
}

// ---------------------------------------------------------------------------
// Native argument helpers
// ---------------------------------------------------------------------------

fn fbits(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Vector3 native argument: slot 0 = {x, y}, slot 1 = {z, 0}.
fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [fbits(x) | (fbits(y) << 32), fbits(z)]
}

/// ADD_EXPLOSION arguments: Vector3 (2 slots), type, damage scale, audible, invisible, shake.
fn explosion_args(x: f32, y: f32, z: f32, kind: u64) -> Vec<u64> {
    let v = vec3(x, y, z);
    vec![v[0], v[1], kind, fbits(1.0), 1, 0, fbits(0.4)]
}

fn distance2(ax: f32, ay: f32, az: f32, bx: f32, by: f32, bz: f32) -> f32 {
    let (dx, dy, dz) = (ax - bx, ay - by, az - bz);
    dx * dx + dy * dy + dz * dz
}

// ---------------------------------------------------------------------------
// Entity pools (read-only memory)
// ---------------------------------------------------------------------------

struct Pool {
    entries: u64,
    stride: u32,
    capacity: u32,
    flags: u64,
    active_mask: u32,
}

fn read_pool(c: &Ctx, pool_ptr: u64) -> Option<Pool> {
    if pool_ptr == 0 {
        return None;
    }
    let entries = c.read_u64(pool_ptr + POOL_ENTRIES)?;
    let stride = c.read_u32(pool_ptr + POOL_STRIDE)?;
    let capacity = c.read_u32(pool_ptr + POOL_CAPACITY)?;
    let flags = c.read_u64(pool_ptr + POOL_FLAGS)?;
    let active_mask = c.read_u32(pool_ptr + POOL_ACTIVE_MASK)?;
    if entries == 0 || flags == 0 || active_mask == 0 || active_mask > MAX_ACTIVE_MASK {
        return None;
    }
    if !(0x40..=0x1000).contains(&stride) || !(16..=20_000).contains(&capacity) {
        return None;
    }
    // The slot flag array has to be readable too, otherwise the occupancy test is meaningless.
    c.read_u32(flags)?;
    Some(Pool {
        entries,
        stride,
        capacity,
        flags,
        active_mask,
    })
}

fn vehicle_pool(c: &Ctx) -> Result<Pool, String> {
    let direct = c.read_u64(GUEST_BASE + K_VEHICLE_POOL).unwrap_or(0);
    if let Some(pool) = read_pool(c, direct) {
        return Ok(pool);
    }
    let registry = c
        .read_u64(GUEST_BASE + K_ENTITY_POOLS + ENTITY_POOLS_VEHICLES)
        .unwrap_or(0);
    read_pool(c, registry)
        .ok_or_else(|| "vehicle pool not found (is the world loaded?)".to_string())
}

fn ped_pool(c: &Ctx) -> Result<Pool, String> {
    let registry = c
        .read_u64(GUEST_BASE + K_ENTITY_POOLS + ENTITY_POOLS_PEDS)
        .unwrap_or(0);
    read_pool(c, registry).ok_or_else(|| "ped pool not found (is the world loaded?)".to_string())
}

fn slot_occupied(c: &Ctx, pool: &Pool, index: u32) -> Option<bool> {
    let flags = c.read_u32(pool.flags + 4 * index as u64)?;
    Some((!flags & pool.active_mask) == 0)
}

fn entity_at(pool: &Pool, index: u32) -> u64 {
    pool.entries + pool.stride as u64 * index as u64
}

fn entity_kind(c: &Ctx, ent: u64) -> Option<u8> {
    Some((c.read_u32(ent + ENT_KIND)? & 0xFF) as u8)
}

/// World position of a pool entity: local xyz at +0x70 plus 32 m per sector unit at +0x7C.
fn entity_world_pos(c: &Ctx, ent: u64) -> Option<(f32, f32, f32)> {
    let xy = c.read_u64(ent + ENT_POS)?;
    let zc = c.read_u64(ent + ENT_POS + 8)?;
    let lx = f32::from_bits(xy as u32);
    let ly = f32::from_bits((xy >> 32) as u32);
    let lz = f32::from_bits(zc as u32);
    let cells = (zc >> 32) as u32;
    let sx = cells as u16 as i16;
    let sy = (cells >> 16) as u16 as i16;
    let x = lx + 32.0 * sx as f32;
    let y = ly + 32.0 * sy as f32;
    if !x.is_finite() || !y.is_finite() || !lz.is_finite() {
        return None;
    }
    if x.abs() > 20_000.0 || y.abs() > 20_000.0 || !(-1000.0..=10_000.0).contains(&lz) {
        return None;
    }
    Some((x, y, lz))
}

struct Target {
    distance: f32,
    x: f32,
    y: f32,
    z: f32,
}

/// Nearest occupied slots of the given kind around origin, sorted by distance.
fn scan_nearby(
    c: &Ctx,
    pool: &Pool,
    kind: u8,
    origin: (f32, f32, f32),
    radius: f32,
    skip: &[u64],
    limit: usize,
) -> Vec<Target> {
    let mut found: Vec<Target> = Vec::new();
    for index in 0..pool.capacity {
        let is_occupied = match slot_occupied(c, pool, index) {
            Some(v) => v,
            None => break,
        };
        if !is_occupied {
            continue;
        }
        let addr = entity_at(pool, index);
        if skip.contains(&addr) {
            continue;
        }
        if entity_kind(c, addr) != Some(kind) {
            continue;
        }
        let (x, y, z) = match entity_world_pos(c, addr) {
            Some(p) => p,
            None => continue,
        };
        let d2 = distance2(x, y, z, origin.0, origin.1, origin.2);
        if d2 > radius * radius {
            continue;
        }
        found.push(Target {
            distance: d2.sqrt(),
            x,
            y,
            z,
        });
    }
    found.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    found.truncate(limit);
    found
}

fn player_forward(c: &Ctx) -> Option<(f32, f32, f32)> {
    let ped = c.ped();
    if ped == 0 {
        return None;
    }
    let fx = c.read_f32(ped + ENT_FORWARD)?;
    let fy = c.read_f32(ped + ENT_FORWARD + 4)?;
    let fz = c.read_f32(ped + ENT_FORWARD + 8)?;
    let len = (fx * fx + fy * fy + fz * fz).sqrt();
    if !len.is_finite() || len < 0.0001 {
        return None;
    }
    Some((fx / len, fy / len, fz / len))
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn explode_at(c: &Ctx, x: f32, y: f32, z: f32, kind: u64) -> Result<(), String> {
    c.native(ADD_EXPLOSION, &explosion_args(x, y, z, kind))?;
    Ok(())
}

fn explode_here(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    explode_at(c, x, y, z, EXPLOSION_PED)?;
    Ok(format!(
        "explosion at player position ({x:.0}, {y:.0}, {z:.0})"
    ))
}

fn explode_ahead(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    let forward = player_forward(c).ok_or("player forward vector unavailable")?;
    let tx = x + forward.0 * EXPLODE_AHEAD_DISTANCE;
    let ty = y + forward.1 * EXPLODE_AHEAD_DISTANCE;
    explode_at(c, tx, ty, z, EXPLOSION_VEHICLE)?;
    Ok(format!(
        "car-type explosion {EXPLODE_AHEAD_DISTANCE:.0} m ahead at ({tx:.0}, {ty:.0})"
    ))
}

fn explode_vehicles(c: &Ctx) -> Result<String, String> {
    let (px, py, pz) = c.pos().ok_or("player position unavailable")?;
    let pool = vehicle_pool(c)?;
    let skip = [c.veh()];
    let targets = scan_nearby(
        c,
        &pool,
        KIND_VEHICLE,
        (px, py, pz),
        NEAR_RADIUS,
        &skip,
        BLAST_VEHICLES,
    );
    if targets.is_empty() {
        return Err(format!("no vehicles within {NEAR_RADIUS:.0} m"));
    }
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::with_capacity(targets.len());
    for t in &targets {
        calls.push((
            ADD_EXPLOSION,
            explosion_args(t.x, t.y, t.z, EXPLOSION_VEHICLE),
        ));
    }
    c.native_batch(&calls)?;
    Ok(format!(
        "exploded {} nearby vehicles (within {NEAR_RADIUS:.0} m)",
        targets.len()
    ))
}

fn kill_peds(c: &Ctx) -> Result<String, String> {
    let (px, py, pz) = c.pos().ok_or("player position unavailable")?;
    let pool = ped_pool(c)?;
    let skip = [c.ped()];
    let targets = scan_nearby(
        c,
        &pool,
        KIND_PED,
        (px, py, pz),
        NEAR_RADIUS,
        &skip,
        BLAST_PEDS,
    );
    if targets.is_empty() {
        return Err(format!("no peds within {NEAR_RADIUS:.0} m"));
    }
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::with_capacity(targets.len());
    for t in &targets {
        calls.push((ADD_EXPLOSION, explosion_args(t.x, t.y, t.z, EXPLOSION_PED)));
    }
    c.native_batch(&calls)?;
    Ok(format!(
        "exploded {} nearby peds (within {NEAR_RADIUS:.0} m)",
        targets.len()
    ))
}

fn launch_player_up(c: &Ctx) -> Result<String, String> {
    let reference = c.ped_ref()?;
    if reference[0] == 0 && reference[1] == 0 {
        return Err("player ped ref is empty (game still loading?)".to_string());
    }
    let v = vec3(0.0, 0.0, LAUNCH_UP_SPEED);
    c.native(
        SET_ENTITY_VELOCITY,
        &[reference[0], reference[1], v[0], v[1]],
    )?;
    Ok(format!(
        "player launched upward at {LAUNCH_UP_SPEED:.0} m/s"
    ))
}

fn launch_player_forward(c: &Ctx) -> Result<String, String> {
    let reference = c.ped_ref()?;
    if reference[0] == 0 && reference[1] == 0 {
        return Err("player ped ref is empty (game still loading?)".to_string());
    }
    let forward = player_forward(c).ok_or("player forward vector unavailable")?;
    let v = vec3(
        forward.0 * LAUNCH_FORWARD_SPEED,
        forward.1 * LAUNCH_FORWARD_SPEED,
        LAUNCH_FORWARD_LIFT,
    );
    c.native(
        SET_ENTITY_VELOCITY,
        &[reference[0], reference[1], v[0], v[1]],
    )?;
    Ok(format!(
        "player launched forward at {LAUNCH_FORWARD_SPEED:.0} m/s (+{LAUNCH_FORWARD_LIFT:.0} m/s up)"
    ))
}

/// The pool gives a raw CVehicle pointer, which is not a native entity argument, so each nearby
/// vehicle's 128-bit script ref is looked up with GET_CLOSEST_VEHICLE at that vehicle's own
/// position (radius 2 m, any model). The resolved refs are then launched in one batched stop.
fn launch_vehicles(c: &Ctx) -> Result<String, String> {
    let (px, py, pz) = c.pos().ok_or("player position unavailable")?;
    let pool = vehicle_pool(c)?;
    let skip = [c.veh()];
    let targets = scan_nearby(
        c,
        &pool,
        KIND_VEHICLE,
        (px, py, pz),
        NEAR_RADIUS,
        &skip,
        LAUNCH_VEHICLES,
    );
    if targets.is_empty() {
        return Err(format!("no vehicles within {NEAR_RADIUS:.0} m"));
    }
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::with_capacity(targets.len());
    let mut unresolved = 0usize;
    let mut last_error: Option<String> = None;
    for t in &targets {
        let p = vec3(t.x, t.y, t.z);
        let args = [p[0], p[1], fbits(2.0), 0, 0];
        let reference = match c.native_ret2(GET_CLOSEST_VEHICLE, &args) {
            Ok(r) => r,
            Err(e) => {
                last_error = Some(e);
                unresolved += 1;
                continue;
            }
        };
        if reference[0] == 0 && reference[1] == 0 {
            unresolved += 1;
            continue;
        }
        let v = vec3(0.0, 0.0, VEHICLE_LAUNCH_SPEED);
        calls.push((
            SET_ENTITY_VELOCITY,
            vec![reference[0], reference[1], v[0], v[1]],
        ));
    }
    if calls.is_empty() {
        let detail =
            last_error.unwrap_or_else(|| "GET_CLOSEST_VEHICLE returned no ref".to_string());
        return Err(format!(
            "could not resolve any vehicle refs ({detail}); the pool saw {} nearby vehicles",
            targets.len()
        ));
    }
    c.native_batch(&calls)?;
    Ok(format!(
        "launched {} nearby vehicles upward at {VEHICLE_LAUNCH_SPEED:.0} m/s ({unresolved} refs unresolved)",
        calls.len()
    ))
}

fn clear_area(c: &Ctx, radius: f32) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    let p = vec3(x, y, z);
    c.native(CLEAR_AREA, &[p[0], p[1], fbits(radius), 0])?;
    Ok(format!(
        "cleared entities within {radius:.0} m of the player"
    ))
}

fn clear_wide(c: &Ctx) -> Result<String, String> {
    clear_area(c, CLEAR_RADIUS_WIDE)
}

fn clear_small(c: &Ctx) -> Result<String, String> {
    clear_area(c, CLEAR_RADIUS_SMALL)
}

// ---------------------------------------------------------------------------
// Read-only diagnostics
// ---------------------------------------------------------------------------

fn show_vehicles(c: &Ctx) -> Result<String, String> {
    let (px, py, pz) = c.pos().ok_or("player position unavailable")?;
    let pool = vehicle_pool(c)?;
    let mut live = 0usize;
    let mut nearby = 0usize;
    let mut closest = f32::MAX;
    for index in 0..pool.capacity {
        let is_occupied = match slot_occupied(c, &pool, index) {
            Some(v) => v,
            None => break,
        };
        if !is_occupied {
            continue;
        }
        let addr = entity_at(&pool, index);
        if entity_kind(c, addr) != Some(KIND_VEHICLE) {
            continue;
        }
        live += 1;
        if let Some((x, y, z)) = entity_world_pos(c, addr) {
            let d = distance2(x, y, z, px, py, pz).sqrt();
            if d <= NEAR_RADIUS {
                nearby += 1;
            }
            if d < closest {
                closest = d;
            }
        }
    }
    let closest = if closest.is_finite() {
        format!("{closest:.1} m")
    } else {
        "none".to_string()
    };
    Ok(format!(
        "vehicle pool: stride {:#x}, capacity {}, {} live, {} within {:.0} m, closest {closest}",
        pool.stride, pool.capacity, live, nearby, NEAR_RADIUS
    ))
}

fn show_peds(c: &Ctx) -> Result<String, String> {
    let (px, py, pz) = c.pos().ok_or("player position unavailable")?;
    let pool = ped_pool(c)?;
    let mut live = 0usize;
    let mut nearby = 0usize;
    let mut closest = f32::MAX;
    for index in 0..pool.capacity {
        let is_occupied = match slot_occupied(c, &pool, index) {
            Some(v) => v,
            None => break,
        };
        if !is_occupied {
            continue;
        }
        let addr = entity_at(&pool, index);
        if entity_kind(c, addr) != Some(KIND_PED) {
            continue;
        }
        live += 1;
        if let Some((x, y, z)) = entity_world_pos(c, addr) {
            let d = distance2(x, y, z, px, py, pz).sqrt();
            if d <= NEAR_RADIUS {
                nearby += 1;
            }
            if d < closest {
                closest = d;
            }
        }
    }
    let closest = if closest.is_finite() {
        format!("{closest:.1} m")
    } else {
        "none".to_string()
    };
    Ok(format!(
        "ped pool: stride {:#x}, capacity {}, {} live, {} within {:.0} m, closest {closest}",
        pool.stride, pool.capacity, live, nearby, NEAR_RADIUS
    ))
}
