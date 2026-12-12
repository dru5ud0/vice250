// GTA VI 01.002.001 player/entity offsets, reverse-engineered from the public
// GTA6-Menu-Base (OnlyMoisties/gta6-menu-base, PS5 01.002.001) and checked against
// the Kyty guest image on this machine.
//
// Guest image base in Kyty: 0x900000000.
//   LocalPlayerPed global : base + 0xDCDBCB0  (uint8_t*)
//   LocalPlayerVeh global : base + 0xDCEBCE0  (uint8_t*)
//   Entity transform      : ent + 0x40  (16 floats; m[12..15] = local x, local y, z, sector)
//   Entity position view  : ent + 0x70  (f32 local x, f32 local y, f32 z, i16 sector x, i16 sector y)
// World position: local + 32 * sector.

use crate::mem::Memory;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

pub const GUEST_BASE: u64 = 0x9000_0000_0;
pub const K_LOCAL_PED: u64 = 0xDCDB_CB0;
pub const K_LOCAL_VEH: u64 = 0xDCEB_CE0;
pub const ENT_MATRIX: u64 = 0x40;
pub const ENT_POS: u64 = 0x70;

#[derive(Clone, Copy, Debug)]
pub struct Pos {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Pos {
    pub fn distance(self, o: Pos) -> f32 {
        let dx = self.x - o.x;
        let dy = self.y - o.y;
        let dz = self.z - o.z;
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

pub struct Game {
    pub mem: Memory,
}

impl Game {
    pub fn attach(pid: u32) -> io::Result<Self> {
        Ok(Self { mem: Memory::attach(pid)? })
    }

    pub fn ped_ptr(&self) -> io::Result<u64> {
        self.mem.read_u64(GUEST_BASE + K_LOCAL_PED)
    }

    pub fn vehicle_ptr(&self) -> io::Result<u64> {
        self.mem.read_u64(GUEST_BASE + K_LOCAL_VEH)
    }

    pub fn read_pos(&self, ent: u64) -> io::Result<Pos> {
        let mut b = [0u8; 16];
        self.mem.read_at(ent + ENT_POS, &mut b)?;
        let lx = f32::from_le_bytes(b[0..4].try_into().unwrap());
        let ly = f32::from_le_bytes(b[4..8].try_into().unwrap());
        let z = f32::from_le_bytes(b[8..12].try_into().unwrap());
        let sx = i16::from_le_bytes(b[12..14].try_into().unwrap());
        let sy = i16::from_le_bytes(b[14..16].try_into().unwrap());
        let p = Pos { x: lx + 32.0 * sx as f32, y: ly + 32.0 * sy as f32, z };
        if !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite() || p.x.abs() > 20000.0 || p.y.abs() > 20000.0 || p.z < -1000.0 || p.z > 10000.0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "entity position is not sane"));
        }
        Ok(p)
    }

    /// The entity the game uses for movement: the player ped, or the current vehicle when the
    /// ped is sitting in it (within 3 m), matching Gta6::CurrentVehicle in the PS5 menu base.
    pub fn movement_entity(&self) -> io::Result<(u64, Pos, bool)> {
        let ped = self.ped_ptr()?;
        if ped == 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "LocalPlayerPed is null"));
        }
        let pp = self.read_pos(ped)?;
        if let Ok(veh) = self.vehicle_ptr() {
            if veh != 0 {
                if let Ok(vp) = self.read_pos(veh) {
                    if vp.distance(pp) < 3.0 {
                        return Ok((veh, vp, true));
                    }
                }
            }
        }
        Ok((ped, pp, false))
    }

    #[allow(dead_code)]
    pub fn teleport(&self, x: f32, y: f32, z: f32) -> io::Result<(Pos, Pos, bool)> {
        let (ent, old, in_vehicle) = self.movement_entity()?;
        let mut mat = [0u8; 64];
        self.mem.read_at(ent + ENT_MATRIX, &mut mat)?;
        let mut m = [0f32; 16];
        for i in 0..16 {
            m[i] = f32::from_le_bytes(mat[i * 4..i * 4 + 4].try_into().unwrap());
        }

        let sx = (x / 32.0) as i32;
        let sy = (y / 32.0) as i32;
        let lx = x - 32.0 * sx as f32;
        let ly = y - 32.0 * sy as f32;

        m[12] = lx;
        m[13] = ly;
        m[14] = z;
        let packed = ((sy as i16 as u16 as u32) << 16) | (sx as i16 as u16 as u32);
        m[15] = f32::from_bits(packed);
        for i in 0..16 {
            mat[i * 4..i * 4 + 4].copy_from_slice(&m[i].to_le_bytes());
        }

        let mut pos = [0u8; 16];
        pos[0..4].copy_from_slice(&lx.to_le_bytes());
        pos[4..8].copy_from_slice(&ly.to_le_bytes());
        pos[8..12].copy_from_slice(&z.to_le_bytes());
        pos[12..14].copy_from_slice(&(sx as i16).to_le_bytes());
        pos[14..16].copy_from_slice(&(sy as i16).to_le_bytes());

        self.save_undo(ent, &mat, &pos)?;
        self.mem.write_at(ent + ENT_MATRIX, &mat)?;
        self.mem.write_at(ent + ENT_POS, &pos)?;

        sleep(Duration::from_millis(30));
        let _ = self.read_pos(ent);
        Ok((old, Pos { x, y, z }, in_vehicle))
    }

    /// Proper teleport: calls the entity's own SetMatrix virtual (offset 0x178) through gdb,
    /// with the game stopped. This is what Gta6::SetPos does inside the game; a raw matrix
    /// write alone is overwritten by the physics/mission scripts.
    pub fn teleport_gdb(&self, x: f32, y: f32, z: f32) -> io::Result<(Pos, bool, String)> {
        let (ent, old, in_vehicle) = self.movement_entity()?;
        let mut mat = [0u8; 64];
        self.mem.read_at(ent + ENT_MATRIX, &mut mat)?;
        let mut pos = [0u8; 16];
        self.mem.read_at(ent + ENT_POS, &mut pos)?;
        self.save_undo(ent, &mat, &pos)?;

        let script = TEMPLATE
            .replace("__ENT__", &format!("{ent:#x}"))
            .replace("__X__", &format!("{x:?}"))
            .replace("__Y__", &format!("{y:?}"))
            .replace("__Z__", &format!("{z:?}"));
        let path = format!("/tmp/gta6menu-tp-{}.gdb", self.mem.pid);
        fs::write(&path, script)?;

        let mut last = String::new();
        for attempt in 0..3 {
            let out = Command::new("timeout")
                .args([
                    "25", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p",
                    &self.mem.pid.to_string(), "-batch", "-x", &path,
                ])
                .output()?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if text.contains("KYTY-OK") {
                let applied = text
                    .lines()
                    .find(|l| l.contains("KYTY-POS"))
                    .unwrap_or("KYTY-POS ?")
                    .trim()
                    .to_string();
                sleep(Duration::from_millis(150));
                return Ok((old, in_vehicle, applied));
            }
            let retry = text.contains("no guest thread");
            last = text;
            if attempt < 2 && retry {
                sleep(Duration::from_millis(300));
                continue;
            }
            break;
        }
        Err(io::Error::other(format!(
            "gdb teleport failed:\n{}",
            tail(&last, 1200)
        )))
    }

    fn undo_path() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".local/share/gta6menu/undo.bin")
    }

    fn save_undo(&self, ent: u64, mat: &[u8; 64], pos: &[u8; 16]) -> io::Result<()> {
        let path = Self::undo_path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut b = Vec::with_capacity(8 + 64 + 16);
        b.extend_from_slice(&ent.to_le_bytes());
        b.extend_from_slice(mat);
        b.extend_from_slice(pos);
        fs::write(path, b)
    }

    pub fn undo(&self) -> io::Result<u64> {
        let path = Self::undo_path();
        let b = fs::read(&path)?;
        if b.len() != 8 + 64 + 16 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad undo file"));
        }
        let ent = u64::from_le_bytes(b[0..8].try_into().unwrap());
        self.mem.write_at(ent + ENT_MATRIX, &b[8..72])?;
        self.mem.write_at(ent + ENT_POS, &b[72..88])?;
        Ok(ent)
    }
}

const TEMPLATE: &str = r#"set pagination off
set confirm off
python
import gdb, struct
inf = gdb.selected_inferior()
for t in inf.threads():
    try:
        t.switch()
        pc = int(gdb.parse_and_eval("$pc"))
    except Exception:
        continue
    if 0x900000000 <= pc < 0x980000000:
        break
else:
    print("KYTY-ERR no guest thread")
    raise SystemExit
ent = __ENT__
tx, ty, tz = __X__, __Y__, __Z__
def rd(a, n):
    return bytes(inf.read_memory(a, n))
def wr(a, b):
    inf.write_memory(a, b)
b = rd(ent + 0x70, 16)
lx, ly, z = struct.unpack('<3f', b[:12])
sx, sy = struct.unpack('<2h', b[12:])
print("KYTY-OLD %.6f %.6f %.6f" % (lx + 32 * sx, ly + 32 * sy, z))
sx = int(tx / 32.0)
sy = int(ty / 32.0)
lx = tx - 32 * sx
ly = ty - 32 * sy
mat = bytearray(rd(ent + 0x40, 64))
struct.pack_into('<f', mat, 48, lx)
struct.pack_into('<f', mat, 52, ly)
struct.pack_into('<f', mat, 56, tz)
struct.pack_into('<I', mat, 60, ((sy & 0xffff) << 16) | (sx & 0xffff))
wr(ent + 0x40, mat)
vt = struct.unpack('<Q', rd(ent, 8))[0]
fn = struct.unpack('<Q', rd(vt + 0x178, 8))[0]
print("KYTY-FN %#x TARGET %.6f %.6f %.6f" % (fn, tx, ty, tz))
gdb.execute("call ((void(*)(void*,void*,int,int,int))%#x)((void*)%#x, (void*)%#x, 1, 1, 0)" % (fn, ent, ent + 0x40))
print("KYTY-MAT", struct.unpack('<4f', rd(ent + 0x40 + 48, 16)))
print("KYTY-POS", struct.unpack('<3f2h', rd(ent + 0x70, 16)))
print("KYTY-OK")
end
"#;

fn tail(s: &str, n: usize) -> String {
    let v: Vec<char> = s.chars().collect();
    let start = v.len().saturating_sub(n);
    v[start..].iter().collect()
}
