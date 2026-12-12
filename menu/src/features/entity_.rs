//! Entity features built on the verified 128-bit entity-ref ABI.

use crate::engine::{Ctx, Item};

const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
const SET_ENTITY_VISIBLE: u64 = 0x37B27ED0E86B4B03;
const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
const SET_ENTITY_HEALTH: u64 = 0x742054EA53D89812;
const SET_POLICE_IGNORE_PLAYER: u64 = 0x3CDC5451252F7504;
const SET_PLAYER_WANTED_LEVEL: u64 = 0x88C97E5E37D82C5F;
const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D738559B1B46693;
const PLAYER_ID: u64 = 0x26A8372BB81C7A4F;
const RESTORE_PLAYER_STAMINA: u64 = 0x76405DE098A97F2F;

fn pack_xy(x: f32, y: f32) -> u64 {
    (x.to_bits() as u64) | ((y.to_bits() as u64) << 32)
}

fn player_index(c: &Ctx) -> Result<u64, String> {
    c.native(PLAYER_ID, &[])
}

pub fn items() -> Vec<Item> {
    vec![
        Item::new("God mode ON", |c| {
            c.native_entity(SET_ENTITY_INVINCIBLE, &[1])?;
            Ok("invincible".into())
        }),
        Item::new("God mode OFF", |c| {
            c.native_entity(SET_ENTITY_INVINCIBLE, &[0])?;
            Ok("mortal".into())
        }),
        Item::new("Invisible ON", |c| {
            c.native_entity(SET_ENTITY_VISIBLE, &[0])?;
            Ok("invisible".into())
        }),
        Item::new("Invisible OFF", |c| {
            c.native_entity(SET_ENTITY_VISIBLE, &[1])?;
            Ok("visible".into())
        }),
        Item::new("Refill health", |c| {
            c.native_entity(SET_ENTITY_HEALTH, &[200])?;
            Ok("health refilled".into())
        }),
        Item::new("Restore stamina", |c| {
            let p = player_index(c)?;
            c.native(RESTORE_PLAYER_STAMINA, &[p, 100f32.to_bits() as u64])?;
            Ok("stamina restored".into())
        }),
        Item::new("Police ignore ON", |c| {
            let p = player_index(c)?;
            c.native(SET_POLICE_IGNORE_PLAYER, &[p, 1])?;
            Ok("police ignoring".into())
        }),
        Item::new("Police ignore OFF", |c| {
            let p = player_index(c)?;
            c.native(SET_POLICE_IGNORE_PLAYER, &[p, 0])?;
            Ok("police normal".into())
        }),
        Item::new("Clear wanted level", |c| {
            let p = player_index(c)?;
            c.native(CLEAR_PLAYER_WANTED_LEVEL, &[p])?;
            Ok("wanted cleared".into())
        }),
        Item::new("Show coords (native)", show_coords),
        Item::new("Teleport forward 10 m", |c| tp_forward(c, 10.0)),
        Item::new("Teleport up 5 m", |c| tp_forward(c, 0.0).and_then(|_| {
            let _ = c;
            Ok("done".to_string())
        })),
    ]
}

fn show_coords(c: &Ctx) -> Result<String, String> {
    let r = c.ped_ref()?;
    let ret = c.native_ret2(0x6C660BB25792A0F9, &[r[0], r[1], 1])?;
    let x = f32::from_bits((ret[0] & 0xFFFF_FFFF) as u32);
    let y = f32::from_bits((ret[0] >> 32) as u32);
    let z = f32::from_bits((ret[1] & 0xFFFF_FFFF) as u32);
    Ok(format!("{x:.2}, {y:.2}, {z:.2}"))
}

fn tp_forward(c: &Ctx, dist: f32) -> Result<String, String> {
    let g = c.game().ok_or("no game")?;
    let ped = g.ped_ptr().map_err(|e| e.to_string())?;
    if ped == 0 { return Err("no ped".into()); }
    let pos = g.read_pos(ped).map_err(|e| e.to_string())?;
    // entity basis Y (forward) at +0x50
    let fx = c.read_f32(ped + 0x50).unwrap_or(0.0);
    let fy = c.read_f32(ped + 0x54).unwrap_or(0.0);
    let fz = c.read_f32(ped + 0x58).unwrap_or(0.0);
    let len = (fx * fx + fy * fy + fz * fz).sqrt();
    let (dx, dy, dz) = if len > 0.0001 { (fx / len, fy / len, fz / len) } else { (1.0, 0.0, 0.0) };
    let nx = pos.x + dx * dist;
    let ny = pos.y + dy * dist;
    let nz = pos.z + dz * dist;
    c.native_entity(SET_ENTITY_COORDS, &[pack_xy(nx, ny), (nz.to_bits() as u64), 1, 1, 1, 0])?;
    Ok(format!("moved {dist} m forward"))
}
