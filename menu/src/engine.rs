//! Shared context for menu features: process, player, memory and native invocation.

use crate::game::Game;
use crate::mem;
use crate::native;

pub const PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;
pub const SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
pub const SET_ENTITY_INVINCIBLE: u64 = 0x3BD903475A3C78C9;

pub struct Ctx {
    pub pid: u32,
}

impl Ctx {
    pub fn attach() -> Option<Ctx> {
        let pid = mem::find_pid()?;
        match Game::attach(pid) { Ok(_) => Some(Ctx { pid }), Err(_) => None }
    }

    pub fn game(&self) -> Option<Game> { Game::attach(self.pid).ok() }

    pub fn ped(&self) -> u64 {
        self.game().and_then(|g| g.ped_ptr().ok()).unwrap_or(0)
    }

    pub fn veh(&self) -> u64 {
        self.game().and_then(|g| g.vehicle_ptr().ok()).unwrap_or(0)
    }

    /// Calls a native by hash and returns its raw u64 return value.
    pub fn native(&self, hash: u64, args: &[u64]) -> Result<u64, String> {
        let out = native::call_hash(self.pid, hash, args).map_err(|e| e.to_string())?;
        for line in out.lines() {
            if let Some(v) = line.strip_prefix("KYTY-RETU ") {
                return v.trim().parse::<u64>().map_err(|e| e.to_string());
            }
        }
        Ok(0)
    }

    pub fn native_f32(&self, hash: u64, args: &[u64]) -> Result<f32, String> {
        Ok(f32::from_bits(self.native(hash, args)? as u32))
    }

    pub fn native_int(&self, hash: u64, args: &[u64]) -> Result<i32, String> {
        Ok(self.native(hash, args)? as u32 as i32)
    }

    pub fn native_args(&self, hash: u64, args: &[crate::native::Arg]) -> Result<u64, String> {
        let out = native::call_hash_args(self.pid, hash, args).map_err(|e| e.to_string())?;
        for line in out.lines() {
            if let Some(v) = line.strip_prefix("KYTY-RETU ") {
                return v.trim().parse::<u64>().map_err(|e| e.to_string());
            }
        }
        Ok(0)
    }

    /// Calls a game engine function directly by RVA (e.g. SpawnVehicle 0x5378380).
    pub fn engine_call(&self, rva: u64, args: &[u64]) -> Result<String, String> {
        crate::call::run_engine(self.pid, rva, args).map_err(|e| e.to_string())
    }

    /// Runs many natives in ONE emulator stop (one gdb session for the whole list).
    pub fn native_batch(&self, calls: &[(u64, Vec<u64>)]) -> Result<Vec<u64>, String> {
        let mut specs = Vec::with_capacity(calls.len());
        for (hash, args) in calls {
            let rva = native::handler(*hash)
                .ok_or_else(|| format!("native {hash:#018x} not in table"))?;
            specs.push(native::BatchCall { rva, args: args.clone() });
        }
        native::call_batch(self.pid, &specs).map_err(|e| e.to_string())
    }

    /// Calls a native and returns both 64-bit return slots (entity refs are 128-bit).
    pub fn native_ret2(&self, hash: u64, args: &[u64]) -> Result<[u64; 2], String> {
        let out = native::call_hash(self.pid, hash, args).map_err(|e| e.to_string())?;
        let mut lo: u64 = 0;
        let mut hi: u64 = 0;
        for line in out.lines() {
            if let Some(v) = line.strip_prefix("KYTY-RETU ") {
                lo = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("KYTY-RETU2 ") {
                hi = v.trim().parse().unwrap_or(0);
            }
        }
        Ok([lo, hi])
    }

    /// The player's 128-bit script entity ref (PLAYER_PED_ID), as native entity arguments.
    pub fn ped_ref(&self) -> Result<[u64; 2], String> {
        self.native_ret2(PLAYER_PED_ID, &[])
    }

    /// Calls an entity native: ref occupies two argument slots, then the extra args.
    pub fn native_entity(&self, hash: u64, extra: &[u64]) -> Result<u64, String> {
        let r = self.ped_ref()?;
        let mut args: Vec<u64> = vec![r[0], r[1]];
        args.extend_from_slice(extra);
        self.native(hash, &args)
    }

    pub fn ok(&self, hash: u64, args: &[u64]) -> Result<String, String> {
        self.native(hash, args)?;
        Ok("done".to_string())
    }

    pub fn read_u64(&self, addr: u64) -> Option<u64> { self.game()?.mem.read_u64(addr).ok() }
    pub fn read_u32(&self, addr: u64) -> Option<u32> {
        let mut b = [0u8; 4];
        self.game()?.mem.read_at(addr, &mut b).ok()?;
        Some(u32::from_le_bytes(b))
    }
    pub fn read_f32(&self, addr: u64) -> Option<f32> {
        let mut b = [0u8; 4];
        self.game()?.mem.read_at(addr, &mut b).ok()?;
        Some(f32::from_le_bytes(b))
    }
    pub fn write_bytes(&self, addr: u64, b: &[u8]) -> bool {
        self.game().map(|g| g.mem.write_at(addr, b).is_ok()).unwrap_or(false)
    }
    pub fn write_u32(&self, addr: u64, v: u32) -> bool { self.write_bytes(addr, &v.to_le_bytes()) }
    pub fn write_f32(&self, addr: u64, v: f32) -> bool { self.write_bytes(addr, &v.to_le_bytes()) }

    pub fn pos(&self) -> Option<(f32, f32, f32)> {
        let g = self.game()?;
        let p = g.ped_ptr().ok()?;
        if p == 0 { return None; }
        let pos = g.read_pos(p).ok()?;
        Some((pos.x, pos.y, pos.z))
    }
}

/// One menu entry: a label and what running it does.
pub struct Item {
    pub label: &'static str,
    pub run: Box<dyn Fn(&Ctx) -> Result<String, String>>,
}

impl Item {
    pub fn new<F>(label: &'static str, f: F) -> Item
    where
        F: Fn(&Ctx) -> Result<String, String> + 'static,
    {
        Item { label, run: Box::new(f) }
    }
}

/// Jenkins one-at-a-time hash, as the engine uses for names (weather, models).
pub fn joaat(s: &str) -> u64 {
    let mut h: u32 = 0;
    for b in s.to_ascii_lowercase().bytes() {
        h = h.wrapping_add(b as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h = h.wrapping_add(h << 15);
    h as u64
}
