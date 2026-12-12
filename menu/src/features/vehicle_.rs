//! Vehicles: god mode, tyres, repair, flip, engine, fuel, speed boost, jump,
//! warping, doors, emptying, spawn and delete.
//!
//! Native ABI, verified against the live PPSA38500 01.002.001 image:
//! * A Ped/Vehicle native argument is a 128-bit script entity ref: TWO u64
//!   slots resolved by the game's scr_ResolveEntityRef. c.veh() is the raw
//!   CVehicle pointer and must NOT be passed as a vehicle argument.
//!   The vehicle ref comes from GET_VEHICLE_PED_IS_IN(player ped ref, true).
//! * Vector3 is two slots: {x_bits | (y_bits << 32)}, then {z_bits, 0}.
//! * Floats are passed as f32 bits, bools as 0 or 1.

use crate::engine::{Ctx, Item};

// ---------------------------------------------------------------------------
// Native hashes. Every one of these was grep-verified in
// research/gta6-menu-base/src/NativeTable.h (6472 entries).
// ---------------------------------------------------------------------------

// Entity state.
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
const SET_ENTITY_CAN_BE_DAMAGED: u64 = 0x46F179E0F2F92ADD;
const SET_ENTITY_VELOCITY: u64 = 0x91692E90E3664484;
const GET_ENTITY_SPEED_VECTOR: u64 = 0x95BE623A0D24F67E;

// Vehicle repair / damage.
const SET_VEHICLE_FIXED: u64 = 0x562E51A9867EED7D;
const SET_VEHICLE_ENGINE_HEALTH: u64 = 0x74B9AB107423A466;
const SET_VEHICLE_BODY_HEALTH: u64 = 0x0D73985FAA33551B;
const SET_VEHICLE_PETROL_TANK_HEALTH: u64 = 0x1C4136B3954D6E71;
const SET_VEHICLE_TYRE_FIXED: u64 = 0xE96DF8FD94B93678;
const SET_VEHICLE_UNDRIVEABLE: u64 = 0x8EC5D56B9177B454;
const SET_VEHICLE_TYRES_CAN_BURST: u64 = 0xCAEF901A142F5B16;

// Movement / engine / fuel.
const SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F80AD8D9CCCDA;
const SET_VEHICLE_ENGINE_ON: u64 = 0x3465D18749B305EB;
const SET_VEHICLE_FUEL_LEVEL: u64 = 0x27AF2B2CB362AC7B;
const SET_VEHICLE_FORWARD_SPEED: u64 = 0x60ED09180606D50B;

// Doors / occupants / vehicle lookup.
const SET_VEHICLE_DOOR_OPEN: u64 = 0x5B98DBEDAAF31C6D;
const SET_VEHICLE_DOORS_SHUT_ALL: u64 = 0xA4EE0DA55B00329B;
const TASK_EVERYONE_LEAVE_VEHICLE: u64 = 0x4B46DD8D806C96E5;
const GET_VEHICLE_PED_IS_IN: u64 = 0xE5D157829F6B52FE;
const GET_PLAYERS_LAST_VEHICLE: u64 = 0x4696A1E656B0C1F5;
const SET_PED_INTO_VEHICLE: u64 = 0xEE3A097B6582F6EB;
const GET_CLOSEST_VEHICLE: u64 = 0xC9BAE7E4AD0BA2FC;

// In the table, but not safely callable through Ctx (see the items below).
const CREATE_VEHICLE: u64 = 0xE964952958DEF7B3;
const DELETE_VEHICLE: u64 = 0x73B58F071DF56F62;

// Bravado Banshee model hash from gta6-menu-base Vehicles.h (64-bit model id).
const MODEL_BANSHEE: u64 = 0x4892BE1F9E76DE37;

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Vehicle god mode ON", god_on),
        Item::new("Vehicle god mode OFF", god_off),
        Item::new("Bulletproof tyres ON", tyres_on),
        Item::new("Bulletproof tyres OFF", tyres_off),
        Item::new("Repair vehicle", repair),
        Item::new("Flip vehicle upright", flip),
        Item::new("Engine ON", engine_on),
        Item::new("Engine OFF", engine_off),
        Item::new("Empty vehicle (everyone out)", empty),
        Item::new("Infinite fuel ON (refill tank)", fuel_on),
        Item::new("Infinite fuel OFF", fuel_off),
        Item::new("Speed boost", speed_boost),
        Item::new("Vehicle jump", jump),
        Item::new("Warp into nearest vehicle", warp_nearest),
        Item::new("Warp into last vehicle", warp_last),
        Item::new("Open all doors", open_doors),
        Item::new("Close all doors", close_doors),
        Item::new("Delete current vehicle", delete_vehicle),
        Item::new("Spawn vehicle: Bravado Banshee", spawn_banshee),
        Item::new("Spawn vehicle (last cheat vehicle)", spawn_last_cheat),
    ]
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn f32_bits(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Vector3 native argument: slot 0 = {x, y}, slot 1 = {z, 0}.
fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [
        (x.to_bits() as u64) | ((y.to_bits() as u64) << 32),
        z.to_bits() as u64,
    ]
}

fn unpack_vec3(v: [u64; 2]) -> (f32, f32, f32) {
    (
        f32::from_bits(v[0] as u32),
        f32::from_bits((v[0] >> 32) as u32),
        f32::from_bits(v[1] as u32),
    )
}

/// The player's current vehicle as a native 128-bit script entity ref.
fn vehicle_ref(c: &Ctx) -> Result<[u64; 2], String> {
    let veh = c.veh();
    if veh == 0 {
        return Err("not in a vehicle".to_string());
    }
    let ped = c.ped_ref()?;
    let r = c.native_ret2(GET_VEHICLE_PED_IS_IN, &[ped[0], ped[1], 1])?;
    if r[0] != 0 || r[1] != 0 {
        return Ok(r);
    }
    ref_from_entity(c, veh).ok_or_else(|| "vehicle has no script entity ref".to_string())
}

/// Fallback for vehicle_ref: an fwEntity keeps its script refs in a list at
/// +0x10; every node points at an object holding {ref_lo, ref_hi} at +8/+0x10.
fn ref_from_entity(c: &Ctx, ent: u64) -> Option<[u64; 2]> {
    let mut node = c.read_u64(ent + 0x10)?;
    for _ in 0..32 {
        if node == 0 {
            return None;
        }
        let obj = c.read_u64(node).unwrap_or(0);
        if obj != 0 {
            let lo = c.read_u64(obj + 0x8).unwrap_or(0);
            let hi = c.read_u64(obj + 0x10).unwrap_or(0);
            if lo != 0 || hi != 0 {
                return Some([lo, hi]);
            }
        }
        node = c.read_u64(node + 0x8)?;
    }
    None
}

/// Calls a native whose first argument is the current Vehicle.
fn veh_call(c: &Ctx, hash: u64, extra: &[u64]) -> Result<u64, String> {
    let r = vehicle_ref(c)?;
    let mut args: Vec<u64> = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    c.native(hash, &args)
}

fn veh_void(c: &Ctx, hash: u64, extra: &[u64]) -> Result<(), String> {
    veh_call(c, hash, extra)?;
    Ok(())
}

/// Runs several (Vehicle, extra...) natives in one emulator stop.
fn veh_batch(c: &Ctx, calls: Vec<(u64, Vec<u64>)>) -> Result<(), String> {
    let r = vehicle_ref(c)?;
    let mut batch: Vec<(u64, Vec<u64>)> = Vec::with_capacity(calls.len());
    for (hash, extra) in calls {
        let mut args: Vec<u64> = vec![r[0], r[1]];
        args.extend(extra);
        batch.push((hash, args));
    }
    c.native_batch(&batch)?;
    Ok(())
}

fn warp_into(c: &Ctx, vehicle: [u64; 2], what: &str) -> Result<String, String> {
    let ped = c.ped_ref()?;
    let args = [ped[0], ped[1], vehicle[0], vehicle[1], (-1i64) as u64];
    c.native(SET_PED_INTO_VEHICLE, &args)?;
    Ok(format!("warped into {what}"))
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

fn god_on(c: &Ctx) -> Result<String, String> {
    veh_batch(
        c,
        vec![
            (SET_ENTITY_INVINCIBLE, vec![1]),
            (SET_ENTITY_CAN_BE_DAMAGED, vec![0]),
        ],
    )?;
    Ok("vehicle god mode ON".to_string())
}

fn god_off(c: &Ctx) -> Result<String, String> {
    veh_batch(
        c,
        vec![
            (SET_ENTITY_INVINCIBLE, vec![0]),
            (SET_ENTITY_CAN_BE_DAMAGED, vec![1]),
        ],
    )?;
    Ok("vehicle god mode OFF".to_string())
}

fn tyres_on(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_TYRES_CAN_BURST, &[0])?;
    Ok("bulletproof tyres ON".to_string())
}

fn tyres_off(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_TYRES_CAN_BURST, &[1])?;
    Ok("bulletproof tyres OFF".to_string())
}

fn repair(c: &Ctx) -> Result<String, String> {
    let mut calls: Vec<(u64, Vec<u64>)> = vec![
        (SET_VEHICLE_FIXED, vec![]),
        (SET_VEHICLE_ENGINE_HEALTH, vec![f32_bits(1.0)]),
        (SET_VEHICLE_BODY_HEALTH, vec![f32_bits(1.0)]),
        (SET_VEHICLE_PETROL_TANK_HEALTH, vec![f32_bits(1.0)]),
        (SET_VEHICLE_UNDRIVEABLE, vec![0]),
    ];
    for wheel in 0..8u64 {
        calls.push((SET_VEHICLE_TYRE_FIXED, vec![wheel]));
    }
    veh_batch(c, calls)?;
    Ok("vehicle repaired".to_string())
}

fn flip(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_ON_GROUND_PROPERLY, &[1, 0, 0])?;
    Ok("vehicle set upright".to_string())
}

fn engine_on(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_ENGINE_ON, &[1, 1, 0])?;
    Ok("engine ON".to_string())
}

fn engine_off(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_ENGINE_ON, &[0, 1, 0])?;
    Ok("engine OFF".to_string())
}

fn empty(c: &Ctx) -> Result<String, String> {
    veh_void(c, TASK_EVERYONE_LEAVE_VEHICLE, &[1])?;
    Ok("everyone told to leave the vehicle".to_string())
}

fn fuel_on(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_FUEL_LEVEL, &[f32_bits(1.0)])?;
    Ok("fuel tank filled".to_string())
}

fn fuel_off(_c: &Ctx) -> Result<String, String> {
    Ok("infinite fuel OFF (this engine refills only when ON is pressed)".to_string())
}

fn speed_boost(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_FORWARD_SPEED, &[f32_bits(40.0), 1])?;
    Ok("speed boost".to_string())
}

fn jump(c: &Ctx) -> Result<String, String> {
    let r = vehicle_ref(c)?;
    let speed = c.native_ret2(GET_ENTITY_SPEED_VECTOR, &[r[0], r[1], 0])?;
    let (x, y, z) = unpack_vec3(speed);
    let v = vec3(x, y, z + 8.0);
    let mut args: Vec<u64> = vec![r[0], r[1]];
    args.extend_from_slice(&v);
    c.native(SET_ENTITY_VELOCITY, &args)?;
    Ok("vehicle jump".to_string())
}

fn warp_nearest(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player not loaded")?;
    let p = vec3(x, y, z);
    let args = [p[0], p[1], f32_bits(100.0), 0, 0];
    let v = c.native_ret2(GET_CLOSEST_VEHICLE, &args)?;
    if v[0] == 0 && v[1] == 0 {
        return Err("no vehicle within 100 m".to_string());
    }
    warp_into(c, v, "nearest vehicle")
}

fn warp_last(c: &Ctx) -> Result<String, String> {
    let v = c.native_ret2(GET_PLAYERS_LAST_VEHICLE, &[])?;
    if v[0] == 0 && v[1] == 0 {
        return Err("no last vehicle".to_string());
    }
    warp_into(c, v, "last vehicle")
}

fn open_doors(c: &Ctx) -> Result<String, String> {
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::new();
    for door in 0..6u64 {
        calls.push((SET_VEHICLE_DOOR_OPEN, vec![door, 0, 0]));
    }
    veh_batch(c, calls)?;
    Ok("all doors opened".to_string())
}

fn close_doors(c: &Ctx) -> Result<String, String> {
    veh_void(c, SET_VEHICLE_DOORS_SHUT_ALL, &[1])?;
    Ok("all doors shut".to_string())
}

fn delete_vehicle(_c: &Ctx) -> Result<String, String> {
    Err(format!(
        "no safe native: DELETE_VEHICLE {DELETE_VEHICLE:#018x} takes a pointer to a 16-byte entity ref and Ctx has no guest scratch allocator"
    ))
}

fn spawn_banshee(_c: &Ctx) -> Result<String, String> {
    Err(format!(
        "no safe native: CREATE_VEHICLE {CREATE_VEHICLE:#018x} is a 14-argument command-queue native with unverified layout; model {MODEL_BANSHEE:#018x} would spawn if it were tested"
    ))
}

fn spawn_last_cheat(_c: &Ctx) -> Result<String, String> {
    Err("no native found: last-cheat-vehicle spawn (game function SpawnVehicleByHash64 0x5378380 is not exposed through Ctx)".to_string())
}
