//! Self / player features: god mode, health, stamina, focus, wanted level,
//! invisibility, collision, freeze, movement, ragdoll, clean-up and suicide.
//!
//! Entity/Ped arguments are 128-bit script references: they occupy TWO 64-bit
//! argument slots and the next argument starts at slot 2 (verified live by the
//! lead: GET_ENTITY_COORDS(ped_ref, 1) returns the player position and
//! SET_ENTITY_COORDS(ped_ref, ...) moves the player). Every item here fetches
//! the reference once with `Ctx::ped_ref()` and then runs all its natives in
//! one emulator stop with `Ctx::native_batch()`, so a multi-native item costs
//! two gdb sessions (ref + batch), not one per native.
//!
//! There is no per-frame feature tick in the engine, so "infinite" toggles use
//! the persistent native levers where one exists (god mode, stamina
//! multipliers, special-ability enabled) and otherwise heal/top up once; run
//! the item again to top up after taking damage.

use crate::engine::{Ctx, Item};

// ---------------------------------------------------------------- natives --
// Every hash below was verified present in
// research/gta6-menu-base/src/NativeTable.h (6472 entries).

// Entity
const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9; // (Entity, BOOL)
const SET_ENTITY_PROOFS: u64 = 0x9076F4470511F663; // (Entity, int proofs, BOOL)
const SET_ENTITY_CAN_BE_DAMAGED: u64 = 0x46F179E0F2F92ADD; // (Entity, BOOL)
const SET_ENTITY_HEALTH: u64 = 0x742054EA53D89812; // (Entity, int, Entity, BOOL, BOOL)
const GET_ENTITY_MAX_HEALTH: u64 = 0x17CDB10CB8FF5BE9; // (Ped) -> int
const SET_ENTITY_ALPHA: u64 = 0xE2618458F20896D4; // (Entity, int alpha, BOOL skin)
const RESET_ENTITY_ALPHA: u64 = 0xB88626548BB4610B; // (Entity)
const SET_ENTITY_COLLISION: u64 = 0xB7EC78A51FA7F137; // (Entity, BOOL, BOOL keepPhysics)
const FREEZE_ENTITY_POSITION: u64 = 0x294E68AB82610485; // (Entity, BOOL)
const SET_ENTITY_VELOCITY: u64 = 0x91692E90E3664484; // (Entity, Vector3)

// Ped
const SET_PED_CAN_RAGDOLL: u64 = 0xA95AB1D54ED7C88F; // (Ped, BOOL)
const SET_PED_MOVE_RATE_OVERRIDE: u64 = 0x5AF5C62EF7A407F0; // (Ped, float)
const SET_HEALTH_RECHARGE_MULTIPLIER: u64 = 0x57C5EAAF21E4E6F8; // (Ped, float)
const GET_PED_ARMOUR_SLOT: u64 = 0x9B2B5774602469A3; // (Ped, int index) -> float
const SET_PED_ARMOUR_SLOT: u64 = 0xC3357AF4A6E5DEC9; // (Ped, float value, int index)
const SET_STAMINA_DEPLETION_MULTIPLIER: u64 = 0x7A276DB410A5C2DD; // (Ped, float)
const SET_STAMINA_RECHARGE_MULTIPLIER: u64 = 0xC5754B5BCBA36066; // (Ped, float)
const SET_PED_FOCUS_FRACTION: u64 = 0x74C5D2DAF356C98E; // (Ped, int slot, float)
const SPECIAL_ABILITY_SET_DISABLED: u64 = 0x10FE878A519C8447; // (Ped, int, BOOL)
const CLEAR_PED_BLOOD_DAMAGE: u64 = 0x5A5BA7E8701DD98A; // (Ped)
const CLEAR_PED_ENV_DIRT: u64 = 0x597BAD5A9A7A26AA; // (Ped)
const CLEAR_PED_WETNESS: u64 = 0x255BC181638DF889; // (Ped)

// Player
const RESTORE_PLAYER_STAMINA: u64 = 0x76405DE098A97F2F; // (Ped, float 1.0 = full)
const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D738559B1B46693;
const GET_PLAYER_WANTED_LEVEL: u64 = 0xF6740262543ACD06; // (Ped) -> int // (Ped)
const SET_DISABLE_PLAYER_WANTED_LEVEL: u64 = 0xC6E004E4798B2EC7; // (Ped, BOOL)
const SET_PLAYER_WANTED_LEVEL: u64 = 0x88C97E5E37D82C5F; // (Ped, int 0..5)
const SET_PLAYER_WANTED_LEVEL_NOW: u64 = 0x0E31A388B1913533; // (Entity, BOOL)

// ---------------------------------------------------------------- packing --

fn f32_bits(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Vector3 argument: slot 0 packs {x, y}, slot 1 packs {z, pad}.
fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [f32_bits(x) | (f32_bits(y) << 32), f32_bits(z)]
}

// ----------------------------------------------------------------- batching --

fn entity_args(r: [u64; 2], extra: &[u64]) -> Vec<u64> {
    let mut args = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    args
}

fn check_ref(r: [u64; 2]) -> Result<[u64; 2], String> {
    if r[0] == 0 && r[1] == 0 {
        return Err("player ped ref is null (player not spawned)".to_string());
    }
    Ok(r)
}

/// Runs every (hash, extra args) call for the player in one emulator stop.
/// The ped ref is fetched separately, so N natives cost 2 gdb sessions total.
fn batch_with(c: &Ctx, r: [u64; 2], calls: &[(u64, Vec<u64>)]) -> Result<Vec<u64>, String> {
    let r = check_ref(r)?;
    let mut list: Vec<(u64, Vec<u64>)> = Vec::with_capacity(calls.len());
    for (hash, extra) in calls {
        list.push((*hash, entity_args(r, extra)));
    }
    c.native_batch(&list)
}

fn batch(c: &Ctx, calls: &[(u64, Vec<u64>)]) -> Result<Vec<u64>, String> {
    let r = c.ped_ref()?;
    batch_with(c, r, calls)
}

// ---------------------------------------------------------------- features --

fn god_on(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (SET_ENTITY_INVINCIBLE, vec![1]),
            (SET_ENTITY_PROOFS, vec![0xFF, 0]),
            (SET_ENTITY_CAN_BE_DAMAGED, vec![0]),
        ],
    )?;
    Ok("god mode ON (invincible + all proofs + can't be damaged)".to_string())
}

fn god_off(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (SET_ENTITY_PROOFS, vec![0, 0]),
            (SET_ENTITY_CAN_BE_DAMAGED, vec![1]),
            (SET_ENTITY_INVINCIBLE, vec![0]),
        ],
    )?;
    Ok("god mode OFF".to_string())
}

fn infinite_health_on(c: &Ctx) -> Result<String, String> {
    let r = c.ped_ref()?;
    let rets = batch_with(
        c,
        r,
        &[
            (GET_ENTITY_MAX_HEALTH, vec![]),
            (SET_HEALTH_RECHARGE_MULTIPLIER, vec![f32_bits(1000.0)]),
        ],
    )?;
    let max = sane_max_health(rets.first().copied().unwrap_or(0));
    batch_with(c, r, &[(SET_ENTITY_HEALTH, vec![max, 0, 0, 0, 0])])?;
    Ok(format!(
        "health full ({max}) + regen x1000 (no tick loop: re-run after damage)"
    ))
}

fn infinite_health_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_HEALTH_RECHARGE_MULTIPLIER, vec![f32_bits(1.0)])])?;
    Ok("health regen restored".to_string())
}

fn heal_and_armour(c: &Ctx) -> Result<String, String> {
    let r = c.ped_ref()?;
    let mut probes: Vec<(u64, Vec<u64>)> = vec![(GET_ENTITY_MAX_HEALTH, vec![])];
    for slot in 0u64..6 {
        probes.push((GET_PED_ARMOUR_SLOT, vec![slot]));
    }
    let rets = batch_with(c, r, &probes)?;
    let max = sane_max_health(rets.first().copied().unwrap_or(0));

    let mut fixes: Vec<(u64, Vec<u64>)> = vec![(SET_ENTITY_HEALTH, vec![max, 0, 0, 0, 0])];
    let mut slots = 0u32;
    for slot in 0u64..6 {
        let capacity = f32::from_bits(rets[1 + slot as usize] as u32);
        if capacity > 0.0 && capacity.is_finite() {
            fixes.push((SET_PED_ARMOUR_SLOT, vec![f32_bits(capacity), slot]));
            slots += 1;
        }
    }
    batch_with(c, r, &fixes)?;
    Ok(format!("healed to {max}, armour slots refilled: {slots}"))
}

fn refill_stamina(c: &Ctx) -> Result<String, String> {
    batch(c, &[(RESTORE_PLAYER_STAMINA, vec![f32_bits(1.0)])])?;
    Ok("stamina refilled".to_string())
}

fn infinite_stamina_on(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (SET_STAMINA_DEPLETION_MULTIPLIER, vec![f32_bits(0.0)]),
            (SET_STAMINA_RECHARGE_MULTIPLIER, vec![f32_bits(100.0)]),
        ],
    )?;
    Ok("infinite stamina ON (drain x0, recharge x100)".to_string())
}

fn infinite_stamina_off(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (SET_STAMINA_DEPLETION_MULTIPLIER, vec![f32_bits(1.0)]),
            (SET_STAMINA_RECHARGE_MULTIPLIER, vec![f32_bits(1.0)]),
        ],
    )?;
    Ok("stamina multipliers restored".to_string())
}

fn refill_focus(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_FOCUS_FRACTION, vec![0, f32_bits(1.0)])])?;
    Ok("focus meter refilled".to_string())
}

fn infinite_focus_on(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (SPECIAL_ABILITY_SET_DISABLED, vec![0, 0]),
            (SET_PED_FOCUS_FRACTION, vec![0, f32_bits(1.0)]),
        ],
    )?;
    Ok("infinite focus ON (ability enabled + meter full; re-run to top up)".to_string())
}

fn infinite_focus_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SPECIAL_ABILITY_SET_DISABLED, vec![0, 1])])?;
    Ok("special ability disabled".to_string())
}

fn never_wanted_on(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_DISABLE_PLAYER_WANTED_LEVEL, vec![1])])?;
    Ok("never wanted ON".to_string())
}

fn never_wanted_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_DISABLE_PLAYER_WANTED_LEVEL, vec![0])])?;
    Ok("never wanted OFF".to_string())
}

fn clear_wanted(c: &Ctx) -> Result<String, String> {
    batch(c, &[(CLEAR_PLAYER_WANTED_LEVEL, vec![])])?;
    Ok("wanted level cleared".to_string())
}

/// GET_PLAYER_WANTED_LEVEL returns 0 on this build (verified), so the +/- items
/// track the level locally: the last value we set, clamped to the game's 0..5.
static WANTED_TRACK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

fn set_wanted_level(c: &Ctx, level: u64) -> Result<String, String> {
    batch(
        c,
        &[
            (SET_PLAYER_WANTED_LEVEL, vec![level]),
            (SET_PLAYER_WANTED_LEVEL_NOW, vec![1]),
        ],
    )?;
    WANTED_TRACK.store(level as i32, std::sync::atomic::Ordering::Relaxed);
    Ok(format!("wanted level set to {level}"))
}

fn wanted_step(c: &Ctx, delta: i32) -> Result<String, String> {
    let cur = WANTED_TRACK.load(std::sync::atomic::Ordering::Relaxed);
    let next = (cur + delta).clamp(0, 5) as u64;
    set_wanted_level(c, next)
}

fn wanted_plus(c: &Ctx) -> Result<String, String> {
    wanted_step(c, 1)
}

fn wanted_minus(c: &Ctx) -> Result<String, String> {
    wanted_step(c, -1)
}

fn invisible_on(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_ENTITY_ALPHA, vec![0, 0])])?;
    Ok("invisible ON (entity alpha 0)".to_string())
}

fn invisible_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(RESET_ENTITY_ALPHA, vec![])])?;
    Ok("invisible OFF (alpha reset)".to_string())
}

fn collision_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_ENTITY_COLLISION, vec![0, 0])])?;
    Ok("collision OFF (can fall through the world)".to_string())
}

fn collision_on(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_ENTITY_COLLISION, vec![1, 0])])?;
    Ok("collision ON".to_string())
}

fn freeze_on(c: &Ctx) -> Result<String, String> {
    batch(c, &[(FREEZE_ENTITY_POSITION, vec![1])])?;
    Ok("player frozen".to_string())
}

fn freeze_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(FREEZE_ENTITY_POSITION, vec![0])])?;
    Ok("player unfrozen".to_string())
}

fn super_jump_on(_c: &Ctx) -> Result<String, String> {
    Err("no native found: super jump (GTA VI has no super-jump / jump-force setter;          the reference menu implements it as a per-frame velocity boost on the Square button,          which needs a feature tick the engine does not have yet)"
        .to_string())
}

fn super_jump_off(_c: &Ctx) -> Result<String, String> {
    Err("no native found: super jump".to_string())
}

fn run_speed_up(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_MOVE_RATE_OVERRIDE, vec![f32_bits(1.8)])])?;
    Ok("run speed x1.8".to_string())
}

fn run_speed_normal(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_MOVE_RATE_OVERRIDE, vec![f32_bits(1.0)])])?;
    Ok("run speed normal".to_string())
}

fn run_speed_slow(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_MOVE_RATE_OVERRIDE, vec![f32_bits(0.5)])])?;
    Ok("run speed x0.5".to_string())
}

fn no_ragdoll_on(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_CAN_RAGDOLL, vec![0])])?;
    Ok("no ragdoll ON".to_string())
}

fn no_ragdoll_off(c: &Ctx) -> Result<String, String> {
    batch(c, &[(SET_PED_CAN_RAGDOLL, vec![1])])?;
    Ok("no ragdoll OFF".to_string())
}

fn clean_player(c: &Ctx) -> Result<String, String> {
    batch(
        c,
        &[
            (CLEAR_PED_BLOOD_DAMAGE, vec![]),
            (CLEAR_PED_ENV_DIRT, vec![]),
            (CLEAR_PED_WETNESS, vec![]),
        ],
    )?;
    Ok("player cleaned (blood, dirt, wetness)".to_string())
}

fn suicide(c: &Ctx) -> Result<String, String> {
    // Protections must be cleared first or SET_ENTITY_HEALTH(0) is ignored.
    batch(
        c,
        &[
            (SET_ENTITY_INVINCIBLE, vec![0]),
            (SET_ENTITY_PROOFS, vec![0, 0]),
            (SET_ENTITY_CAN_BE_DAMAGED, vec![1]),
            (SET_ENTITY_HEALTH, vec![0, 0, 0, 0, 0]),
        ],
    )?;
    Ok("suicide: protections cleared and health set to 0".to_string())
}

fn ragdoll_launch(c: &Ctx) -> Result<String, String> {
    let ped = c.ped();
    if ped == 0 {
        return Err("player ped not loaded (LocalPlayerPed is null)".to_string());
    }
    // Forward vector of the ped basis (entity + 0x50, as the entity code reads it).
    let mut fx = c.read_f32(ped + 0x50).unwrap_or(0.0);
    let mut fy = c.read_f32(ped + 0x54).unwrap_or(0.0);
    let len = (fx * fx + fy * fy).sqrt();
    if len > 0.001 {
        fx /= len;
        fy /= len;
    } else {
        fx = 0.0;
        fy = 1.0;
    }
    let velocity = vec3(fx * 15.0, fy * 15.0, 30.0);
    batch(
        c,
        &[
            (SET_PED_CAN_RAGDOLL, vec![1]),
            (SET_ENTITY_VELOCITY, velocity.to_vec()),
        ],
    )?;
    Ok("ragdoll launch: 15 m/s forward, 30 m/s up".to_string())
}

fn sane_max_health(raw: u64) -> u64 {
    let v = raw as u32 as i32;
    if v > 0 && v < 100_000 {
        v as u64
    } else {
        200
    }
}

static WANTED_LABELS: [&str; 6] = [
    "Wanted level: 0 (clear)",
    "Wanted level: 1",
    "Wanted level: 2",
    "Wanted level: 3",
    "Wanted level: 4",
    "Wanted level: 5",
];

// ------------------------------------------------------------------ items --

pub fn items() -> Vec<Item> {
    let mut v: Vec<Item> = vec![
        Item::new("God mode ON", god_on),
        Item::new("God mode OFF", god_off),
        Item::new("Infinite health ON (heal + regen)", infinite_health_on),
        Item::new("Infinite health OFF", infinite_health_off),
        Item::new("Heal + refill armour", heal_and_armour),
        Item::new("Refill stamina", refill_stamina),
        Item::new("Infinite stamina ON", infinite_stamina_on),
        Item::new("Infinite stamina OFF", infinite_stamina_off),
        Item::new("Refill focus meter", refill_focus),
        Item::new("Infinite focus ON", infinite_focus_on),
        Item::new("Infinite focus OFF", infinite_focus_off),
        Item::new("Never wanted ON", never_wanted_on),
        Item::new("Never wanted OFF", never_wanted_off),
        Item::new("Clear wanted level", clear_wanted),
        Item::new("Wanted level: +1", wanted_plus),
        Item::new("Wanted level: -1", wanted_minus),
        Item::new("Wanted level: 6 (max)", |c| set_wanted_level(c, 6)),
        Item::new("Invisible ON", invisible_on),
        Item::new("Invisible OFF", invisible_off),
        Item::new("Collision OFF", collision_off),
        Item::new("Collision ON", collision_on),
        Item::new("Freeze player ON", freeze_on),
        Item::new("Freeze player OFF", freeze_off),
        Item::new("Super jump ON", super_jump_on),
        Item::new("Super jump OFF", super_jump_off),
        Item::new("Run speed UP", run_speed_up),
        Item::new("Run speed NORMAL", run_speed_normal),
        Item::new("Run speed SLOW", run_speed_slow),
        Item::new("No ragdoll ON", no_ragdoll_on),
        Item::new("No ragdoll OFF", no_ragdoll_off),
        Item::new("Clean player (blood/dirt/wet)", clean_player),
        Item::new("Suicide", suicide),
        Item::new("Ragdoll launch", ragdoll_launch),
    ];
    for (level, label) in WANTED_LABELS.iter().enumerate() {
        v.push(Item::new(*label, move |c: &Ctx| {
            set_wanted_level(c, level as u64)
        }));
    }
    v
}
