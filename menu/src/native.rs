//! Invoke GTA VI natives on a script thread, the way gta6-menu-base's NativeInvoker does.
//! The emulator is stopped by gdb; we swap the thread's script-thread pointer, build the
//! native CallContext in scratch stack space, and call the handler in-process.

use std::fs;
use std::io;
use std::process::Command;

#[path = "natives_table.rs"]
mod natives_table;

/// Look up a native's handler RVA by its 64-bit hash (table is sorted ascending).
pub fn handler(hash: u64) -> Option<u32> {
    match natives_table::NATIVES.binary_search_by(|e| e.0.cmp(&hash)) {
        Ok(i) => Some(natives_table::NATIVES[i].1),
        Err(_) => None,
    }
}

pub fn count() -> usize { natives_table::NATIVES.len() }

// --------------------------------------------------------------- trampoline --
//
// When the script-tick trampoline is installed, native calls go through it
// instead of spawning gdb per call: no thread poking, no fabricated script
// holder, and the handler runs inside the game's own script tick.

pub type TrampBackend = fn(u32, u32, &[u64]) -> std::io::Result<u128>;

static TRAMP_BACKEND: std::sync::OnceLock<TrampBackend> = std::sync::OnceLock::new();
static TRAMP_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Register the backend (wraps trampoline::request) and switch calls onto it.
pub fn install_trampoline_backend(f: TrampBackend) {
    let _ = TRAMP_BACKEND.set(f);
    TRAMP_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn disable_trampoline() {
    TRAMP_ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
}

pub fn trampoline_enabled() -> bool {
    TRAMP_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

fn try_trampoline(pid: u32, rva: u32, args: &[u64]) -> Option<std::io::Result<String>> {
    if !trampoline_enabled() {
        return None;
    }
    let f = TRAMP_BACKEND.get()?;
    Some(f(pid, rva, args).map(|v| {
        format!("KYTY-RETU {}
KYTY-RETU2 {}
KYTY-OK
", v as u64, (v >> 64) as u64)
    }))
}

pub fn call_hash(pid: u32, hash: u64, args: &[u64]) -> io::Result<String> {
    let h = handler(hash).ok_or_else(|| io::Error::other(format!("native {hash:#018x} not in table")))?;
    call(pid, h, args)
}

pub const GUEST_BASE: u64 = 0x9_0000_0000;
pub const PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;
pub const K_THREAD_MAP: u64 = 0x0E54_6310;
pub const K_THREAD_STATE: u64 = 0x34C;

pub fn script(handler_rva: u32, args: &[u64]) -> String {
    let argv: Vec<String> = args.iter().map(|v| format!("{v}")).collect();
    let nargs = args.len();
    let mut s = String::new();
    s.push_str("set pagination off
set confirm off
python
");
    s.push_str("import gdb, struct
");
    s.push_str("inf = gdb.selected_inferior()
");
    s.push_str("ok = False
");
    s.push_str("for t in inf.threads():
    try:
        t.switch()
        pc = int(gdb.parse_and_eval('$pc'))
    except Exception:
        continue
    if 0x900000000 <= pc < 0x980000000:
        ok = True
        break
");
    s.push_str("if not ok:
    print('KYTY-ERR no guest thread')
    raise SystemExit
");
    s.push_str("def rd(a, n): return bytes(inf.read_memory(a, n))
");
    s.push_str("def wr(a, b): inf.write_memory(a, b)
");
    s.push_str("def u64(a): return struct.unpack('<Q', rd(a, 8))[0]
");
    s.push_str("def u32(a): return struct.unpack('<I', rd(a, 4))[0]
");
    s.push_str("def u8(a): return rd(a, 1)[0]
");
    s.push_str("B = 0x900000000
");
    s.push_str("cap = u32(B + 0x0E546310)
arr = u64(B + 0x0E546318)
st = 0
");
    s.push_str("if 0 < cap <= 65536 and arr:
    for i in range(cap):
        tid = u32(arr + 16*i)
        th = u64(arr + 16*i + 8)
        if tid and th and u8(th + 0x34C) != 7:
            st = th
            break
");
    s.push_str("print('KYTY-ST %#x' % st)
");
    s.push_str("fs = int(gdb.parse_and_eval('$fs_base'))
holder = u64(fs - 384) if fs else 0
old = 0
");
    s.push_str("if holder:
    old = u64(holder + 8)
    if st: wr(holder + 8, struct.pack('<Q', st))
");
    s.push_str("rsp0 = int(gdb.parse_and_eval('$rsp'))
gdb.execute('set $rsp = $rsp - 0x2000')
sc = rsp0 - 0x1C00
");
    s.push_str("argp = sc
retp = sc + 0x100
ctxp = sc + 0x140
");
    s.push_str("wr(argp, bytes(0x100))
wr(retp, bytes(0x20))
");
    s.push_str(&format!("wr(ctxp, struct.pack('<QQiI', argp, retp, {nargs}, 0))
"));
    if !argv.is_empty() {
        s.push_str(&format!("for j, v in enumerate([{}]):
    wr(argp + 8*j, struct.pack('<Q', v))
", argv.join(",")));
    }
    s.push_str(&format!("h = B + 0x{:X}
", handler_rva));
    s.push_str("try:
    gdb.execute('call ((void(*)(void*))%#x)((void*)%#x)' % (h, ctxp))
    print('KYTY-RETU %d' % u64(retp))\n    print('KYTY-RETU2 %d' % u64(retp + 8))
    print('KYTY-RETI %d' % struct.unpack('<i', rd(retp, 4))[0])
    print('KYTY-RETF %r' % struct.unpack('<f', rd(retp, 4))[0])
");
    s.push_str("except Exception as e:
    print('KYTY-WARN %s' % e)
");
    s.push_str("if holder: wr(holder + 8, struct.pack('<Q', old))
");
    s.push_str("gdb.execute('set $rsp = 0x%x' % rsp0)
");
    s.push_str("print('KYTY-OK')
end
");
    s
}

pub fn call(pid: u32, handler_rva: u32, args: &[u64]) -> io::Result<String> {
    if let Some(r) = try_trampoline(pid, handler_rva, args) {
        return r;
    }
    let mut last = String::new();
    for attempt in 0..6 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let path = format!("/tmp/gta6menu-native-{pid}-{attempt}.gdb");
        fs::write(&path, script(handler_rva, args))?;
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
    Err(io::Error::other(format!("native call failed: {}", tail.join(" | "))))
}

/// Native argument: integer/bits, float, or a string written into guest scratch memory.
pub enum Arg {
    U(u64),
    F(f32),
    S(&'static str),
}

pub fn script_args(handler_rva: u32, args: &[Arg]) -> String {
    let mut s = String::new();
    s.push_str("set pagination off\nset confirm off\npython\nimport gdb, struct\n");
    s.push_str("inf = gdb.selected_inferior()\nok = False\nfor t in inf.threads():\n    try:\n        t.switch()\n        pc = int(gdb.parse_and_eval('$pc'))\n    except Exception:\n        continue\n    if 0x900000000 <= pc < 0x980000000:\n        ok = True\n        break\n");
    s.push_str("if not ok:\n    print('KYTY-ERR no guest thread')\n    raise SystemExit\n");
    s.push_str("def rd(a, n): return bytes(inf.read_memory(a, n))\n");
    s.push_str("def wr(a, b): inf.write_memory(a, b)\n");
    s.push_str("def u64(a): return struct.unpack('<Q', rd(a, 8))[0]\n");
    s.push_str("def u32(a): return struct.unpack('<I', rd(a, 4))[0]\n");
    s.push_str("def u8(a): return rd(a, 1)[0]\n");
    s.push_str("B = 0x900000000\n");
    s.push_str("cap = u32(B + 0x0E546310)\narr = u64(B + 0x0E546318)\nst = 0\n");
    s.push_str("if 0 < cap <= 65536 and arr:\n    for i in range(cap):\n        tid = u32(arr + 16*i)\n        th = u64(arr + 16*i + 8)\n        if tid and th and u8(th + 0x34C) != 7:\n            st = th\n            break\n");
    s.push_str("print('KYTY-ST %#x' % st)\n");
    s.push_str("fs = int(gdb.parse_and_eval('$fs_base'))\nholder = u64(fs - 384) if fs else 0\nold = 0\n");
    s.push_str("if holder:\n    old = u64(holder + 8)\n    if st: wr(holder + 8, struct.pack('<Q', st))\n");
    s.push_str("rsp0 = int(gdb.parse_and_eval('$rsp'))\ngdb.execute('set $rsp = $rsp - 0x2000')\nsc = rsp0 - 0x1C00\n");
    s.push_str("argp = sc\nretp = sc + 0x100\nctxp = sc + 0x140\n");
    s.push_str("wr(argp, bytes(0x100))\nwr(retp, bytes(0x20))\n");
    s.push_str(&format!("wr(ctxp, struct.pack('<QQiI', argp, retp, {}, 0))\n", args.len()));
    let mut str_off: u64 = 0x200;
    for (i, a) in args.iter().enumerate() {
        match a {
            Arg::U(v) => s.push_str(&format!("wr(argp + {}, struct.pack('<Q', {}))\n", i * 8, v)),
            Arg::F(v) => s.push_str(&format!("wr(argp + {}, struct.pack('<I', {}))\n", i * 8, v.to_bits())),
            Arg::S(t) => {
                let bytes = format!("{:?}", t.as_bytes());
                s.push_str(&format!("wr(sc + 0x{:X}, {})\n", str_off, bytes));
                s.push_str(&format!("wr(argp + {}, struct.pack('<Q', sc + 0x{:X}))\n", i * 8, str_off));
                str_off += ((t.len() as u64 + 1 + 7) / 8) * 8;
            }
        }
    }
    s.push_str(&format!("h = B + 0x{:X}\n", handler_rva));
    s.push_str("try:\n    gdb.execute('call ((void(*)(void*))%#x)((void*)%#x)' % (h, ctxp))\n    print('KYTY-RETU %d' % u64(retp))\n    print('KYTY-RETU2 %d' % u64(retp + 8))\n    print('KYTY-RETI %d' % struct.unpack('<i', rd(retp, 4))[0])\n    print('KYTY-RETU2 %d' % u64(retp + 8))\nexcept Exception as e:\n    print('KYTY-WARN %s' % e)\n");
    s.push_str("try:\n    if holder: wr(holder + 8, struct.pack('<Q', old))\n    gdb.execute('set $rsp = 0x%x' % rsp0)\nexcept Exception as e:\n    print('KYTY-WARN cleanup %s' % e)\n");
    s.push_str("print('KYTY-OK')\nend\n");
    s
}

pub fn call_args(pid: u32, handler_rva: u32, args: &[Arg]) -> io::Result<String> {
    // numeric args can go through the script-tick trampoline (string args cannot)
    let mut vals: Vec<u64> = Vec::with_capacity(args.len());
    let mut numeric = true;
    for a in args {
        match a {
            Arg::U(v) => vals.push(*v),
            Arg::F(v) => vals.push(v.to_bits() as u64),
            Arg::S(_) => { numeric = false; break; }
        }
    }
    if numeric {
        if let Some(r) = try_trampoline(pid, handler_rva, &vals) {
            return r;
        }
    }
    let mut last = String::new();
    for attempt in 0..6 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(120)); }
        let path = format!("/tmp/gta6menu-native-args-{pid}-{attempt}.gdb");
        fs::write(&path, script_args(handler_rva, args))?;
        let out = Command::new("timeout")
            .args(["40", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p", &pid.to_string(), "-batch", "-x", &path])
            .output()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("KYTY-OK") || text.contains("KYTY-RETU ") { return Ok(text); }
        last = text;
        let transient = last.contains("no guest thread") || last.contains("detached") || last.contains("Cannot access memory") || last.contains("Couldn't get registers") || last.contains("not being run") || last.contains("Couldn't write extended state");
        if !transient { break; }
    }
    let tail: Vec<&str> = last.lines().rev().take(3).collect();
    Err(io::Error::other(format!("native call failed: {}", tail.join(" | "))))
}

pub fn call_hash_args(pid: u32, hash: u64, args: &[Arg]) -> io::Result<String> {
    let h = handler(hash).ok_or_else(|| io::Error::other(format!("native {hash:#018x} not in table")))?;
    call_args(pid, h, args)
}

/// Calls an entity native: the player's 128-bit ref fills two slots, then extra args.
pub fn call_entity(pid: u32, hash: u64, extra: &[u64]) -> io::Result<String> {
    let out = call_hash(pid, PLAYER_PED_ID, &[])?;
    let mut lo = 0u64;
    let mut hi = 0u64;
    for line in out.lines() {
        if let Some(v) = line.strip_prefix("KYTY-RETU ") {
            lo = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("KYTY-RETU2 ") {
            hi = v.trim().parse().unwrap_or(0);
        }
    }
    let mut args = vec![lo, hi];
    args.extend_from_slice(extra);
    call_hash(pid, hash, &args)
}

/// One native invocation inside a batch: (handler RVA, args).
pub struct BatchCall {
    pub rva: u32,
    pub args: Vec<u64>,
}

fn batch_python(calls: &[BatchCall]) -> String {
    let mut s = String::new();
    s.push_str("set pagination off\nset confirm off\npython\nimport gdb, struct\n");
    s.push_str("inf = gdb.selected_inferior()\nok = False\nfor t in inf.threads():\n    try:\n        t.switch()\n        pc = int(gdb.parse_and_eval('$pc'))\n    except Exception:\n        continue\n    if 0x900000000 <= pc < 0x980000000:\n        ok = True\n        break\n");
    s.push_str("if not ok:\n    print('KYTY-ERR no guest thread')\n    raise SystemExit\n");
    s.push_str("def rd(a, n): return bytes(inf.read_memory(a, n))\n");
    s.push_str("def wr(a, b): inf.write_memory(a, b)\n");
    s.push_str("def u64(a): return struct.unpack('<Q', rd(a, 8))[0]\n");
    s.push_str("def u32(a): return struct.unpack('<I', rd(a, 4))[0]\n");
    s.push_str("def u8(a): return rd(a, 1)[0]\n");
    s.push_str("B = 0x900000000\n");
    s.push_str("cap = u32(B + 0x0E546310)\narr = u64(B + 0x0E546318)\nst = 0\n");
    s.push_str("if 0 < cap <= 65536 and arr:\n    for i in range(cap):\n        tid = u32(arr + 16*i)\n        th = u64(arr + 16*i + 8)\n        if tid and th and u8(th + 0x34C) != 7:\n            st = th\n            break\n");
    s.push_str("fs = int(gdb.parse_and_eval('$fs_base'))\nholder = u64(fs - 384) if fs else 0\nold = 0\n");
    s.push_str("if holder:\n    old = u64(holder + 8)\n    if st: wr(holder + 8, struct.pack('<Q', st))\n");
    s.push_str("rsp0 = int(gdb.parse_and_eval('$rsp'))\ngdb.execute('set $rsp = $rsp - 0x2000')\nsc = rsp0 - 0x1C00\n");
    s.push_str("argp = sc\nretp = sc + 0x100\nctxp = sc + 0x140\n");
    s.push_str("def C(h, a):\n    wr(argp, bytes(0x100))\n    wr(retp, bytes(0x20))\n    wr(ctxp, struct.pack('<QQiI', argp, retp, len(a), 0))\n    for j, v in enumerate(a):\n        wr(argp + 8*j, struct.pack('<Q', v))\n    gdb.execute('call ((void(*)(void*))%#x)((void*)%#x)' % (h, ctxp))\n    return u64(retp)\n");
    for (i, c) in calls.iter().enumerate() {
        let argv: Vec<String> = c.args.iter().map(|v| format!("{v}")).collect();
        s.push_str(&format!(
            "try:\n    print('KYTY-R{i} %d' % C(B + 0x{:X}, [{}]))\nexcept Exception as e:\n    print('KYTY-R{i} ERR %s' % e)\n",
            c.rva,
            argv.join(",")
        ));
    }
    s.push_str("try:\n    if holder: wr(holder + 8, struct.pack('<Q', old))\n    gdb.execute('set $rsp = 0x%x' % rsp0)\nexcept Exception as e:\n    print('KYTY-WARN cleanup %s' % e)\n");
    s.push_str("print('KYTY-OK')\nend\n");
    s
}

/// Runs many natives in ONE gdb session (one emulator stop instead of N).
pub fn call_batch(pid: u32, calls: &[BatchCall]) -> io::Result<Vec<u64>> {
    if calls.is_empty() { return Ok(Vec::new()); }
    // With the trampoline installed, run the whole batch through the script tick:
    // no gdb attach at all. Each request costs about one script tick.
    if trampoline_enabled() {
        if let Some(f) = TRAMP_BACKEND.get() {
            let mut out = Vec::with_capacity(calls.len());
            for c in calls {
                match f(pid, c.rva, &c.args) {
                    Ok(v) => out.push(v as u64),
                    Err(e) => return Err(e),
                }
            }
            return Ok(out);
        }
    }
    let mut last = String::new();
    for attempt in 0..6 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(120)); }
        let path = format!("/tmp/gta6menu-batch-{pid}-{attempt}.gdb");
        fs::write(&path, batch_python(calls))?;
        let out = Command::new("timeout")
            .args(["90", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p", &pid.to_string(), "-batch", "-x", &path])
            .output()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("KYTY-OK") || text.contains("KYTY-R0 ") {
            let mut res = vec![0u64; calls.len()];
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("KYTY-R") {
                    let mut it = rest.splitn(2, ' ');
                    if let Some(idx) = it.next().and_then(|s| s.parse::<usize>().ok()) {
                        if idx < res.len() {
                            if let Some(v) = it.next().and_then(|s| s.trim().parse::<u64>().ok()) {
                                res[idx] = v;
                            }
                        }
                    }
                }
            }
            return Ok(res);
        }
        last = text;
        let transient = last.contains("no guest thread") || last.contains("detached") || last.contains("Cannot access memory") || last.contains("Couldn't get registers") || last.contains("not being run") || last.contains("Couldn't write extended state");
        if !transient { break; }
    }
    let tail: Vec<&str> = last.lines().rev().take(3).collect();
    Err(io::Error::other(format!("batch failed: {}", tail.join(" | "))))
}

// ---------------------------------------------------------------------------
// GS-context invoker.
//
// scr_GetCurrentScriptContext() begins with "mov rax, qword ptr gs:0". On the
// host main thread $gs_base is 0, so that load faults at address 0 -- which is
// exactly the "Unhandled host exception type=1 code=11 address=0x0" seen when
// entity-creating natives were called from thread 1. Kyty runs its guest threads
// with a non-zero GS base (the emulated guest thread pointer), so we must (a)
// pick a thread whose $gs_base != 0 and (b) fabricate the per-thread context the
// engine walks: [gs-0x180] -> { 0, GtaThread* }.
// ---------------------------------------------------------------------------

const GS_SLOT_OFF: i64 = -0x180;
const GS_SCRATCH_RVA: u64 = 0x8F6A700; // verified zero run, guest scratch

pub fn script_gs(handler_rva: u32, args: &[Arg]) -> String {
    // VERIFIED 2026-12-11 on PID 304553:
    //  - the guest TCB is at gs:0 (self-pointer); the game's current-script chain is
    //    [gs:0-0x180] -> holder, [holder+8] -> GtaThread*, [GtaThread+0x350] -> script id
    //  - scr_GetCurrentScriptContext (RVA 0x161A70) called through this fake chain returns the
    //    script id of the chosen thread (probed: A80-vtable thread -> 7, normal B00 -> 0).
    //  - only A80-vtable threads pass the engine's "current script thread" test
    //    ([vtable+0x60] must be the "return true" thunk 0x901914620; A80 is whitelisted),
    //    so prefer an A80 thread and fall back to the first live table entry.
    //  - a real guest thread is one whose host thread has gs != 0 AND [fs-0x180] == gs
    //    (Kyty mirrors the guest thread pointer there); prefer one whose PC is in the image.
    let argv: Vec<String> = args.iter().map(|v| match v {
        Arg::U(x) => format!("{x}"),
        Arg::F(x) => format!("{}", x.to_bits()),
        Arg::S(_) => "0".to_string(),
    }).collect();
    let mut s = String::new();
    s.push_str("set pagination off\nset confirm off\npython\nimport gdb, struct\n");
    s.push_str("inf = gdb.selected_inferior()\nB = 0x900000000\n");
    s.push_str("def rd(a, n): return bytes(inf.read_memory(a, n))\n");
    s.push_str("def wr(a, b): inf.write_memory(a, b)\n");
    s.push_str("def u64(a): return struct.unpack('<Q', rd(a, 8))[0]\n");
    s.push_str("def u32(a): return struct.unpack('<I', rd(a, 4))[0]\n");
    s.push_str("def u8(a): return rd(a, 1)[0]\n");
    s.push_str("cap = u32(B + 0x0E546310)\narr = u64(B + 0x0E546318)\nsts = []\n");
    s.push_str("for i in range(cap or 0):\n    sid = u32(arr + 16*i)\n    p = u64(arr + 16*i + 8)\n    if not (sid and p):\n        continue\n    try:\n        if u8(p + 0x34C) == 7:\n            continue\n        vt = u64(p)\n    except Exception:\n        continue\n    sts.append((sid, p, vt))\n");
    s.push_str("print('KYTY-STS %d' % len(sts))\n");
    s.push_str("if not sts:\n    print('KYTY-ERR no script threads')\n    raise SystemExit\n");
    s.push_str("th = None\nfor sid, p, vt in sts:\n    if vt == 0x90A3B0A80:\n        th = (sid, p)\n        break\nif th is None:\n    th = (sts[0][0], sts[0][1])\n");
    s.push_str("print('KYTY-TH %d %#x' % (th[0], th[1]))\n");
    s.push_str("tgt = None\nmir = None\nfor t in inf.threads():\n    try:\n        t.switch()\n        gs = int(gdb.parse_and_eval('$gs_base'))\n        fs = int(gdb.parse_and_eval('$fs_base'))\n        pc = int(gdb.parse_and_eval('$pc'))\n    except Exception:\n        continue\n    if not gs:\n        continue\n    if mir is None:\n        mir = (t, gs, pc, False)\n    try:\n        mirror = u64(fs - 384) if fs else 0\n    except Exception:\n        mirror = 0\n    if mirror != gs:\n        continue\n    if tgt is None or (0x900000000 <= pc < 0x980000000):\n        tgt = (t, gs, pc, True)\n    if 0x900000000 <= pc < 0x980000000:\n        break\nif tgt is None:\n    tgt = mir\nif tgt is None:\n    print('KYTY-ERR no thread with gs_base')\n    raise SystemExit\n");
    s.push_str("t, tcb, tpc, tguest = tgt\nt.switch()\nprint('KYTY-GS %#x lwp=%s pc=%#x guest=%d' % (tcb, t.ptid[1], tpc, 1 if tguest else 0))\n");
    s.push_str(&format!("S = B + 0x{:X}\n", GS_SCRATCH_RVA));
    s.push_str("oldS = rd(S, 0x20)\nwr(S, struct.pack('<QQ', 0, th[1]))\n");
    s.push_str("slot = tcb - 0x180\nold = u64(slot)\nwr(slot, struct.pack('<Q', S))\nprint('KYTY-SLOT %#x old=%#x' % (slot, old))\n");
    s.push_str("rsp0 = int(gdb.parse_and_eval('$rsp'))\ngdb.execute('set $rsp = $rsp - 0x2000')\nsc = rsp0 - 0x1C00\n");
    s.push_str("argp = sc\nretp = sc + 0x100\nctxp = sc + 0x140\n");
    s.push_str("wr(argp, bytes(0x100))\nwr(retp, bytes(0x20))\n");
    s.push_str(&format!("wr(ctxp, struct.pack('<QQiI', argp, retp, {}, 0))\n", args.len()));
    if !argv.is_empty() {
        s.push_str(&format!("for j, v in enumerate([{}]):\n    wr(argp + 8*j, struct.pack('<Q', v))\n", argv.join(",")));
    }
    s.push_str(&format!("h = B + 0x{:X}\n", handler_rva));
    s.push_str("try:\n    gdb.execute('call ((void(*)(void*))%#x)((void*)%#x)' % (h, ctxp))\n    print('KYTY-RETU %d' % u64(retp))\n    print('KYTY-RETU2 %d' % u64(retp + 8))\nexcept Exception as e:\n    print('KYTY-WARN %s' % e)\n");
    s.push_str("try:\n    wr(slot, struct.pack('<Q', old))\n    wr(S, oldS)\n    gdb.execute('set $rsp = 0x%x' % rsp0)\n    print('KYTY-DONE')\nexcept Exception as e:\n    print('KYTY-WARN cleanup %s' % e)\n");
    s.push_str("print('KYTY-OK')\nend\n");
    s
}

pub fn call_gs(pid: u32, handler_rva: u32, args: &[Arg]) -> io::Result<String> {
    let mut last = String::new();
    for attempt in 0..4 {
        if attempt > 0 { std::thread::sleep(std::time::Duration::from_millis(150)); }
        let path = format!("/tmp/gta6menu-gs-{pid}-{attempt}.gdb");
        fs::write(&path, script_gs(handler_rva, args))?;
        let out = Command::new("timeout")
            .args(["40", "gdb", "-nx", "-iex", "set debuginfod enabled off", "-p", &pid.to_string(), "-batch", "-x", &path])
            .output()?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if text.contains("KYTY-OK") || text.contains("KYTY-RETU ") { return Ok(text); }
        last = text;
        if !last.contains("no thread with gs_base") && !last.contains("detached") { break; }
    }
    let tail: Vec<&str> = last.lines().rev().take(3).collect();
    Err(io::Error::other(format!("gs call failed: {}", tail.join(" | "))))
}

pub fn call_hash_gs(pid: u32, hash: u64, args: &[Arg]) -> io::Result<String> {
    let h = handler(hash).ok_or_else(|| io::Error::other(format!("native {hash:#018x} not in table")))?;
    call_gs(pid, h, args)
}
