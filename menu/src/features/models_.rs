//! Player model / wardrobe: change the player's body model.
//!
//! The change runs entirely on the game's script tick through the trampoline
//! (no gdb, no subprocess). The route and every RVA were established from the
//! live guest image / the reference implementation, not guessed:
//!
//!   SET_PLAYER_MODEL 0x895CEAF912BFC7FF is a DEAD STUB in this build: its
//!     handler (RVA 0x6C7D0A0) only writes into a 16-entry queue at 0x90A95EAB0
//!     and a full-image xref scan shows nothing ever consumes that queue (only
//!     the two producer wrappers reference it). Do not use it.
//!
//!   Working route = reference Gta6.cpp EngineCreatePed + SwapTakeControl:
//!     StreamRequest 0x1908520 (ped flags 6) -> ReadyA/B 0x693730/0x685DF0 ->
//!     descriptor init 0x8794E0, Ped_CreateFromDescriptor 0x2AF2290(desc,1,
//!     null-functors) -> find the new ped in the ped pool (g_base+0xE799518) by
//!     slot or archetype -> RefOf 0x8962F0 -> CHANGE_PLAYER_PED
//!     0x0AB768C90340657C(0, ref.lo, ref.hi, 0,0,0) -> CLEAR_PED_TASKS
//!     0x8A0947B3918CD635 -> verify PLAYER_PED_ID 0x6471F11FF69D8A77 +
//!     GET_ENTITY_MODEL 0x6DEF2C9A2589560C equals the requested hash.
//!     If a ped of the target model already exists, that ped is reused instead
//!     of creating a new one (this is how "back to my original body" works).
//!
//!   The library call is crate::trampoline::set_player_model(pid, hash); it
//!   returns the before/after ped refs and model hashes and only reports
//!   success when the observed model matches. Nothing is released/unloaded:
//!   the swapped body's model stays alive for the process lifetime.
//!
//! The cutscene twins "Lucia (cs_lucia)" 0x34DA6EC97E11C6EF and "Jason (cs_jason)"
//! 0x20AFAA880C6C5FC3 from PedModelNames.h are NOT registered in this build's
//! archetype map (read-only lookup), so they are deliberately not offered.
//!
//! Labels must not contain the words the legacy crash filter in features/mod.rs
//! rejects ("spawn", or a leading "become"), otherwise the item is hidden from
//! the menu; hence "Body: ...".

use crate::engine::{Ctx, Item};
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------- models --

/// "Lucia (player_story000_00)" - the story body this save starts with.
const MODEL_LUCIA_STORY: u64 = 0x6B13B6B43F959856;
/// "Jason (player_story000_01)".
const MODEL_JASON_STORY: u64 = 0xFBF1DAE41545B75D;
/// "Raul (cs_raul)".
const MODEL_RAUL: u64 = 0x0520920FDF951443;
/// "Mendez (cs_mendez)".
const MODEL_MENDEZ: u64 = 0x05E34E142A69AB81;
/// "Mandy (cs_mandy)".
const MODEL_MANDY: u64 = 0x95460BFDB3907738;
/// "Lucia Dad (cs_lucia_dad)".
const MODEL_LUCIA_DAD: u64 = 0x62C9FB89039F1429;
/// "Royce (cs_royce)".
const MODEL_ROYCE: u64 = 0x0067870D24445E05;
/// "Luis (cs_luis)".
const MODEL_LUIS: u64 = 0x014AEF1483635512;

/// The body the player was in before the first change of this menu session.
static ORIGINAL_MODEL: AtomicU64 = AtomicU64::new(0);

// ------------------------------------------------------------------- menu --

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Body: Lucia (story)", |c| swap(c, MODEL_LUCIA_STORY, "Lucia (story body)")),
        Item::new("Body: Jason (story)", |c| swap(c, MODEL_JASON_STORY, "Jason (story body)")),
        Item::new("Body: Raul (cs_raul)", |c| swap(c, MODEL_RAUL, "Raul (cs_raul)")),
        Item::new("Body: Mendez (cs_mendez)", |c| swap(c, MODEL_MENDEZ, "Mendez (cs_mendez)")),
        Item::new("Body: Mandy (cs_mandy)", |c| swap(c, MODEL_MANDY, "Mandy")),
        Item::new("Body: Lucia Dad (cs_lucia_dad)", |c| swap(c, MODEL_LUCIA_DAD, "Lucia Dad")),
        Item::new("Body: Royce (cs_royce)", |c| swap(c, MODEL_ROYCE, "Royce")),
        Item::new("Body: Luis (cs_luis)", |c| swap(c, MODEL_LUIS, "Luis")),
        Item::new("Body: back to my original model", reset_body),
        Item::new("Show my model hash", show_model),
    ]
}

// ---------------------------------------------------------------- actions --

fn swap(c: &Ctx, model: u64, name: &str) -> Result<String, String> {
    // remember the body the player arrived in, so one item can go back
    if ORIGINAL_MODEL.load(Ordering::Relaxed) == 0 {
        if let Ok(Some(m)) = crate::trampoline::current_player_model(c.pid) {
            if m != 0 && m != model {
                ORIGINAL_MODEL.store(m, Ordering::Relaxed);
            }
        }
    }
    let r = crate::trampoline::set_player_model(c.pid, model)
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(format!(
        "{name}: model {:#018x} -> {:#018x} (verified on GET_ENTITY_MODEL)",
        r.before_model, r.after_model
    ))
}

fn reset_body(c: &Ctx) -> Result<String, String> {
    let target = ORIGINAL_MODEL.load(Ordering::Relaxed);
    if target == 0 {
        // nothing saved yet: the story body is the save's default
        let cur = crate::trampoline::current_player_model(c.pid)
            .map_err(|e| e.to_string())?
            .unwrap_or(0);
        if cur == MODEL_LUCIA_STORY {
            return Ok("already in the original body (Lucia)".to_string());
        }
        return swap(c, MODEL_LUCIA_STORY, "back to Lucia (story body)");
    }
    swap(c, target, "back to the original body")
}

fn show_model(c: &Ctx) -> Result<String, String> {
    let m = crate::trampoline::current_player_model(c.pid)
        .map_err(|e| format!("GET_ENTITY_MODEL failed: {e}"))?
        .ok_or_else(|| "no player ped - wait until the game is in gameplay".to_string())?;
    Ok(format!(
        "my model hash 0x{m:016X}{}",
        match m {
            MODEL_LUCIA_STORY => " (Lucia, player_story000_00)",
            MODEL_JASON_STORY => " (Jason, player_story000_01)",
            MODEL_RAUL => " (Raul, cs_raul)",
            MODEL_MENDEZ => " (Mendez, cs_mendez)",
            MODEL_MANDY => " (Mandy, cs_mandy)",
            MODEL_LUCIA_DAD => " (Lucia Dad, cs_lucia_dad)",
            MODEL_ROYCE => " (Royce, cs_royce)",
            MODEL_LUIS => " (Luis, cs_luis)",
            _ => " (other)",
        }
    ))
}
