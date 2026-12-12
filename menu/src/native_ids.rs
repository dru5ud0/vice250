// Native hashes for GTA VI (PPSA38500 01.002.001), from gta6-menu-base NATIVES.md. Verified present in NativeTable.
// name: canonical native name found in the catalogue
//
// 45 constants, one per feature capability; the capability is named in the
// trailing comment. Every hash was grep-verified against
// research/gta6-menu-base/src/NativeTable.h (6472 entries) -- all 45 present.
//
// "cousin" marks a capability whose GTA V native was renamed or dropped in GTA VI:
// the const is the closest surviving native in the same family/namespace, so its
// signature may differ from the GTA V one. Capabilities with no matching native
// at all are listed at the end of the file.
//
// (The hash in the brief's format sample, 0x0010E854B0FA91E5, is TASK_FORCE_MOTION_STATE
//  in this table -- there is no SET_PLAYER_INVINCIBLE native in GTA VI.)

// ---- player / self -------------------------------------------------------

// invincible | god mode | vehicle invincible  (only invincibility native in the table)
pub const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;
// health (Entity, int healthAmount, Entity entityKilledBy, BOOL, BOOL)
pub const SET_ENTITY_HEALTH: u64 = 0x742054EA53D89812;
// armour (cousin; GTA V SET_PED_ARMOUR is gone -- slot-indexed armour, (Ped, float, int))
pub const _SET_PED_ARMOUR_SLOT: u64 = 0xC3357AF4A6E5DEC9;
// wanted level set (Ped player, int level)
pub const SET_PLAYER_WANTED_LEVEL: u64 = 0x88C97E5E37D82C5F;
// wanted level clear (Ped player)
pub const CLEAR_PLAYER_WANTED_LEVEL: u64 = 0x6D738559B1B46693;
// never wanted (disables the wanted level entirely)
pub const _SET_DISABLE_PLAYER_WANTED_LEVEL: u64 = 0xC6E004E4798B2EC7;
// police ignore
pub const SET_POLICE_IGNORE_PLAYER: u64 = 0x3CDC5451252F7504;
// invisible (pass toggle = false)
pub const SET_ENTITY_VISIBLE: u64 = 0x37B27ED0E86B4B03;
// no ragdoll (pass toggle = false)
pub const SET_PED_CAN_RAGDOLL: u64 = 0xA95AB1D54ED7C88F;
// stamina (Ped, float stamina)
pub const RESTORE_PLAYER_STAMINA: u64 = 0x76405DE098A97F2F;
// special ability / focus (Ped player, int)
pub const _SPECIAL_ABILITY_SET_ACTIVATE: u64 = 0xD4EA5753445EBFF9;
// breath (max underwater time)
pub const SET_PED_MAX_TIME_UNDERWATER: u64 = 0xD7261ADD945BD73A;
// clean player (cousin; GTA V CLEAN_PED is gone, this clears the blood damage)
pub const CLEAR_PED_BLOOD_DAMAGE: u64 = 0x5A5BA7E8701DD98A;
// run speed (cousin; no SET_RUN_SPRINT_MULTIPLIER_FOR_PLAYER -- this caps move speed)
pub const SET_PED_MAX_MOVE_BLEND_RATIO: u64 = 0xBD882D146BFE0D2D;

// ---- weapons -------------------------------------------------------------

// give weapon (cousin; GTA V GIVE_WEAPON_TO_PED became the item system, (Ped, Hash, Hash))
pub const _GIVE_ITEM_TO_PED: u64 = 0x338DA2FB7665FB50;
// give ammo (cousin; sets the inventory count for an ammo type, (Ped, Hash ammoType, int))
pub const _SET_INVENTORY_ITEM_COUNT: u64 = 0xEE189281A02E1E0F;
// infinite ammo (Ped, BOOL)
pub const SET_PED_INFINITE_AMMO: u64 = 0xB97496400434A90C;
// parachute (TASK_PARACHUTE gives the item when giveParachuteItem = true)
pub const TASK_PARACHUTE: u64 = 0x68117E542D0E3AC3;

// ---- vehicles ------------------------------------------------------------

// create vehicle
pub const CREATE_VEHICLE: u64 = 0xE964952958DEF7B3;
// delete vehicle
pub const DELETE_VEHICLE: u64 = 0x73B58F071DF56F62;
// repair vehicle | set vehicle fixed (single native: SET_VEHICLE_FIXED)
pub const SET_VEHICLE_FIXED: u64 = 0x562E51A9867EED7D;
// set engine on/off (Vehicle, BOOL value, BOOL instantly, BOOL disableAutoStart)
pub const SET_VEHICLE_ENGINE_ON: u64 = 0x3465D18749B305EB;
// open/close doors (door angle 0..1 does both; SET_VEHICLE_DOOR_OPEN/_SHUT also exist)
pub const SET_VEHICLE_DOOR_CONTROL: u64 = 0x457EB1302A80EF14;
// set vehicle on ground
pub const SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F80AD8D9CCCDA;
// warp ped into vehicle (Ped, Vehicle, int seatIndex)
pub const SET_PED_INTO_VEHICLE: u64 = 0x61E3F9C208A4F29D;
// modify vehicle (cousin; GTA V SET_VEHICLE_MOD is gone, only the mod-kit setter survived)
pub const SET_VEHICLE_MOD_KIT: u64 = 0x3A33F4F946FA55EE;
// vehicle boost (cousin; no SET_VEHICLE_BOOST -- forward speed is the surviving lever)
pub const SET_VEHICLE_FORWARD_SPEED: u64 = 0x60ED09180606D50B;

// ---- world ---------------------------------------------------------------

// set clock time (int hour, int minute, int second, BOOL)
pub const SET_CLOCK_TIME: u64 = 0x04D21127C5AD3A60;
// pause clock
pub const PAUSE_CLOCK: u64 = 0x6D40C881B2E5A6F3;
// set weather (SET_WEATHER_TYPE_NOW_PERSIST, Hash weatherType, ...)
pub const SET_WEATHER_TYPE_NOW_PERSIST: u64 = 0x01F6A4A5A6E8B0E5;
// set time scale (float)
pub const SET_TIME_SCALE: u64 = 0xAF7AB7A9697D509F;
// set wind (float speed)
pub const SET_WIND_SPEED: u64 = 0x23FB56602FF3D27D;
// blackout (cousin; no SET_ARTIFICIAL_LIGHTS_STATE -- this disables the artificial lights)
pub const _DISABLE_FAR_ARTIFICIAL_LIGHTS: u64 = 0x953D811632D7B1D0;
// freeze traffic / density (multiplier 0.0 per frame freezes traffic)
pub const SET_VEHICLE_DENSITY_MULTIPLIER_THIS_FRAME: u64 = 0x03D84ECC9F9C8B14;
// water (cousin; no water-level setter -- override strength on the water quads)
pub const WATER_OVERRIDE_SET_STRENGTH: u64 = 0x4D39395F74FBE457;

// ---- entities / teleport -------------------------------------------------

// set entity coords (Entity, Vector3, BOOL xAxis, BOOL yAxis, BOOL zAxis, BOOL clearArea, float)
pub const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
// set entity heading (Entity, float heading)
pub const SET_ENTITY_HEADING: u64 = 0xBA3B9AE430D463F9;
// get entity coords (Entity, BOOL alive)
pub const GET_ENTITY_COORDS: u64 = 0x6C660BB25792A0F9;
// set entity velocity (Entity, Vector3)
pub const SET_ENTITY_VELOCITY: u64 = 0x91692E90E3664484;
// entity exists (Entity)
pub const DOES_ENTITY_EXIST: u64 = 0xD1F0E9882BD42914;

// ---- player ped / vehicle ids --------------------------------------------

// player ped id
pub const PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;
// player id
pub const PLAYER_ID: u64 = 0x26A8372BB81C7A4F;
// get vehicle ped is in (Ped, BOOL)
pub const GET_VEHICLE_PED_IS_IN: u64 = 0xE5D157829F6B52FE;
// last vehicle ped was in
pub const GET_PLAYERS_LAST_VEHICLE: u64 = 0xF4F4E615D069188D;

// ---- misc ----------------------------------------------------------------

// play sound (catalogue spells it _PLAY_SOUND; (Hash, int))
pub const _PLAY_SOUND: u64 = 0xDBAB40D05DCF1C47;

// ---- capabilities with no matching native in the catalogue ---------------
//
//   super jump            -- no SET_SUPER_JUMP_* / jump-force native anywhere
//   movement clipset      -- only REQUEST_CLIP_SET / HAS_CLIP_SET_LOADED / REMOVE_CLIP_SET,
//                            no SET_PED_MOVEMENT_CLIPSET setter
//   remove all weapons    -- only _REMOVE_ALL_PED_AMMO and _REMOVE_WEAPON_FROM_PED_BY_GUID
//   vehicle number plate  -- only GET_VEHICLE_PLATE_TYPE; no plate-text setter
//   text / notification   -- no THEFEED / text-command / notification native
//   screen fade           -- only IS_SCREEN_FADED_IN / IS_SCREEN_FADED_OUT queries
//
// GTA V's SET_PLAYER_INVINCIBLE does not exist in GTA VI: SET_ENTITY_INVINCIBLE is
// the only invincibility native and covers the player, peds and vehicles.
