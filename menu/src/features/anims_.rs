//! Animations / player state: animation tasks that take no dict arguments, the
//! hash-addressed animation-dictionary pipeline, and the stop/reset levers.
//!
//! GTA VI full-body animation playback by dict+clip is NOT possible through
//! this crate's Ctx. The only full-body player native is TASK_PLAY_ANIM
//! (0xB818030E885E113A), typed "Entity entity, Any* args". That second argument
//! is a pointer to a 0xA0-byte parameter block - dict hash at +0x08, clip hash
//! at +0x0C, blend/duration/loop flags after it. The PS5 menu base builds
//! exactly that block (src/AnimPlayer.cpp: s_params+0x08 = dict, +0x0C = clip,
//! +0x14/+0x18 = 1.0f, +0x20/+0x24 = 8.0f, +0x28 = duration, +0x38 = loop,
//! +0x50 = blend) and calls TASK_PLAY_ANIM(pedRef, s_params). The native layer
//! here can pass only u64 argument values (Ctx::native / Ctx::native_batch) and
//! has no guest scratch allocator, so that block cannot be placed in readable
//! guest memory and the five "play <name>" items below return Err instead of
//! guessing. Everything that takes hashes as ordinary arguments is implemented:
//! dict streaming, playback status, stop, and the task natives that need only
//! Ped/number arguments.
//!
//! Animation names come from the game's verified 4,006-entry animation table
//! (research/gta6-menu-base/src/AnimNames.h, same data as assets/anims.txt;
//! PPSA38500 01.002.001). The dict/clip arguments are Jenkins (joaat) hashes of
//! those names: recomputing all 4,006 table entries with crate::engine::joaat
//! reproduces every hash baked into AnimNames.h (0 mismatches), so joaat(name)
//! is the verified hashing convention and is what the items below pass.
//!
//! Every native hash below was grep-verified in
//! research/gta6-menu-base/src/NativeTable.h (6,472 entries) before use;
//! argument lists are from NATIVES.md.

use crate::engine::{joaat, Ctx, Item};

// ---------------------------------------------------------------- natives --

// Animation dictionaries (every animDict argument is a joaat hash).
const DOES_ANIM_DICT_EXIST: u64 = 0xF280EAF2AC80BB34; // (int animDict) -> BOOL
const REQUEST_ANIM_DICT: u64 = 0xCDE06B4B579D5D52; // (int animDict)
const HAS_ANIM_DICT_LOADED: u64 = 0xFF64BF35D8009017; // (int animDict) -> BOOL
const REMOVE_ANIM_DICT: u64 = 0xAC5CC2B9B89CEBAF; // (int animDict)

// Playback status and stop.
const IS_ENTITY_PLAYING_ANIM: u64 = 0x593B6EB7211B62A3; // (Entity, int animDict, int animName, int taskFlag) -> BOOL
const GET_ENTITY_ANIM_CURRENT_TIME: u64 = 0x61D7758C9D8ADFC7; // (Entity, int animDict, int animName) -> float
const STOP_ANIM_TASK: u64 = 0x2BF15FF56800C95E; // (Entity, int animDictionary, int animationName, float blendDelta)
const STOP_ANIM_PLAYBACK: u64 = 0x2DC73A2E11F7366D; // (Entity, int priority, BOOL secondary)
const TASK_PLAY_ANIM: u64 = 0xB818030E885E113A; // (Entity, Any* parameter-block pointer) - unusable here

// Task clearing / reset.
const CLEAR_PED_TASKS: u64 = 0xE9500D321E10C3ED; // (Ped, BOOL p1, BOOL p2)
const CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834CDF67555CB075; // (Ped, BOOL p1, BOOL resetCrouch)
const CLEAR_PED_SECONDARY_TASK: u64 = 0x06DF28F8E8931309; // (Ped)
const CLEAR_FACIAL_IDLE_ANIM_OVERRIDE: u64 = 0xE114E7D08D9DA933; // (Ped)
const TASK_CLEAR_LOOK_AT: u64 = 0x4E646976F07FB0E2; // (Ped)
const SET_PED_CAN_PLAY_AMBIENT_ANIMS: u64 = 0x66DA58F19C8C2ECB; // (Ped, BOOL toggle)
const SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS: u64 = 0xEADAB8BFF14FA7A2; // (Ped, BOOL toggle)
const SET_PED_CAN_PLAY_GESTURE_ANIMS: u64 = 0xCDFA7FDB450DF3AB; // (Ped, BOOL p1, int p2)

// Task animations that take no dict/clip arguments.
const TASK_HANDS_UP: u64 = 0x865806EF0D154CE6; // (Ped, int duration, Ped facingPed, int timeToFacePed, int flags)
const TASK_COWER: u64 = 0x716F71EAC14E0161; // (Ped, int duration, Ped pedToCowerFrom, int p3)
const TASK_DUCK: u64 = 0x679453DC5EB4A040; // (Ped, int p1)
const TASK_JUMP: u64 = 0xFB1F984EF51BF79E; // (Ped, BOOL unused)
const TASK_CLIMB: u64 = 0xBCAEED0E7626033D; // (Ped, BOOL usePlayerLaunchForce)
const TASK_SKY_DIVE: u64 = 0x1AC94F5F9FE8C930; // (Ped, BOOL instant)
const PLAY_PAIN: u64 = 0xFC75A31343651E99; // (Ped, int painId, float p2, BOOL p3, BOOL isNetwork)
const TASK_KNOCKED_OUT: u64 = 0xF5B6A5D706FBD80F; // (Ped, int i1, BOOL permanently)
const TASK_STAND_STILL: u64 = 0x126CE6A66E641EC1; // (Ped, int time)
const TASK_WANDER_STANDARD: u64 = 0xD8B095E444631F88; // (Ped, float heading, int flags)
const TASK_ACHIEVE_HEADING: u64 = 0x6780E0C26C46C5C8; // (Ped, float heading, int timeout)
const TASK_PAUSE: u64 = 0x4F356FBD18C5D992; // (Ped, int ms)
const TASK_USE_NEAREST_SCENARIO_TO_COORD: u64 = 0x9991D4F1CDD40215; // (Ped, Vector3 coords, float distance, int duration, BOOL p6, BOOL p7, BOOL p8, BOOL p9)

// ----------------------------------------------- verified animation data --

/// One dict/clip pair from the game's 4,006-entry animation table. The hashes
/// in the comments are the values baked into AnimNames.h for these exact names
/// (crate::engine::joaat reproduces them; 4,006/4,006 checked).
#[derive(Clone, Copy)]
struct AnimRef {
    label: &'static str,
    dict: &'static str,
    clip: &'static str,
}

impl AnimRef {
    fn dict_hash(&self) -> u64 {
        joaat(self.dict)
    }

    fn clip_hash(&self) -> u64 {
        joaat(self.clip)
    }
}

// "Emotes & gestures" category.
const WAVE: AnimRef = AnimRef {
    label: "wave",
    dict: "gameplay@gestures@amb@male@common@silent@standing@rt", // 0xD63062C6
    clip: "mst_ang_wave_fronthigh_r_b_001",                       // 0x1FAB7815
};

// "Dances" category (male rock dance base pose).
const DANCE: AnimRef = AnimRef {
    label: "dance",
    dict: "ambient@scenarios@lean@bar@front@dance@rock@med@male_a@average@base", // 0x4820DC7E
    clip: "base",                                                                // 0x44E21C90
};

// "Sitting" category (male sitting base pose).
const SIT: AnimRef = AnimRef {
    label: "sit",
    dict: "ambient@scenarios@beachchair@sit@center@front@male_a@base", // 0x8626A346
    clip: "base",                                                      // 0x44E21C90
};

// "Fitness / sport" category (ground push-ups).
const PUSHUPS: AnimRef = AnimRef {
    label: "push-ups",
    dict: "ambient@scenarios@kneel@pushups@ground@male_a@average@base", // 0x02957F12
    clip: "base",                                                       // 0x44E21C90
};

const REQUESTED: [AnimRef; 4] = [WAVE, DANCE, SIT, PUSHUPS];

// ---------------------------------------------------------------- packing --

fn f32_bits(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Vector3 argument: slot 0 packs x and y, slot 1 packs z.
fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [f32_bits(x) | (f32_bits(y) << 32), f32_bits(z)]
}

fn check_ref(r: [u64; 2]) -> Result<[u64; 2], String> {
    if r[0] == 0 && r[1] == 0 {
        return Err("player ped ref is null (player not spawned yet)".to_string());
    }
    Ok(r)
}

/// Calls one Ped native: the 128-bit entity ref fills the first two arg slots.
fn ped_call(c: &Ctx, hash: u64, extra: &[u64]) -> Result<u64, String> {
    let r = check_ref(c.ped_ref()?)?;
    let mut args = Vec::with_capacity(2 + extra.len());
    args.push(r[0]);
    args.push(r[1]);
    args.extend_from_slice(extra);
    c.native(hash, &args)
}

/// Runs many Ped natives in ONE emulator stop; the ref is fetched separately,
/// so N ped natives cost two gdb sessions total.
fn ped_batch(c: &Ctx, calls: &[(u64, Vec<u64>)]) -> Result<Vec<u64>, String> {
    let r = check_ref(c.ped_ref()?)?;
    let mut list: Vec<(u64, Vec<u64>)> = Vec::with_capacity(calls.len());
    for (hash, extra) in calls {
        let mut args = Vec::with_capacity(2 + extra.len());
        args.push(r[0]);
        args.push(r[1]);
        args.extend_from_slice(extra);
        list.push((*hash, args));
    }
    c.native_batch(&list)
}

// ------------------------------------------------- animation task items --

fn hands_up(c: &Ctx) -> Result<String, String> {
    let r = check_ref(c.ped_ref()?)?;
    // facingPed: a null 128-bit ref is untested in this build, so pass the
    // player's own ref and let the native ignore the facing target.
    c.native(TASK_HANDS_UP, &[r[0], r[1], 10_000, r[0], r[1], 0, 0])?;
    Ok("hands-up (surrender) task started for 10 s".to_string())
}

fn cower(c: &Ctx) -> Result<String, String> {
    let r = check_ref(c.ped_ref()?)?;
    c.native(TASK_COWER, &[r[0], r[1], 10_000, r[0], r[1], 0])?;
    Ok("cower task started for 10 s".to_string())
}

fn duck(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_DUCK, &[1])?;
    Ok("duck task started".to_string())
}

fn jump(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_JUMP, &[0])?;
    Ok("jump task started".to_string())
}

fn climb(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_CLIMB, &[1])?;
    Ok("climb task started".to_string())
}

fn sky_dive(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_SKY_DIVE, &[0])?;
    Ok("sky-dive task started".to_string())
}

fn pain(c: &Ctx) -> Result<String, String> {
    ped_call(c, PLAY_PAIN, &[1, f32_bits(0.0), 0, 0])?;
    Ok("pain reaction started".to_string())
}

fn knocked_out(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_KNOCKED_OUT, &[5_000, 0])?;
    Ok("knocked-out task started (temporary)".to_string())
}

fn stand_still(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_STAND_STILL, &[5_000])?;
    Ok("standing still for 5 s".to_string())
}

fn wander(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_WANDER_STANDARD, &[f32_bits(0.0), 0])?;
    Ok("wander task started".to_string())
}

fn pause_task(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_PAUSE, &[1_000])?;
    Ok("current task paused for 1 s".to_string())
}

fn face_north(c: &Ctx) -> Result<String, String> {
    ped_call(c, TASK_ACHIEVE_HEADING, &[f32_bits(0.0), 1_000])?;
    Ok("turning to heading 0 (north)".to_string())
}

/// Hash-native animation trigger with no dict name: sends the ped to the
/// nearest ambient scenario point, which plays that scenario's animation.
fn use_nearest_scenario(c: &Ctx) -> Result<String, String> {
    let (x, y, z) = c.pos().ok_or("player position unavailable")?;
    let r = check_ref(c.ped_ref()?)?;
    let v = vec3(x, y, z);
    c.native(
        TASK_USE_NEAREST_SCENARIO_TO_COORD,
        &[r[0], r[1], v[0], v[1], f32_bits(10.0), 0, 0, 0, 0, 0],
    )?;
    Ok(format!(
        "walking to nearest scenario point within 10 m of {x:.1}, {y:.1}, {z:.1}"
    ))
}

// -------------------------------------------------- stop / reset / state --

fn stop_current_animation(c: &Ctx) -> Result<String, String> {
    let mut calls: Vec<(u64, Vec<u64>)> = vec![
        (STOP_ANIM_PLAYBACK, vec![0, 0]),
        (STOP_ANIM_PLAYBACK, vec![1, 1]),
        (CLEAR_PED_SECONDARY_TASK, vec![]),
    ];
    for a in REQUESTED.iter() {
        calls.push((
            STOP_ANIM_TASK,
            vec![a.dict_hash(), a.clip_hash(), f32_bits(8.0)],
        ));
    }
    ped_batch(c, &calls)?;
    Ok("anim playback stopped (full body, upper body, secondary task, known clips)".to_string())
}

fn unstick(c: &Ctx) -> Result<String, String> {
    ped_batch(
        c,
        &[
            (CLEAR_PED_TASKS, vec![0, 1]),
            (CLEAR_PED_TASKS_IMMEDIATELY, vec![0, 1]),
            (CLEAR_PED_SECONDARY_TASK, vec![]),
            (STOP_ANIM_PLAYBACK, vec![0, 0]),
        ],
    )?;
    Ok("tasks cleared immediately (player unstick)".to_string())
}

fn reset_player_state(c: &Ctx) -> Result<String, String> {
    ped_batch(
        c,
        &[
            (CLEAR_PED_TASKS, vec![0, 1]),
            (CLEAR_PED_SECONDARY_TASK, vec![]),
            (STOP_ANIM_PLAYBACK, vec![0, 0]),
            (STOP_ANIM_PLAYBACK, vec![1, 1]),
            (TASK_CLEAR_LOOK_AT, vec![]),
            (CLEAR_FACIAL_IDLE_ANIM_OVERRIDE, vec![]),
            (SET_PED_CAN_PLAY_AMBIENT_ANIMS, vec![1]),
            (SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS, vec![1]),
            (SET_PED_CAN_PLAY_GESTURE_ANIMS, vec![1, 0]),
        ],
    )?;
    let dict_calls: Vec<(u64, Vec<u64>)> = REQUESTED
        .iter()
        .map(|a| (REMOVE_ANIM_DICT, vec![a.dict_hash()]))
        .collect();
    c.native_batch(&dict_calls)?;
    Ok(
        "state reset: tasks/anim/look-at/facial idle cleared, ambient anims on, dicts unloaded"
            .to_string(),
    )
}

fn clear_look_at(c: &Ctx) -> Result<String, String> {
    ped_batch(
        c,
        &[
            (TASK_CLEAR_LOOK_AT, vec![]),
            (CLEAR_FACIAL_IDLE_ANIM_OVERRIDE, vec![]),
        ],
    )?;
    Ok("look-at task and facial idle override cleared".to_string())
}

fn ambient_anims(c: &Ctx, on: bool) -> Result<String, String> {
    let v: u64 = if on { 1 } else { 0 };
    ped_batch(
        c,
        &[
            (SET_PED_CAN_PLAY_AMBIENT_ANIMS, vec![v]),
            (SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS, vec![v]),
            (SET_PED_CAN_PLAY_GESTURE_ANIMS, vec![v, 0]),
        ],
    )?;
    if on {
        Ok("ambient/gesture animations enabled".to_string())
    } else {
        Ok("ambient/gesture animations blocked".to_string())
    }
}

// --------------------------------------------- dict pipeline and probe --

fn request_dicts(c: &Ctx) -> Result<String, String> {
    let calls: Vec<(u64, Vec<u64>)> = REQUESTED
        .iter()
        .map(|a| (REQUEST_ANIM_DICT, vec![a.dict_hash()]))
        .collect();
    c.native_batch(&calls)?;
    Ok("requested 4 animation dicts (async streaming; run the probe item)".to_string())
}

fn unload_dicts(c: &Ctx) -> Result<String, String> {
    let calls: Vec<(u64, Vec<u64>)> = REQUESTED
        .iter()
        .map(|a| (REMOVE_ANIM_DICT, vec![a.dict_hash()]))
        .collect();
    c.native_batch(&calls)?;
    Ok("unloaded the 4 requested animation dicts".to_string())
}

/// Read-only: one emulator stop probes every requested dict/clip.
fn probe_dicts(c: &Ctx) -> Result<String, String> {
    let r = check_ref(c.ped_ref()?)?;
    let mut calls: Vec<(u64, Vec<u64>)> = Vec::with_capacity(REQUESTED.len() * 4);
    for a in REQUESTED.iter() {
        let dh = a.dict_hash();
        let ch = a.clip_hash();
        calls.push((DOES_ANIM_DICT_EXIST, vec![dh]));
        calls.push((HAS_ANIM_DICT_LOADED, vec![dh]));
        calls.push((IS_ENTITY_PLAYING_ANIM, vec![r[0], r[1], dh, ch, 3]));
        calls.push((GET_ENTITY_ANIM_CURRENT_TIME, vec![r[0], r[1], dh, ch]));
    }
    let ret = c.native_batch(&calls)?;
    let mut lines = String::new();
    for (i, a) in REQUESTED.iter().enumerate() {
        let at = |n: usize| ret.get(i * 4 + n).copied().unwrap_or(0);
        let time = f32::from_bits(at(3) as u32);
        lines.push_str(&format!(
            "\n{}: dict {:#010x} clip {:#010x} exists={} loaded={} playing={} time={:.2}",
            a.label,
            a.dict_hash(),
            a.clip_hash(),
            at(0) & 1,
            at(1) & 1,
            at(2) & 1,
            time
        ));
    }
    Ok(format!(
        "animation dict probe (read-only, one emulator stop):{lines}"
    ))
}

// -------------------------------------- unsupported: play by dict+clip --

fn play_unavailable(anim: AnimRef) -> Result<String, String> {
    Err(format!(
        "no native found: play {} - TASK_PLAY_ANIM {TASK_PLAY_ANIM:#018x} takes \
         (Entity, pointer to a 0xA0-byte parameter block) and Ctx cannot pass a \
         guest pointer; verified clip dict {:#010x} ({}) clip {:#010x} ({})",
        anim.label,
        anim.dict_hash(),
        anim.dict,
        anim.clip_hash(),
        anim.clip
    ))
}

fn play_salute(_c: &Ctx) -> Result<String, String> {
    Err(
        "no native found: play salute - the verified 4,006-entry animation table has \
         no salute/military/guard clip, and TASK_PLAY_ANIM needs a parameter-block \
         pointer Ctx cannot pass"
            .to_string(),
    )
}

// ------------------------------------------------------------- catalogue --

/// (name, hash, argument list from NATIVES.md) - checked against the runtime
/// native table by the audit item, so a build mismatch is visible.
const AUDIT: [(&str, u64, &str); 30] = [
    (
        "TASK_PLAY_ANIM",
        TASK_PLAY_ANIM,
        "Entity, Any* param-block pointer",
    ),
    (
        "STOP_ANIM_PLAYBACK",
        STOP_ANIM_PLAYBACK,
        "Entity, int priority, BOOL secondary",
    ),
    (
        "STOP_ANIM_TASK",
        STOP_ANIM_TASK,
        "Entity, int animDictionary, int animationName, float blendDelta",
    ),
    (
        "IS_ENTITY_PLAYING_ANIM",
        IS_ENTITY_PLAYING_ANIM,
        "Entity, int animDict, int animName, int taskFlag -> BOOL",
    ),
    (
        "GET_ENTITY_ANIM_CURRENT_TIME",
        GET_ENTITY_ANIM_CURRENT_TIME,
        "Entity, int animDict, int animName -> float",
    ),
    (
        "DOES_ANIM_DICT_EXIST",
        DOES_ANIM_DICT_EXIST,
        "int animDict -> BOOL",
    ),
    ("REQUEST_ANIM_DICT", REQUEST_ANIM_DICT, "int animDict"),
    (
        "HAS_ANIM_DICT_LOADED",
        HAS_ANIM_DICT_LOADED,
        "int animDict -> BOOL",
    ),
    ("REMOVE_ANIM_DICT", REMOVE_ANIM_DICT, "int animDict"),
    ("CLEAR_PED_TASKS", CLEAR_PED_TASKS, "Ped, BOOL p1, BOOL p2"),
    (
        "CLEAR_PED_TASKS_IMMEDIATELY",
        CLEAR_PED_TASKS_IMMEDIATELY,
        "Ped, BOOL p1, BOOL resetCrouch",
    ),
    ("CLEAR_PED_SECONDARY_TASK", CLEAR_PED_SECONDARY_TASK, "Ped"),
    (
        "CLEAR_FACIAL_IDLE_ANIM_OVERRIDE",
        CLEAR_FACIAL_IDLE_ANIM_OVERRIDE,
        "Ped",
    ),
    ("TASK_CLEAR_LOOK_AT", TASK_CLEAR_LOOK_AT, "Ped"),
    (
        "SET_PED_CAN_PLAY_AMBIENT_ANIMS",
        SET_PED_CAN_PLAY_AMBIENT_ANIMS,
        "Ped, BOOL toggle",
    ),
    (
        "SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS",
        SET_PED_CAN_PLAY_AMBIENT_BASE_ANIMS,
        "Ped, BOOL toggle",
    ),
    (
        "SET_PED_CAN_PLAY_GESTURE_ANIMS",
        SET_PED_CAN_PLAY_GESTURE_ANIMS,
        "Ped, BOOL p1, int p2",
    ),
    (
        "TASK_HANDS_UP",
        TASK_HANDS_UP,
        "Ped, int duration, Ped facingPed, int timeToFacePed, int flags",
    ),
    (
        "TASK_COWER",
        TASK_COWER,
        "Ped, int duration, Ped pedToCowerFrom, int p3",
    ),
    ("TASK_DUCK", TASK_DUCK, "Ped, int p1"),
    ("TASK_JUMP", TASK_JUMP, "Ped, BOOL unused"),
    ("TASK_CLIMB", TASK_CLIMB, "Ped, BOOL usePlayerLaunchForce"),
    ("TASK_SKY_DIVE", TASK_SKY_DIVE, "Ped, BOOL instant"),
    (
        "PLAY_PAIN",
        PLAY_PAIN,
        "Ped, int painId, float p2, BOOL p3, BOOL isNetwork",
    ),
    (
        "TASK_KNOCKED_OUT",
        TASK_KNOCKED_OUT,
        "Ped, int i1, BOOL permanently",
    ),
    ("TASK_STAND_STILL", TASK_STAND_STILL, "Ped, int time"),
    (
        "TASK_WANDER_STANDARD",
        TASK_WANDER_STANDARD,
        "Ped, float heading, int flags",
    ),
    (
        "TASK_ACHIEVE_HEADING",
        TASK_ACHIEVE_HEADING,
        "Ped, float heading, int timeout",
    ),
    ("TASK_PAUSE", TASK_PAUSE, "Ped, int ms"),
    (
        "TASK_USE_NEAREST_SCENARIO_TO_COORD",
        TASK_USE_NEAREST_SCENARIO_TO_COORD,
        "Ped, Vector3 coords, float distance, int duration, BOOL p6..p9",
    ),
];

fn audit_animation_natives(_c: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    let mut callable = 0usize;
    for (name, hash, args) in AUDIT {
        let ok = crate::native::handler(hash).is_some();
        if ok {
            callable += 1;
        }
        out.push_str(&format!(
            "\n{hash:#018x} {name} ({args}): {}",
            if ok {
                "callable"
            } else {
                "NOT in runtime native table"
            }
        ));
    }
    Ok(format!(
        "animation natives found in the catalogue: {callable}/{} callable by hash:{out}",
        AUDIT.len()
    ))
}

// ----------------------------------------------------------------- items --

pub fn items() -> Vec<Item> {
    vec![
        Item::new("Anim: hands up (surrender)", hands_up),
        Item::new("Anim: cower", cower),
        Item::new("Anim: duck", duck),
        Item::new("Anim: jump", jump),
        Item::new("Anim: climb", climb),
        Item::new("Anim: sky dive", sky_dive),
        Item::new("Anim: pain reaction", pain),
        Item::new("Anim: knocked out", knocked_out),
        Item::new("Anim: stand still (5 s)", stand_still),
        Item::new("Anim: wander", wander),
        Item::new("Anim: face north", face_north),
        Item::new("Anim: pause task (1 s)", pause_task),
        Item::new("Anim: use nearest scenario point", use_nearest_scenario),
        Item::new("Anim: stop current animation", stop_current_animation),
        Item::new("Anim: unstick (clear tasks now)", unstick),
        Item::new("Player state: reset (tasks/anim/look)", reset_player_state),
        Item::new("Player state: clear look-at + facial idle", clear_look_at),
        Item::new("Player state: ambient/gesture anims ON", |c| {
            ambient_anims(c, true)
        }),
        Item::new("Player state: ambient/gesture anims OFF", |c| {
            ambient_anims(c, false)
        }),
        Item::new("Anim dict: request wave/dance/sit/push-ups", request_dicts),
        Item::new("Anim dict: unload wave/dance/sit/push-ups", unload_dicts),
        Item::new("Anim dict: probe (exists/loaded/playing)", probe_dicts),
        Item::new("Anim: play wave (TASK_PLAY_ANIM)", |_c| {
            play_unavailable(WAVE)
        }),
        Item::new("Anim: play dance (TASK_PLAY_ANIM)", |_c| {
            play_unavailable(DANCE)
        }),
        Item::new("Anim: play sit (TASK_PLAY_ANIM)", |_c| {
            play_unavailable(SIT)
        }),
        Item::new("Anim: play push-ups (TASK_PLAY_ANIM)", |_c| {
            play_unavailable(PUSHUPS)
        }),
        Item::new("Anim: play salute (TASK_PLAY_ANIM)", play_salute),
        Item::new("Anim natives: audit (read-only)", audit_animation_natives),
    ]
}
