//! Engine calls into the running GTA VI (Kyty guest) through gdb.
//! Offsets: OnlyMoisties/gta6-menu-base + a0yark/LeonidaX RAGE9 SDK (PPSA38500 01.002.001),
//! rebased onto Kyty's guest image base 0x900000000  (RVA = PS5 VA - 0x400000).

use std::fs;
use std::io;
use std::process::Command;

pub const GUEST_BASE: u64 = 0x9_0000_0000;
pub const K_LOCAL_PED: u64 = 0x0DCDB_CB0;
pub const K_LOCAL_VEH: u64 = 0x0DCEB_CE0;
pub const K_GAME_CLOCK: u64 = 0x0DCEC_6D0;

pub const K_HEAL_REPAIR: u64 = 0x05377_5C0;
pub const K_WANTED_UP: u64 = 0x05377_AC0;
pub const K_WANTED_DOWN: u64 = 0x05377_D50;
pub const K_SET_WANTED: u64 = 0x053AC_D60;
pub const K_NEXT_WEATHER: u64 = 0x05378_0C0;
pub const K_SET_TIME: u64 = 0x0537A_FD0;
pub const K_VEHICLE_FIX: u64 = 0x080_FEF80;
pub const K_SET_ENTITY_FLAG: u64 = 0x01FD_29E0;
pub const K_HEALTH_RESTORE: u64 = 0x04F0_C3B0;

pub const FLAG_PED_GOD: u32 = 0x021c;
pub const FLAG_VEH_GOD: u32 = 0x01e2;
pub const FLAG_PED_NO_FALL: u32 = 0x0419;

#[derive(Clone, Copy)]
pub enum Act {
    HealRepair,
    WantedUp,
    WantedDown,
    SetWanted(i32),
    NextWeather,
    SetHour(i32),
    RepairVehicle,
    GodPed(bool),
    GodVeh(bool),
    NoFall(bool),
}

fn flag_on(which: &str, flag: u32, on: bool) -> String {
    let glob = if which == "ped" { "0x0DCDBCB0" } else { "0x0DCEBCE0" };
    format!(
        "e = u64(D({glob}))\n    if e == 0:\n        print('KYTY-WARN no {which}')\n    else:\n        gdb.execute('call ((void(*)(void*,unsigned int,int))0x%x)((void*)0x%x,{flag},{v})' % (D(0x1FD29E0), e))",
        v = if on { 1 } else { 0 }
    )
}

fn py_line(a: Act) -> String {
    match a {
        Act::HealRepair => "gdb.execute('call ((void(*)())0x%x)()' % D(0x53775C0))".into(),
        Act::WantedUp => "gdb.execute('call ((void(*)())0x%x)()' % D(0x5377AC0))".into(),
        Act::WantedDown => "gdb.execute('call ((void(*)())0x%x)()' % D(0x5377D50))".into(),
        Act::SetWanted(l) => {
            let l = if l < 0 { 0 } else if l > 6 { 6 } else { l };
            format!("gdb.execute('call ((void(*)(void*,int,int,int,int))0x%x)((void*)0x%x,{l},1,1,1)' % (D(0x53ACD60), ped))")
        }
        Act::NextWeather => "gdb.execute('call ((void(*)())0x%x)()' % D(0x53780C0))".into(),
        Act::SetHour(h) => {
            let h = if h < 0 { 0 } else if h > 23 { 23 } else { h };
            format!("gdb.execute('call ((void(*)(int,int,int))0x%x)({h},0,0)' % D(0x537AFD0))")
        }
        Act::RepairVehicle => "v = u64(D(0x0DCEBCE0))\n    if v == 0:\n        print('KYTY-WARN no vehicle')\n    else:\n        gdb.execute('call ((void(*)(void*))0x%x)((void*)0x%x)' % (D(0x80FEF80), v))".into(),
        Act::GodPed(on) => flag_on("ped", FLAG_PED_GOD, on),
        Act::GodVeh(on) => flag_on("vehicle", FLAG_VEH_GOD, on),
        Act::NoFall(on) => flag_on("ped", FLAG_PED_NO_FALL, on),
    }
}

const PRELUDE: &str = r#"set pagination off
set confirm off
python
import gdb, struct
inf = gdb.selected_inferior()
ok = False
for t in inf.threads():
    try:
        t.switch()
        pc = int(gdb.parse_and_eval('$pc'))
    except Exception:
        continue
    if 0x900000000 <= pc < 0x980000000:
        ok = True
        break
if not ok:
    print('KYTY-ERR no guest thread')
    raise SystemExit
def rd(a, n): return bytes(inf.read_memory(a, n))
def u64(a): return struct.unpack('<Q', rd(a, 8))[0]
B = 0x900000000
def D(off): return B + off
ped = u64(D(0x0DCDBCB0))
print('KYTY-PED %#x' % ped)
"#;

pub fn script(acts: &[Act]) -> String {
    let mut s = String::from(PRELUDE);
    for a in acts {
        s.push_str("try:\n    ");
        s.push_str(&py_line(*a));
        s.push_str("\nexcept Exception as e:\n    print('KYTY-WARN %s' % e)\n");
    }
    s.push_str("print('KYTY-OK')\nend\n");
    s
}

pub fn run(pid: u32, acts: &[Act]) -> io::Result<String> {
    if acts.is_empty() { return Ok(String::new()); }
    let mut last = String::new();
    for attempt in 0..6 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let path = format!("/tmp/gta6menu-call-{pid}-{attempt}.gdb");
        fs::write(&path, script(acts))?;
        let out = Command::new("timeout")
            .args(["40", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p", &pid.to_string(), "-batch", "-x", &path])
            .output()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("KYTY-OK") {
            return Ok(text);
        }
        last = text;
        if !last.contains("no guest thread") {
            break;
        }
    }
    let tail: Vec<&str> = last.lines().rev().take(3).collect();
    Err(io::Error::other(format!("engine call failed: {}", tail.join(" | "))))
}

/// Calls an arbitrary game function (by RVA) with up to 6 u64 arguments, on the guest thread.
pub fn run_engine(pid: u32, rva: u64, args: &[u64]) -> io::Result<String> {
    const GUEST: u64 = 0x9_0000_0000;
    let addr = GUEST + rva;
    let n = args.len().min(6);
    let cast = match n {
        0 => "void(*)()",
        1 => "void(*)(unsigned long long)",
        2 => "void(*)(unsigned long long,unsigned long long)",
        3 => "void(*)(unsigned long long,unsigned long long,unsigned long long)",
        4 => "void(*)(unsigned long long,unsigned long long,unsigned long long,unsigned long long)",
        5 => "void(*)(unsigned long long,unsigned long long,unsigned long long,unsigned long long,unsigned long long)",
        _ => "void(*)(unsigned long long,unsigned long long,unsigned long long,unsigned long long,unsigned long long,unsigned long long)",
    };
    let argv: Vec<String> = args.iter().take(n).map(|v| v.to_string()).collect();
    let mut py = String::new();
    py.push_str("set pagination off\nset confirm off\npython\nimport gdb\n");
    py.push_str("inf = gdb.selected_inferior()\nok = False\nfor t in inf.threads():\n    try:\n        t.switch()\n        pc = int(gdb.parse_and_eval('$pc'))\n    except Exception:\n        continue\n    if 0x900000000 <= pc < 0x980000000:\n        ok = True\n        break\n");
    py.push_str("if not ok:\n    print('KYTY-ERR no guest thread')\n    raise SystemExit\n");
    py.push_str(&format!("try:\n    gdb.execute(\"call (({})0x{:X})({})\")\n", cast, addr, argv.join(",")));
    py.push_str("except Exception as e:\n    print('KYTY-WARN %s' % e)\n");
    py.push_str("print('KYTY-OK')\nend\n");
    let mut last = String::new();
    for attempt in 0..6 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(120)); }
        let path = format!("/tmp/gta6menu-engine-{pid}-{attempt}.gdb");
        fs::write(&path, &py)?;
        let out = Command::new("timeout")
            .args(["40", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p", &pid.to_string(), "-batch", "-x", &path])
            .output()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("KYTY-OK") { return Ok(text); }
        last = text;
        let transient = last.contains("no guest thread") || last.contains("detached") || last.contains("Cannot access memory");
        if !transient { break; }
    }
    Err(io::Error::other(format!("engine call failed: {}", last.lines().rev().take(2).collect::<Vec<_>>().join(" | "))))
}
