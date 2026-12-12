//! Weapons and items features.
//!
//! ABI NOTE: in this game an Entity/Ped argument is a 128-bit script ref that takes
//! TWO argument slots. Every native below takes a Ped/Entity first, so the ref from
//! PLAYER_PED_ID (c.ped_ref()) is pushed as slots 0-1 and the remaining arguments
//! follow. A single raw pointer shifts the whole argument list and the native
//! silently no-ops.
//!
//! Every 64-bit hash below is a native hash and was checked against
//! research/gta6-menu-base/src/NativeTable.h (PPSA38500 01.002.001), the table the
//! engine's Ctx::native resolves through; names/signatures come from NATIVES.md plus
//! the Ghidra signature dump in research/OpenLeonidaLoader/tools/game/native_handlers.tsv.
//!
//! The 32-bit hashes in the item tables are *arguments*, not natives. They are the
//! give-table item ids copied by name out of research/gta6-menu-base/src/ItemNames.h
//! ("Service Pistol", "Shotgun", "Knife", "currency_cash", ...). Native hashes can be
//! machine-checked against NativeTable.h; item ids cannot, so they are called out in
//! the hand-off report.

use crate::engine::{Ctx, Item};

// --- Natives ---------------------------------------------------------------

/// _GIVE_ITEM_TO_PED(Ped ped, Hash item, int amount) - adds one inventory item.
/// Ghidra signature: "Entity ped, Hash item, int p2" (native_handlers.tsv).
const GIVE_ITEM_TO_PED: u64 = 0x338D_A2FB_7665_FB50;

/// SET_PED_INFINITE_AMMO(Ped ped, BOOL toggle).
const SET_PED_INFINITE_AMMO: u64 = 0xB974_9640_0434_A90C;

/// SET_PED_INFINITE_AMMO_CLIP(Ped ped, BOOL toggle) - clip never empties; this is
/// the reference menu's "no reload" toggle.
const SET_PED_INFINITE_AMMO_CLIP: u64 = 0x4943_58BE_0455_E1F9;

/// _REFILL_AMMO_IN_CURRENT_PED_WEAPON(Ped ped) -> BOOL.
const REFILL_AMMO_IN_CURRENT_PED_WEAPON: u64 = 0x543F_AA0B_F5D5_4848;

/// _REMOVE_ALL_PED_AMMO(Ped ped).
const REMOVE_ALL_PED_AMMO: u64 = 0x1434_4DEB_E47C_3F21;

/// _SET_INVENTORY_ITEM_COUNT(Ped ped, Hash item, int count, Hash reason).
/// NATIVES.md lists four arguments; the Ghidra dump only typed three, so the
/// reason hash the reference menu passes on its weapon wipe is included here.
const SET_INVENTORY_ITEM_COUNT: u64 = 0xEE18_9281_A02E_1E0F;

/// Reason hash the reference menu passes as the 4th argument of
/// _SET_INVENTORY_ITEM_COUNT when it wipes a weapon (Lab3.cpp RemoveAllWeapons).
const REMOVE_REASON: u64 = 0x3B8F_078A;

/// SET_CURRENT_PED_WEAPON(Ped ped, Hash weaponHash, BOOL equipNow, int attachPoint,
/// BOOL p4, BOOL p5, int i6).
const SET_CURRENT_PED_WEAPON: u64 = 0xAB68_83F3_5209_6D4D;

/// _GET_PED_CURRENT_HELD_WEAPON(Ped ped) -> Hash.
const GET_PED_CURRENT_HELD_WEAPON: u64 = 0xA8FE_D254_7BDA_3A0F;

/// GET_MAX_AMMO_IN_CLIP(Ped ped, Hash weaponHash) -> int.
const GET_MAX_AMMO_IN_CLIP: u64 = 0x1576_9D05_5C72_3003;

// --- Item ids (arguments; names from ItemNames.h) --------------------------

/// "currency_cash" - the give-table id used by the reference menu's give-cash path.
const ITEM_CURRENCY_CASH: u32 = 0x7C40_7083;

/// "Unarmed" - empty-hands weapon/item id, used to holster after a weapon wipe.
const ITEM_UNARMED: u32 = 0xA271_9263;

/// Parachute gadget item id. Not present in ItemNames.h; taken from the reference
/// menu's kParachute constant (research/gta6-menu-base/src/Lab2.cpp:314).
const ITEM_PARACHUTE: u32 = 0x0287_51E7;

/// Firearms from the give-table catalogue (ItemNames.h names in the comments).
const FIREARM_ITEMS: [u32; 14] = [
    0x8092_94A5, // Pistol (Civilian)
    0xD5DC_4865, // Pistol (Military)
    0x6357_3CFA, // Polymer Pistol
    0x62FD_A717, // Service Pistol
    0x20BE_E50F, // Pistol
    0x7771_0C3E, // Double-Barrel Shotgun
    0x2469_0BAA, // Shotgun
    0x3D2B_5E55, // Shotgun 2
    0x6D9B_B970, // Shotgun 3
    0x785B_75A9, // Sniper Rifle
    0xFE6C_6C73, // Sniper Rifle (Hunter)
    0x681A_F4EE, // Sniper Rifle 2
    0x90B5_D44C, // Carbine Rifle
    0xABAA_B924, // Carbine Rifle 2
];

/// Melee weapons from the give-table catalogue (ItemNames.h names in the comments).
const MELEE_ITEMS: [u32; 22] = [
    0x9F87_0712, // Baseball Bat
    0x42E6_4E68, // Melee Weapon
    0xBCAF_74D3, // Melee Weapon 2
    0x4A59_E501, // Melee Weapon 3
    0x389A_13C6, // Melee Weapon 4
    0xEE65_5336, // Melee Weapon 5
    0x09E1_2A01, // Melee Weapon 6
    0xBCC6_3763, // Melee Weapon 7
    0x8F0F_DE0E, // Melee Weapon 8
    0x1C02_870C, // Melee Weapon 9
    0x2A5C_F9D6, // Melee Weapon (Hunter)
    0xE470_B7AD, // Melee Weapon (Hunter) 2
    0x076D_4FAB, // Melee Weapon 10
    0x74DC_40ED, // Melee Weapon 11
    0xDB21_AC8C, // Knife
    0xA219_CC0B, // Melee Weapon 12
    0xF62F_B3A3, // Melee Weapon 13
    0x3155_643F, // Melee Weapon 14
    0x2895_0C71, // Melee Weapon 15
    0x252A_A32C, // Pool Cue
    0xE5A9_3A13, // Melee Weapon 16
    0x67DC_3FDE, // Melee Weapon 17
];

// --- Menu ------------------------------------------------------------------

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Give all weapons: firearms", give_firearms),
        Item::new("Give all weapons: melee", give_melee),
        Item::new("Give parachute", give_parachute),
        Item::new("Infinite ammo ON", infinite_ammo_on),
        Item::new("Infinite ammo OFF", infinite_ammo_off),
        Item::new("No reload ON", no_reload_on),
        Item::new("No reload OFF", no_reload_off),
        Item::new("Give max ammo (current weapon)", refill_current_weapon),
        Item::new("Remove all weapons", remove_all_weapons),
        Item::new("Explosive bullets ON", explosive_bullets_on),
        Item::new("Explosive bullets OFF", explosive_bullets_off),
        Item::new("One-shot kill ON", one_shot_kill_on),
        Item::new("One-shot kill OFF", one_shot_kill_off),
        Item::new("Give cash ($10,000)", give_cash),
        Item::new("Show current weapon", show_current_weapon),
    ]
}

// --- Helpers ---------------------------------------------------------------

/// PLAYER_PED_ID as the two-slot entity ref every ped native expects. One native
/// call per menu item; the pair is then reused for the whole batch.
fn ped_ref(c: &Ctx) -> Result<[u64; 2], String> {
    let r = c.ped_ref().map_err(|e| format!("no player ped: {e}"))?;
    if r[0] == 0 && r[1] == 0 {
        return Err("no player ped - wait until the game is in gameplay".to_string());
    }
    Ok(r)
}

/// Entity-native argument list: ref in slots 0-1, then the extra arguments.
fn ped_args(r: [u64; 2], extra: &[u64]) -> Vec<u64> {
    let mut args = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    args
}

/// One ped native (ref already resolved) in one emulator stop.
fn ped_call(c: &Ctx, r: [u64; 2], hash: u64, extra: &[u64]) -> Result<u64, String> {
    c.native(hash, &ped_args(r, extra))
}

fn give_item(c: &Ctx, r: [u64; 2], item: u32, amount: u64) -> Result<(), String> {
    ped_call(c, r, GIVE_ITEM_TO_PED, &[item as u64, amount])?;
    Ok(())
}

/// Whole give list in ONE native_batch (one emulator stop after the ref lookup).
fn give_batch(c: &Ctx, list: &[u32], what: &str) -> Result<String, String> {
    let r = ped_ref(c)?;
    let calls: Vec<(u64, Vec<u64>)> = list
        .iter()
        .map(|&item| (GIVE_ITEM_TO_PED, ped_args(r, &[item as u64, 1])))
        .collect();
    let results = c.native_batch(&calls)?;
    if results.len() != calls.len() {
        return Err(format!(
            "{what}: batch returned {} results for {} calls",
            results.len(),
            calls.len()
        ));
    }
    Ok(format!(
        "{what}: {} item gives sent in 1 batch",
        calls.len()
    ))
}

fn set_infinite_ammo(c: &Ctx, on: bool) -> Result<String, String> {
    let r = ped_ref(c)?;
    ped_call(c, r, SET_PED_INFINITE_AMMO, &[on as u64])?;
    Ok(format!("infinite ammo {}", if on { "ON" } else { "OFF" }))
}

fn set_no_reload(c: &Ctx, on: bool) -> Result<String, String> {
    let r = ped_ref(c)?;
    ped_call(c, r, SET_PED_INFINITE_AMMO_CLIP, &[on as u64])?;
    Ok(format!(
        "no reload (infinite clip) {}",
        if on { "ON" } else { "OFF" }
    ))
}

// --- Items -----------------------------------------------------------------

fn give_firearms(c: &Ctx) -> Result<String, String> {
    give_batch(c, &FIREARM_ITEMS, "give all firearms")
}

fn give_melee(c: &Ctx) -> Result<String, String> {
    give_batch(c, &MELEE_ITEMS, "give all melee weapons")
}

fn give_parachute(c: &Ctx) -> Result<String, String> {
    let r = ped_ref(c)?;
    give_item(c, r, ITEM_PARACHUTE, 1)?;
    Ok("parachute item give sent".to_string())
}

fn infinite_ammo_on(c: &Ctx) -> Result<String, String> {
    set_infinite_ammo(c, true)
}

fn infinite_ammo_off(c: &Ctx) -> Result<String, String> {
    set_infinite_ammo(c, false)
}

fn no_reload_on(c: &Ctx) -> Result<String, String> {
    set_no_reload(c, true)
}

fn no_reload_off(c: &Ctx) -> Result<String, String> {
    set_no_reload(c, false)
}

fn refill_current_weapon(c: &Ctx) -> Result<String, String> {
    let r = ped_ref(c)?;
    let filled = ped_call(c, r, REFILL_AMMO_IN_CURRENT_PED_WEAPON, &[])? & 1 != 0;
    if filled {
        Ok("current weapon ammo refilled to max".to_string())
    } else {
        Ok("refill native returned false (no weapon equipped?)".to_string())
    }
}

/// 1 batch / 38 calls: _REMOVE_ALL_PED_AMMO, 36 x _SET_INVENTORY_ITEM_COUNT(item, 0)
/// and a final SET_CURRENT_PED_WEAPON(unarmed).
fn remove_all_weapons(c: &Ctx) -> Result<String, String> {
    let r = ped_ref(c)?;
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::new();
    calls.push((REMOVE_ALL_PED_AMMO, ped_args(r, &[])));
    for &item in FIREARM_ITEMS.iter().chain(MELEE_ITEMS.iter()) {
        calls.push((
            SET_INVENTORY_ITEM_COUNT,
            ped_args(r, &[item as u64, 0, REMOVE_REASON]),
        ));
    }
    calls.push((
        SET_CURRENT_PED_WEAPON,
        ped_args(r, &[ITEM_UNARMED as u64, 1, 0, 0, 0, 0]),
    ));
    let total = calls.len();
    let results = c.native_batch(&calls)?;
    if results.len() != total {
        return Err(format!(
            "remove all weapons: batch returned {} results for {total} calls",
            results.len()
        ));
    }
    Ok(format!(
        "ammo cleared, {} weapon item counts zeroed, unarmed equipped (1 batch / {total} calls)",
        total - 2
    ))
}

fn explosive_bullets_on(_c: &Ctx) -> Result<String, String> {
    Err("no native found: explosive bullets ON (no explosive-ammo toggle in this build's native table)".to_string())
}

fn explosive_bullets_off(_c: &Ctx) -> Result<String, String> {
    Err("no native found: explosive bullets OFF (no explosive-ammo toggle in this build's native table)".to_string())
}

fn one_shot_kill_on(_c: &Ctx) -> Result<String, String> {
    Err("no native found: one-shot kill ON (no player weapon damage or target native in this build's table)".to_string())
}

fn one_shot_kill_off(_c: &Ctx) -> Result<String, String> {
    Err("no native found: one-shot kill OFF (no player weapon damage or target native in this build's table)".to_string())
}

/// Gives currency_cash through the same item-give path the reference menu uses for
/// its cash op; the amount goes in _GIVE_ITEM_TO_PED's third argument.
fn give_cash(c: &Ctx) -> Result<String, String> {
    let r = ped_ref(c)?;
    give_item(c, r, ITEM_CURRENCY_CASH, 10_000)?;
    Ok("+$10,000 cash item give sent".to_string())
}

fn show_current_weapon(c: &Ctx) -> Result<String, String> {
    let r = ped_ref(c)?;
    let weapon = ped_call(c, r, GET_PED_CURRENT_HELD_WEAPON, &[])? as u32;
    if weapon == 0 {
        return Ok("current weapon: none (unarmed)".to_string());
    }
    let max_clip = ped_call(c, r, GET_MAX_AMMO_IN_CLIP, &[weapon as u64])? as u32 as i32;
    Ok(format!(
        "current weapon 0x{weapon:08X}, max clip {max_clip}"
    ))
}
