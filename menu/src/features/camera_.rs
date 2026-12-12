//! CAMERA / NAVIGATION: teleport to waypoint, relative teleports, a saved
//! position slot, and a step-driven free camera.
//!
//! Waypoint source (ground truth from two open-source references for this exact
//! game build, both of which used it live to teleport to the waypoint):
//!   * research/gta6-menu-base/src/{Fun,Lab,Lab2}.cpp `WaypointPos()`:
//!     `wp = *(u64*)(base + 0xAF92958); if (!wp || *(u8*)(wp + 0x14A)) fail;
//!      x = *(f32*)(wp + 0xD0); y = *(f32*)(wp + 0xD4);`
//!   * research/OpenLeonidaLoader/LeonidaMenu/src/offsets.h + teleport.c:
//!     GAME_WAYPOINT_BLIP = 0x0b392958 (PS5 VA -> RVA 0xAF92958), "current
//!     waypoint blip entry", disabled byte at +0x14A, coords at +0xD0.
//!     runtime.c/types.h give the same record position at +0xD0 (x, y, z).
//! Here `base` is crate::call::GUEST_BASE and RVA = PS5 VA - 0x400000.
//!
//! The brief said "CWaypointMgr* at RVA 0xB3AB588, blip pointer at +0x08,
//! pending at +0x2E". OFFSETS.md lists 0x0b3ab588 as a PS5 VA, so the pointer
//! slot is actually RVA 0xAFAB588 (VA - 0x400000). A read-only probe of the
//! running game resolved this: *(guest base + 0xAFAB588) = 0x90AF92950, i.e. it
//! points at the manager object, and the waypoint-blip slot both references read
//! (guest base + 0xAF92958) is exactly that object's +0x08 field. So the manager
//! model and the direct blip global agree; the waypoint item resolves the blip
//! through the manager (+0x08) with a direct-slot fallback, and the diag item
//! walks both paths read-only.
//!
//! The teleport uses that blip slot, with the `_GET_WAYPOINT_COORDS` native as a
//! fallback.
//!
//! There is no per-frame hook in this engine, so the free camera is stepped by
//! the menu items (each item is one native batch = one emulator stop). It creates
//! a script camera at the current gameplay camera pose, freezes the player, and
//! every "free cam: <move>" item re-issues SET_CAM_COORD + SET_CAM_ROT.
//!
//! Every native hash below was grep-verified in
//! research/gta6-menu-base/src/NativeTable.h (and mirrored in src/natives_table.rs).

use crate::call::GUEST_BASE;
use crate::engine::{Ctx, Item};
use std::fs;
use std::sync::Mutex;

// ---------------------------------------------------------------- natives --

const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258; // Entity, Vector3, BOOL, BOOL, BOOL, BOOL, float
const PLACE_ENTITY_ON_GROUND_PROPERLY: u64 = 0x6188D2D66A786EC4; // Entity, BOOL -> BOOL
const FREEZE_ENTITY_POSITION: u64 = 0x294E68AB82610485; // Entity, BOOL
const GET_WAYPOINT_COORDS: u64 = 0x3C0878C4D64CF2F8; // h -> Vector3
const CREATE_CAM: u64 = 0x15B993B9A8320786; // Hash camHash, BOOL -> Cam
const DESTROY_CAM: u64 = 0x2802AEBAB1981F49; // Cam, BOOL
const DOES_CAM_EXIST: u64 = 0x89B028FBEAC52BA8; // Cam -> BOOL
const SET_CAM_ACTIVE: u64 = 0x9EC7FF3778D6A435; // Cam, BOOL
const SET_CAM_COORD: u64 = 0x611B6219061182BE; // Cam, Vector3, BOOL
const SET_CAM_ROT: u64 = 0xF52878E69C20597E; // Cam, Vector3, int rotationOrder, BOOL
const RENDER_SCRIPT_CAMS: u64 = 0x1B6BD1B0CCD7EE98; // BOOL render, BOOL ease, int easeTime, BOOL, BOOL, int flags
const GET_FINAL_RENDERED_CAM_COORD: u64 = 0x13D4BE90ACAD1FDA; // -> Vector3 (rendered camera world position)

/// joaat("DEFAULT_SCRIPTED_CAMERA"): the camera archetype the reference menu
/// base passes to CREATE_CAM for its live-tested free cam.
const CAM_DEFAULT_SCRIPTED: u64 = 0x019286A9;

// ------------------------------------------------------ game globals (RVAs) --

/// u64 -> current waypoint blip entry (null when no waypoint is set).
const K_WAYPOINT_BLIP: u64 = 0xAF92958;
/// Current waypoint blip entry fields.
const BLIP_X: u64 = 0xD0;
const BLIP_Y: u64 = 0xD4;
const BLIP_Z: u64 = 0xD8;
const BLIP_IDENTIFIER: u64 = 0x100;
const BLIP_HANDLE: u64 = 0x140;
const BLIP_DISABLED: u64 = 0x14A;

/// Brief's CWaypointMgr candidates (see module docs) and its documented fields.
const K_WAYPOINT_MGR_BRIEF: u64 = 0xB3AB588;
const K_WAYPOINT_MGR_VA_DERIVED: u64 = 0xAFAB588;
const MGR_BLIP_PTR: u64 = 0x08;
const MGR_PENDING: u64 = 0x2E;

/// Engine camera matrix (RVA): f[4..6] is the camera forward vector, which is
/// what the reference menu base's `CamFwd()` reads. Its translation (f[12..14])
/// is NOT the world camera position in this build (live read: small local/bone
/// values while the player was 1.4 km away), so the free cam position comes from
/// GET_FINAL_RENDERED_CAM_COORD instead, exactly like the reference menu base.
const K_CAM_MATRIX: u64 = 0xD826970;
const CAM_FWD: u64 = 0x10; // f[4] * 4

// ---------------------------------------------------------------- statics --

/// "Save current position" slot, world coordinates.
static SAVED_POS: Mutex<Option<(f32, f32, f32)>> = Mutex::new(None);

struct FreeCam {
    cam: u64,
    x: f32,
    y: f32,
    z: f32,
    pitch: f32,
    yaw: f32,
}

static FREE_CAM: Mutex<Option<FreeCam>> = Mutex::new(None);

// --------------------------------------------------------------- packing --

fn fbits(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Vector3 argument ABI: slot 0 = x | y << 32, slot 1 = z | pad << 32.
fn vec3(x: f32, y: f32, z: f32) -> (u64, u64) {
    (fbits(x) | (fbits(y) << 32), fbits(z))
}

fn entity_args(r: [u64; 2], extra: &[u64]) -> Vec<u64> {
    let mut args = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    args
}

fn check_ref(r: [u64; 2]) -> Result<[u64; 2], String> {
    if r[0] == 0 && r[1] == 0 {
        Err("player ped ref is null (player not spawned)".to_string())
    } else {
        Ok(r)
    }
}

/// Runs entity natives for the player in ONE emulator stop (the ref itself is
/// fetched separately, so this costs two gdb sessions, like Ctx::native_entity).
fn entity_batch(c: &Ctx, calls: &[(u64, Vec<u64>)]) -> Result<Vec<u64>, String> {
    let r = check_ref(c.ped_ref()?)?;
    let list: Vec<(u64, Vec<u64>)> = calls
        .iter()
        .map(|(hash, extra)| (*hash, entity_args(r, extra)))
        .collect();
    c.native_batch(&list)
}

/// SET_ENTITY_COORDS(Entity, Vector3, BOOL xAxis, BOOL yAxis, BOOL zAxis,
/// BOOL clearArea, float f6): the ref is prepended by `entity_batch`.
fn set_coords_args(x: f32, y: f32, z: f32) -> Vec<u64> {
    let (xy, zb) = vec3(x, y, z);
    vec![xy, zb, 1, 1, 1, 0]
}

fn sane_pos(x: f32, y: f32, z: f32) -> bool {
    x.is_finite()
        && y.is_finite()
        && z.is_finite()
        && x.abs() < 20000.0
        && y.abs() < 20000.0
        && (-1000.0..=10000.0).contains(&z)
}

fn fmt_pos(x: f32, y: f32, z: f32) -> String {
    format!("{x:.1}, {y:.1}, {z:.1}")
}

// -------------------------------------------------------------- teleports --

/// Moves the player. Tries the verified SET_ENTITY_COORDS native on the ped ref
/// first; if the ped did not move, falls back to the project's safe SetMatrix
/// teleport (`Game::teleport_gdb`, the path the 114 teleport spots use, which
/// also moves the current vehicle).
///
/// `snap_ground` additionally runs PLACE_ENTITY_ON_GROUND_PROPERLY in the same
/// native batch (used for the waypoint, where the blip z can be approximate).
fn teleport_to(c: &Ctx, x: f32, y: f32, z: f32, snap_ground: bool) -> Result<&'static str, String> {
    let mut calls: Vec<(u64, Vec<u64>)> = vec![(SET_ENTITY_COORDS, set_coords_args(x, y, z))];
    if snap_ground {
        calls.push((PLACE_ENTITY_ON_GROUND_PROPERLY, vec![0]));
    }
    let native_note;
    match entity_batch(c, &calls) {
        Ok(_) => match c.pos() {
            Some(p) => {
                let horiz = ((p.0 - x) * (p.0 - x) + (p.1 - y) * (p.1 - y)).sqrt();
                let full =
                    ((p.0 - x) * (p.0 - x) + (p.1 - y) * (p.1 - y) + (p.2 - z) * (p.2 - z)).sqrt();
                let arrived = if snap_ground {
                    horiz <= 30.0
                } else {
                    full <= 30.0
                };
                if arrived {
                    let snapped = snap_ground && (p.2 - z).abs() > 0.75;
                    return Ok(if snapped {
                        "SET_ENTITY_COORDS + ground snap"
                    } else {
                        "SET_ENTITY_COORDS"
                    });
                }
                native_note = format!(
                    "SET_ENTITY_COORDS left the ped at {}",
                    fmt_pos(p.0, p.1, p.2)
                );
            }
            None => native_note = "ped position unreadable after SET_ENTITY_COORDS".to_string(),
        },
        Err(e) => native_note = e,
    }
    let g = c
        .game()
        .ok_or_else(|| format!("teleport failed ({native_note}) and the game is not attached"))?;
    g.teleport_gdb(x, y, z)
        .map_err(|e| format!("teleport failed ({native_note}); safe teleport: {e}"))?;
    Ok("safe SetMatrix teleport")
}

fn tp_forward_25(c: &Ctx) -> Result<String, String> {
    let ped = c.ped();
    if ped == 0 {
        return Err("no player ped".to_string());
    }
    let p = c.pos().ok_or("player position unreadable")?;
    // Entity basis Y (forward) at +0x50, as the reference menu base uses.
    let fx = c.read_f32(ped + 0x50).unwrap_or(0.0);
    let fy = c.read_f32(ped + 0x54).unwrap_or(0.0);
    let fz = c.read_f32(ped + 0x58).unwrap_or(0.0);
    let len = (fx * fx + fy * fy + fz * fz).sqrt();
    let (dx, dy, dz) = if len > 0.0001 {
        (fx / len, fy / len, fz / len)
    } else {
        (0.0, 1.0, 0.0)
    };
    let (x, y, z) = (p.0 + dx * 25.0, p.1 + dy * 25.0, p.2 + dz * 25.0);
    let how = teleport_to(c, x, y, z, false)?;
    Ok(format!("forward 25 m to {} via {how}", fmt_pos(x, y, z)))
}

fn tp_up_50(c: &Ctx) -> Result<String, String> {
    let p = c.pos().ok_or("player position unreadable")?;
    let z = p.2 + 50.0;
    let how = teleport_to(c, p.0, p.1, z, false)?;
    Ok(format!("up 50 m to {} via {how}", fmt_pos(p.0, p.1, z)))
}

fn save_position(c: &Ctx) -> Result<String, String> {
    let p = c
        .pos()
        .ok_or("player position unreadable (are you in-game?)")?;
    let mut slot = SAVED_POS
        .lock()
        .map_err(|_| "saved position lock poisoned")?;
    *slot = Some(p);
    Ok(format!("saved position {}", fmt_pos(p.0, p.1, p.2)))
}

fn return_to_saved(c: &Ctx) -> Result<String, String> {
    let p = {
        let slot = SAVED_POS
            .lock()
            .map_err(|_| "saved position lock poisoned")?;
        (*slot).ok_or("no saved position yet - use \"Save current position\" first")?
    };
    let how = teleport_to(c, p.0, p.1, p.2, false)?;
    Ok(format!("returned to {} via {how}", fmt_pos(p.0, p.1, p.2)))
}

// --------------------------------------------------------------- waypoint --

/// Resolves the current waypoint blip entry.
///
/// Brief layout (live-confirmed): the CWaypointMgr pointer lives at PS5 VA
/// 0x0b3ab588, i.e. RVA 0xAFAB588; the current waypoint blip pointer is at
/// manager + 0x08 (which is the same slot the reference menus read directly at
/// RVA 0xAF92958) and a pending flag byte is at manager + 0x2E. The direct slot
/// read is kept as a fallback in case the manager global is not populated.
fn waypoint_blip(c: &Ctx) -> Result<u64, String> {
    let mgr_slot = GUEST_BASE + K_WAYPOINT_MGR_VA_DERIVED;
    let mut why = String::new();
    match c.read_u64(mgr_slot) {
        Some(0) => why.push_str("manager pointer is null"),
        Some(mgr) => {
            let pending = c
                .read_u32(mgr + MGR_PENDING)
                .map(|w| format!(", pending {:#04x}", w & 0xFF))
                .unwrap_or_default();
            match c.read_u64(mgr + MGR_BLIP_PTR) {
                Some(0) => why.push_str(&format!("manager {mgr:#x} +0x08 blip is null{pending}")),
                Some(blip) => return Ok(blip),
                None => why.push_str(&format!("manager {mgr:#x} +0x08 unreadable")),
            }
        }
        None => why.push_str("manager slot unreadable"),
    }
    let slot = GUEST_BASE + K_WAYPOINT_BLIP;
    match c.read_u64(slot) {
        Some(0) => Err(format!(
            "no waypoint set ({why}; waypoint slot {slot:#x} is null)"
        )),
        Some(blip) => Ok(blip),
        None => Err(format!(
            "waypoint unreadable ({why}; slot {slot:#x} unreadable)"
        )),
    }
}

/// The waypoint blip entry: +0x14A is its disabled byte and +0xD0/+0xD4/+0xD8
/// its world position (the position record fields both references agree on).
fn waypoint_from_blip(c: &Ctx) -> Result<(f32, f32, f32), String> {
    let blip = waypoint_blip(c)?;
    let flags = c
        .read_u32(blip + BLIP_DISABLED)
        .ok_or("waypoint blip flags unreadable")?;
    if flags & 0xFF != 0 {
        return Err("waypoint blip is marked disabled (no active waypoint)".to_string());
    }
    let x = c
        .read_f32(blip + BLIP_X)
        .ok_or("waypoint blip x unreadable")?;
    let y = c
        .read_f32(blip + BLIP_Y)
        .ok_or("waypoint blip y unreadable")?;
    let z = c
        .read_f32(blip + BLIP_Z)
        .ok_or("waypoint blip z unreadable")?;
    if !x.is_finite()
        || !y.is_finite()
        || (x == 0.0 && y == 0.0)
        || x.abs() >= 20000.0
        || y.abs() >= 20000.0
    {
        return Err(format!("waypoint blip xy not sane ({x}, {y})"));
    }
    if !sane_pos(x, y, z) {
        return Err(format!(
            "waypoint blip z not sane (z {z}; x {x:.1}, y {y:.1})"
        ));
    }
    Ok((x, y, z))
}

/// Fallback: the catalogue's `_GET_WAYPOINT_COORDS | h | Vector3` native. Its
/// single argument is an unresolved placeholder in the catalogue, so pass 0 and
/// treat a zero/degenerate return as "no waypoint".
fn waypoint_from_native(c: &Ctx) -> Result<(f32, f32, f32), String> {
    let ret = c.native_ret2(GET_WAYPOINT_COORDS, &[0])?;
    let x = f32::from_bits((ret[0] & 0xFFFF_FFFF) as u32);
    let y = f32::from_bits((ret[0] >> 32) as u32);
    let z = f32::from_bits((ret[1] & 0xFFFF_FFFF) as u32);
    if !sane_pos(x, y, z) || (x == 0.0 && y == 0.0) {
        return Err(format!("native returned no sane waypoint ({x}, {y}, {z})"));
    }
    Ok((x, y, z))
}

fn waypoint(c: &Ctx) -> Result<(f32, f32, f32, &'static str), String> {
    match waypoint_from_blip(c) {
        Ok((x, y, z)) => Ok((x, y, z, "waypoint blip global")),
        Err(blip_err) => match waypoint_from_native(c) {
            Ok((x, y, z)) => Ok((x, y, z, "_GET_WAYPOINT_COORDS native")),
            Err(native_err) => Err(format!("no waypoint: {blip_err}; native: {native_err}")),
        },
    }
}

fn teleport_to_waypoint(c: &Ctx) -> Result<String, String> {
    let (x, y, z, src) = waypoint(c)?;
    let how = teleport_to(c, x, y, z, true)?;
    let now = c
        .pos()
        .map(|p| fmt_pos(p.0, p.1, p.2))
        .unwrap_or_else(|| "?".to_string());
    Ok(format!(
        "waypoint {} from {src} via {how}; now at {now}",
        fmt_pos(x, y, z)
    ))
}

// ------------------------------------------------------------ waypoint diag --

fn probe_blip(c: &Ctx, blip: u64, out: &mut String) {
    match c.read_u32(blip + BLIP_DISABLED) {
        Some(w) => out.push_str(&format!("  [+0x14a] disabled  {:#04x}\n", w & 0xFF)),
        None => out.push_str("  [+0x14a] disabled  <unreadable>\n"),
    }
    match (
        c.read_f32(blip + BLIP_X),
        c.read_f32(blip + BLIP_Y),
        c.read_f32(blip + BLIP_Z),
    ) {
        (Some(x), Some(y), Some(z)) => {
            out.push_str(&format!("  [+0x0d0] xyz       {x:.3}, {y:.3}, {z:.3}\n"))
        }
        _ => out.push_str("  [+0x0d0] xyz       <unreadable>\n"),
    }
    match c.read_u32(blip + BLIP_IDENTIFIER) {
        Some(v) => out.push_str(&format!("  [+0x100] id        {v:#x}\n")),
        None => out.push_str("  [+0x100] id        <unreadable>\n"),
    }
    match c.read_u32(blip + BLIP_HANDLE) {
        Some(v) => out.push_str(&format!("  [+0x140] handle    {v:#x}\n")),
        None => out.push_str("  [+0x140] handle    <unreadable>\n"),
    }
}

fn probe_manager(c: &Ctx, title: &str, rva: u64, out: &mut String) {
    let addr = GUEST_BASE + rva;
    out.push_str(&format!("{title}: rva {rva:#x} -> guest {addr:#x}\n"));
    let mgr = match c.read_u64(addr) {
        None => {
            out.push_str("  value            <unreadable>\n");
            return;
        }
        Some(0) => {
            out.push_str("  value            0 (null)\n");
            return;
        }
        Some(v) => v,
    };
    out.push_str(&format!("  value            {mgr:#x}\n"));
    match c.read_u64(mgr + MGR_BLIP_PTR) {
        Some(0) => out.push_str("  [+0x08] blip     0 (null)\n"),
        Some(b) => {
            out.push_str(&format!("  [+0x08] blip     {b:#x}\n"));
            probe_blip(c, b, out);
        }
        None => out.push_str("  [+0x08] blip     <unreadable>\n"),
    }
    match c.read_u32(mgr + MGR_PENDING) {
        Some(w) => out.push_str(&format!("  [+0x2e] pending  {:#04x}\n", w & 0xFF)),
        None => out.push_str("  [+0x2e] pending  <unreadable>\n"),
    }
}

/// Read-only waypoint diagnostic. The menu UI truncates status messages, so the
/// full report is written to DIAG_PATH and the short form (with the path) is
/// returned. It only reads memory plus the `_GET_WAYPOINT_COORDS` getter.
fn waypoint_diag(c: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("== GTA VI waypoint diag (read-only) ==\n");
    match c.pos() {
        Some(p) => out.push_str(&format!("player             {}\n", fmt_pos(p.0, p.1, p.2))),
        None => out.push_str("player             <unreadable>\n"),
    }

    let slot = GUEST_BASE + K_WAYPOINT_BLIP;
    out.push_str(&format!(
        "waypoint slot      RVA {K_WAYPOINT_BLIP:#x} -> guest {slot:#x} (CWaypointMgr +0x08)\n"
    ));
    match c.read_u64(slot) {
        None => out.push_str("  value            <unreadable>\n"),
        Some(0) => out.push_str("  value            0 (no waypoint set)\n"),
        Some(blip) => {
            out.push_str(&format!(
                "  value            {blip:#x} (waypoint blip entry)\n"
            ));
            probe_blip(c, blip, &mut out);
        }
    }

    probe_manager(c, "brief value used as rva", K_WAYPOINT_MGR_BRIEF, &mut out);
    probe_manager(
        c,
        "brief va 0x0b3ab588 - 0x400000",
        K_WAYPOINT_MGR_VA_DERIVED,
        &mut out,
    );

    out.push_str("native _GET_WAYPOINT_COORDS(0): ");
    match waypoint_from_native(c) {
        Ok((x, y, z)) => out.push_str(&format!("{x:.3}, {y:.3}, {z:.3}\n")),
        Err(e) => out.push_str(&format!("<{e}>\n")),
    }

    let short = match waypoint_from_blip(c) {
        Ok((x, y, z)) => format!("blip wp {}", fmt_pos(x, y, z)),
        Err(e) => format!("blip wp <{e}>"),
    };
    let path = DIAG_PATH;
    match fs::write(path, out.as_bytes()) {
        Ok(_) => Ok(format!("wrote {path} ({short})")),
        Err(e) => Err(format!("cannot write {path}: {e}; {short}")),
    }
}

const DIAG_PATH: &str = "/tmp/gta6menu-waypoint-diag.txt";

// --------------------------------------------------------------- free cam --
//
// RISK NOTE: CREATE_CAM allocates a script camera. features/mod.rs documents
// that allocating natives (CREATE_PED / CREATE_VEHICLE / ADD_EXPLOSION) crash
// this build under the gdb-injected call path, because the call runs with a
// swapped script-thread pointer but not inside a real script VM. A script camera
// is not a world entity and may be safe, but this path is UNTESTED on the live
// game: run "Free cam: start" last, and if it takes the game down the item can
// be dropped or filtered from the category. The camera itself is created with
// the same archetype/args the reference menu base uses for its free cam
// (CAM_DEFAULT_SCRIPTED, SET_CAM_ACTIVE + RENDER_SCRIPT_CAMS once, then
// SET_CAM_COORD + SET_CAM_ROT per menu step).

/// Camera forward vector from the engine camera matrix (see K_CAM_MATRIX).
fn camera_forward(c: &Ctx) -> Option<(f32, f32, f32)> {
    let base = GUEST_BASE + K_CAM_MATRIX;
    let fx = c.read_f32(base + CAM_FWD)?;
    let fy = c.read_f32(base + CAM_FWD + 4)?;
    let fz = c.read_f32(base + CAM_FWD + 8)?;
    let l = (fx * fx + fy * fy + fz * fz).sqrt();
    if !(0.5..=1.5).contains(&l) {
        return None;
    }
    Some((fx / l, fy / l, fz / l))
}

/// Entity basis Y (forward) at ped + 0x50.
fn ped_forward(c: &Ctx) -> Option<(f32, f32, f32)> {
    let ped = c.ped();
    if ped == 0 {
        return None;
    }
    let fx = c.read_f32(ped + 0x50)?;
    let fy = c.read_f32(ped + 0x54)?;
    let fz = c.read_f32(ped + 0x58)?;
    let l = (fx * fx + fy * fy + fz * fz).sqrt();
    if l < 0.0001 {
        return None;
    }
    Some((fx / l, fy / l, fz / l))
}

/// Current rendered camera position, the same source the reference menu base
/// uses for its free cam start pose.
fn rendered_cam_coord(c: &Ctx) -> Result<(f32, f32, f32), String> {
    let ret = c.native_ret2(GET_FINAL_RENDERED_CAM_COORD, &[])?;
    let x = f32::from_bits((ret[0] & 0xFFFF_FFFF) as u32);
    let y = f32::from_bits((ret[0] >> 32) as u32);
    let z = f32::from_bits((ret[1] & 0xFFFF_FFFF) as u32);
    if !sane_pos(x, y, z) || (x == 0.0 && y == 0.0) {
        return Err(format!(
            "rendered camera coords ({x}, {y}, {z}) are not sane"
        ));
    }
    Ok((x, y, z))
}

/// Start pose: rotation from the camera forward vector, position from the
/// rendered-camera native when it is within 200 m of the player; otherwise
/// "behind the player, looking the way the view faces".
fn free_cam_start_pose(c: &Ctx) -> Result<(f32, f32, f32, f32, f32), String> {
    let (fx, fy, fz) = camera_forward(c)
        .or_else(|| ped_forward(c))
        .unwrap_or((0.0, 1.0, 0.0));
    let h = (fx * fx + fy * fy).sqrt();
    let pitch = fz.atan2(h).to_degrees();
    let yaw = (-fx).atan2(fy).to_degrees();
    let player = c.pos();

    if let Ok((x, y, z)) = rendered_cam_coord(c) {
        let near_player = player
            .map(|p| {
                let dx = x - p.0;
                let dy = y - p.1;
                let dz = z - p.2;
                dx * dx + dy * dy + dz * dz <= 200.0 * 200.0
            })
            .unwrap_or(true);
        if near_player {
            return Ok((x, y, z, pitch, yaw));
        }
    }

    let p = player.ok_or("free cam: no player position and no rendered camera")?;
    Ok((p.0 - fx * 4.0, p.1 - fy * 4.0, p.2 + 1.5, -10.0, yaw))
}

fn free_cam_create(c: &Ctx) -> Result<String, String> {
    {
        let slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
        if let Some(fc) = slot.as_ref() {
            return Err(format!(
                "free cam is already active (cam {}); stop it first",
                fc.cam
            ));
        }
    }
    let (x, y, z, pitch, yaw) = free_cam_start_pose(c)?;
    let r = check_ref(c.ped_ref()?)?;

    let created = c.native_batch(&[
        (CREATE_CAM, vec![CAM_DEFAULT_SCRIPTED, 0]),
        (FREEZE_ENTITY_POSITION, entity_args(r, &[1])),
    ])?;
    let cam = created.first().copied().unwrap_or(0) & 0xFFFF_FFFF;
    if cam == 0 {
        let _ = c.native_batch(&[(FREEZE_ENTITY_POSITION, entity_args(r, &[0]))]);
        return Err("CREATE_CAM failed (returned cam 0)".to_string());
    }

    let (axy, az) = vec3(x, y, z);
    let (rxy, rz) = vec3(pitch, 0.0, yaw);
    let applied = match c.native_batch(&[
        (DOES_CAM_EXIST, vec![cam]),
        (SET_CAM_COORD, vec![cam, axy, az, 0]),
        (SET_CAM_ROT, vec![cam, rxy, rz, 2, 0]),
        (SET_CAM_ACTIVE, vec![cam, 1]),
        (RENDER_SCRIPT_CAMS, vec![1, 0, 0, 1, 0, 0]),
    ]) {
        Ok(v) => v,
        Err(e) => {
            let _ = c.native_batch(&[
                (RENDER_SCRIPT_CAMS, vec![0, 0, 0, 1, 0, 0]),
                (FREEZE_ENTITY_POSITION, entity_args(r, &[0])),
                (DESTROY_CAM, vec![cam, 1]),
            ]);
            return Err(format!("configuring free cam {cam} failed: {e}"));
        }
    };
    if applied.first().copied().unwrap_or(0) & 1 == 0 {
        let _ = c.native_batch(&[
            (RENDER_SCRIPT_CAMS, vec![0, 0, 0, 1, 0, 0]),
            (FREEZE_ENTITY_POSITION, entity_args(r, &[0])),
            (DESTROY_CAM, vec![cam, 1]),
        ]);
        return Err(format!(
            "camera {cam} was not created (DOES_CAM_EXIST = false)"
        ));
    }

    let mut slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
    *slot = Some(FreeCam {
        cam,
        x,
        y,
        z,
        pitch,
        yaw,
    });
    Ok(format!(
        "free cam {cam} on at {} (pitch {pitch:.0}, yaw {yaw:.0}); step it with the free cam items",
        fmt_pos(x, y, z)
    ))
}

fn free_cam_stop(c: &Ctx) -> Result<String, String> {
    let cam = {
        let slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
        match slot.as_ref() {
            Some(fc) => fc.cam,
            None => return Err("free cam is not active".to_string()),
        }
    };
    let mut calls: Vec<(u64, Vec<u64>)> = vec![
        (RENDER_SCRIPT_CAMS, vec![0, 0, 0, 1, 0, 0]),
        (SET_CAM_ACTIVE, vec![cam, 0]),
        (DESTROY_CAM, vec![cam, 1]),
    ];
    let mut note = "";
    match c.ped_ref().and_then(check_ref) {
        Ok(r) => calls.push((FREEZE_ENTITY_POSITION, entity_args(r, &[0]))),
        Err(_) => note = " (player ref missing; the ped may still be frozen)",
    }
    c.native_batch(&calls)?;
    let mut slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
    *slot = None;
    Ok(format!("free cam {cam} off{note}"))
}

fn clamp_free_cam(fc: &mut FreeCam) {
    fc.x = fc.x.clamp(-10000.0, 10000.0);
    fc.y = fc.y.clamp(-10000.0, 10000.0);
    fc.z = fc.z.clamp(-200.0, 3000.0);
    fc.pitch = fc.pitch.clamp(-89.0, 89.0);
    if fc.yaw > 180.0 {
        fc.yaw -= 360.0;
    } else if fc.yaw < -180.0 {
        fc.yaw += 360.0;
    }
}

fn update_free_cam(c: &Ctx, change: impl FnOnce(&mut FreeCam)) -> Result<String, String> {
    let (cam, x, y, z, pitch, yaw) = {
        let mut slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
        let fc = slot
            .as_mut()
            .ok_or_else(|| "free cam is not active (start it first)".to_string())?;
        change(fc);
        clamp_free_cam(fc);
        (fc.cam, fc.x, fc.y, fc.z, fc.pitch, fc.yaw)
    };
    let (axy, az) = vec3(x, y, z);
    let (rxy, rz) = vec3(pitch, 0.0, yaw);
    let res = c.native_batch(&[
        (DOES_CAM_EXIST, vec![cam]),
        (SET_CAM_COORD, vec![cam, axy, az, 0]),
        (SET_CAM_ROT, vec![cam, rxy, rz, 2, 0]),
    ])?;
    if res.first().copied().unwrap_or(0) & 1 == 0 {
        let mut slot = FREE_CAM.lock().map_err(|_| "free cam lock poisoned")?;
        *slot = None;
        return Err("free cam camera no longer exists; state cleared".to_string());
    }
    Ok(format!(
        "free cam {} pitch {pitch:.0} yaw {yaw:.0}",
        fmt_pos(x, y, z)
    ))
}

fn free_cam_shift(c: &Ctx, forward: f32, right: f32, up: f32) -> Result<String, String> {
    update_free_cam(c, |fc| {
        let yaw = fc.yaw.to_radians();
        let (fx, fy) = (-yaw.sin(), yaw.cos());
        let (rx, ry) = (yaw.cos(), yaw.sin());
        fc.x += fx * forward + rx * right;
        fc.y += fy * forward + ry * right;
        fc.z += up;
    })
}

// ------------------------------------------------------------------ items --

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Teleport to waypoint", teleport_to_waypoint),
        Item::new("Show waypoint info (diag)", waypoint_diag),
        Item::new("Teleport forward 25 m", tp_forward_25),
        Item::new("Teleport up 50 m", tp_up_50),
        Item::new("Save current position", save_position),
        Item::new("Return to saved position", return_to_saved),
        Item::new("Free cam: start", free_cam_create),
        Item::new("Free cam: stop", free_cam_stop),
        Item::new("Free cam: forward 10 m", |c| {
            free_cam_shift(c, 10.0, 0.0, 0.0)
        }),
        Item::new("Free cam: back 10 m", |c| {
            free_cam_shift(c, -10.0, 0.0, 0.0)
        }),
        Item::new("Free cam: left 10 m", |c| {
            free_cam_shift(c, 0.0, -10.0, 0.0)
        }),
        Item::new("Free cam: right 10 m", |c| {
            free_cam_shift(c, 0.0, 10.0, 0.0)
        }),
        Item::new("Free cam: up 10 m", |c| free_cam_shift(c, 0.0, 0.0, 10.0)),
        Item::new("Free cam: down 10 m", |c| {
            free_cam_shift(c, 0.0, 0.0, -10.0)
        }),
        Item::new("Free cam: turn left 15 deg", |c| {
            update_free_cam(c, |fc| fc.yaw += 15.0)
        }),
        Item::new("Free cam: turn right 15 deg", |c| {
            update_free_cam(c, |fc| fc.yaw -= 15.0)
        }),
    ]
}
