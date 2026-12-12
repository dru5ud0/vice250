//! Script-tick trampoline for GTA VI on KytyPS5 (THREADS.md Option B).
//!
//! The engine natives that create entities (CREATE_PED, CREATE_VEHICLE, model
//! changes) need the game's own per-tick script context. Calling a native
//! handler from an external debugger faults even when the GS/TLS chain is
//! fabricated (see GS_CONTEXT_REPORT.md), because the engine dereferences
//! per-tick structures that only the real script VM tick owns.
//!
//! This module patches the E8 call inside NATIVE_PLAYER_PED_ID at guest RVA
//! 0x6C7C1FB (verified in this build: E8 50 4E 38 F9, a call to the lock helper
//! at 0x900001050) so that it lands in a guest stub placed in verified zero
//! padding of the rwxp guest image. The stub polls a request block written
//! through /proc/<pid>/mem, calls the requested native handler with a
//! CallContext while the game's own script thread is executing the native
//! dispatch, copies the 128-bit return value, publishes a done word, then does
//! the original lock call and returns to site+5.
//!
//! Lifecycle:
//!   install(pid)    gdb attaches (all threads stopped, so the 4-byte rel32
//!                   write cannot be observed half done), verifies the site and
//!                   the scratch range, writes the stub, patches the call.
//!   request(...)    /proc/<pid>/mem only: no game stop, one script tick per
//!                   round trip.
//!   uninstall(pid)  gdb attaches, restores the original 5 bytes and detaches.
//!                   The inert stub bytes stay in the zero padding (the next
//!                   install reclaims them), keeping the debugger pause minimal.
//!
//! Safety rules enforced here:
//!   - install() refuses if the site is not the expected call, if another mod
//!     owns it, if the scratch range is not inside the writable image, or if it
//!     is not zero (our own stale stub from an unclean shutdown is reclaimed).
//!   - uninstall() refuses if the site is not ours; it always restores the
//!     original 5 bytes when it is.
//!   - a request is only issued when the site actually points at the stub.
//!   - requests are serialised process wide; on timeout the pending flag is
//!     cleared and the done word is watched for a late completion.
//!
//! The stub is hand assembled (see build_stub) and its byte listing is in
//! TRAMPOLINE.md. static_check() covers the rel32 fix-ups and the layout, and
//! tools/tramp_hosttest.py executes the same bytes in a throwaway process
//! (pages mapped at the real guest VAs) to validate the cold and hot paths
//! before anything is written to the game.

use std::fs;
use std::io;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::mem::Memory;

pub const GUEST_BASE: u64 = 0x9_0000_0000;

// --- the hook site (verified byte for byte in this build) ---
// E8 50 4E 38 F9 inside NATIVE_PLAYER_PED_ID (RVA 0x6C7C1D0): call 0x900001050.
pub const SITE_RVA: u64 = 0x6C7_C1FB;
pub const LOCK_RVA: u64 = 0x10_50;
pub const SITE: u64 = GUEST_BASE + SITE_RVA;
pub const LOCK: u64 = GUEST_BASE + LOCK_RVA;
pub const ORIG_CALL: [u8; 5] = [0xE8, 0x50, 0x4E, 0x38, 0xF9];

// --- guest scratch ---
// Both addresses are inside the verified zero run 0x908F6A5FA..0x908F6BF00 of
// the rwxp image mapping 0x900000000..0x908F6C000 (measured live). The range
// [0x8F6A800, 0x8F6AB58) is checked zero before writing; the stub uses
// [0x8F6A800, 0x8F6A8A4) and the request block [0x8F6AA00, 0x8F6AB58).
// The GS invoker in native.rs uses 0x908F6A700..0x908F6A720 and is untouched.
pub const STUB_RVA: u64 = 0x8F6_A800;
pub const STUB: u64 = GUEST_BASE + STUB_RVA;
pub const STUB_LEN_MAX: usize = 256;
pub const BLOCK_RVA: u64 = 0x8F6_AA00;
pub const BLOCK: u64 = GUEST_BASE + BLOCK_RVA;
pub const BLOCK_LEN: usize = 0x158;
pub const IMAGE_END: u64 = GUEST_BASE + 0x8F6_C000;
pub const SPAN_LEN: usize = (BLOCK_RVA - STUB_RVA) as usize + BLOCK_LEN;

// --- request block layout (little endian, 8-byte aligned) ---
// 0x00 go       u64  1 = request pending; stub clears it before calling the handler
// 0x08 status   u64  1 = handler finished and the reply below is published
// 0x10 handler  u64  full guest VA of the native handler to call
// 0x18 ctxptr   u64  full guest VA of the CallContext (BLOCK + 0x30)
// 0x20 ret0     u64  reply low half (copied from raw0 after the handler returns)
// 0x28 ret1     u64  reply high half (copied from raw1)
// 0x30 ctx.args u64  -> BLOCK + 0x58
// 0x38 ctx.ret  u64  -> BLOCK + 0x48
// 0x40 ctx.argc u32  number of u64 argument slots
// 0x44 ctx.pad  u32
// 0x48 raw0     u64  handler return slot 0, written by the native wrapper
// 0x50 raw1     u64  handler return slot 1
// 0x58 args[0]  [u64; ARG_MAX]
pub const B_GO: u64 = 0x00;
pub const B_STATUS: u64 = 0x08;
pub const B_HANDLER: u64 = 0x10;
pub const B_CTXPTR: u64 = 0x18;
pub const B_RET0: u64 = 0x20;
pub const B_RET1: u64 = 0x28;
pub const B_CTX: u64 = 0x30;
pub const B_ARGC: u64 = 0x40;
pub const B_RAW0: u64 = 0x48;
pub const B_RAW1: u64 = 0x50;
pub const B_ARGS: u64 = 0x58;
pub const ARG_MAX: usize = 32;
pub const STATUS_DONE: u64 = 1;
pub const REQUEST_TIMEOUT: Duration = Duration::from_millis(2000);

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Decode the call target of a five byte E8 site.
pub fn call_target(site: &[u8; 5]) -> Option<u64> {
    if site[0] != 0xE8 {
        return None;
    }
    let rel = i32::from_le_bytes([site[1], site[2], site[3], site[4]]) as i64;
    Some((SITE as i64 + 5 + rel) as u64)
}

/// The single rel32 value that install() writes at SITE+1.
pub fn site_patch_rel32() -> i32 {
    (STUB as i64 - (SITE as i64 + 5)) as i32
}

// ---------------------------------------------------------------------------
// Guest stub, hand assembled.
// ---------------------------------------------------------------------------

pub struct Stub {
    pub bytes: Vec<u8>,
    /// Offset of the byte after the last instruction of the request path.
    pub done_at: usize,
    /// Offset of the jz rel32 field (the two opcode bytes are just before it).
    pub jz_at: usize,
    /// Offset of the call rel32 field (the E8 opcode byte is just before it).
    pub call_at: usize,
}

impl Stub {
    pub fn jz_rel32(&self) -> i32 {
        i32::from_le_bytes(self.bytes[self.jz_at..self.jz_at + 4].try_into().unwrap())
    }
    pub fn jz_target(&self) -> u64 {
        (STUB as i64 + self.jz_at as i64 + 4 + self.jz_rel32() as i64) as u64
    }
    pub fn done_target(&self) -> u64 {
        STUB + self.done_at as u64
    }
    pub fn call_rel32(&self) -> i32 {
        i32::from_le_bytes(self.bytes[self.call_at..self.call_at + 4].try_into().unwrap())
    }
    pub fn call_target(&self) -> u64 {
        (STUB as i64 + self.call_at as i64 + 4 + self.call_rel32() as i64) as u64
    }
    pub fn hex_dump(&self) -> String {
        let mut s = String::new();
        for (i, chunk) in self.bytes.chunks(16).enumerate() {
            s.push_str(&format!("{:#010x}: ", STUB + (i * 16) as u64));
            for b in chunk {
                s.push_str(&format!("{b:02x} "));
            }
            s.push('\n');
        }
        s
    }
}

fn movabs(b: &mut Vec<u8>, reg: u8, imm: u64) {
    debug_assert!(reg < 8);
    b.push(0x48); // REX.W
    b.push(0xB8 + (reg & 7));
    b.extend_from_slice(&imm.to_le_bytes());
}

/// Assembly of the stub. Offsets in comments are for the current encoding; the
/// authoritative listing is produced by objdump from build_stub() output.
pub fn build_stub() -> Stub {
    let mut b: Vec<u8> = Vec::with_capacity(STUB_LEN_MAX);

    // 0x00: pushfq; push rax, rcx, rdx, rbx, rbp, rsi, rdi; push r8, r9, r10,
    // r11, r12. 13 pushes (104 bytes): at the call site the caller has rsp % 16
    // == 0, the patched call pushed a return address (entry rsp % 16 == 8), so
    // after the pushes rsp % 16 == 0 and the handler sees the SysV entry
    // alignment rsp % 16 == 8. r13..r15 are callee-saved and preserved by the
    // handler itself, exactly like the original lock call.
    b.push(0x9C);
    for op in [0x50u8, 0x51, 0x52, 0x53, 0x55, 0x56, 0x57] {
        b.push(op);
    }
    for op in [0x50u8, 0x51, 0x52, 0x53, 0x54] {
        b.extend_from_slice(&[0x41, op]);
    }

    // 0x12: if [BLOCK + B_GO] == 0 skip the request path.
    movabs(&mut b, 0, BLOCK + B_GO); // mov rax, &go
    b.extend_from_slice(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
    b.extend_from_slice(&[0x48, 0x85, 0xC0]); // test rax, rax
    b.extend_from_slice(&[0x0F, 0x84]); // jz done
    let jz_at = b.len();
    b.extend_from_slice(&[0, 0, 0, 0]);

    // 0x28: clear the flag first: a re-entrant call of the hooked native from
    // inside the handler then takes the cold path and cannot recurse.
    b.extend_from_slice(&[0x31, 0xC0]); // xor eax, eax
    movabs(&mut b, 2, BLOCK + B_GO); // mov rdx, &go
    b.extend_from_slice(&[0x48, 0x89, 0x02]); // mov [rdx], rax

    // 0x37: rax = handler VA, rdi = CallContext, call handler.
    movabs(&mut b, 0, BLOCK + B_HANDLER); // mov rax, &handler
    b.extend_from_slice(&[0x48, 0x8B, 0x00]); // mov rax, [rax]
    movabs(&mut b, 7, BLOCK + B_CTX); // mov rdi, ctx
    b.extend_from_slice(&[0xFF, 0xD0]); // call rax

    // 0x50: copy the 128-bit reply raw0/raw1 -> ret0/ret1.
    movabs(&mut b, 1, BLOCK + B_RAW0); // mov rcx, &raw0
    b.extend_from_slice(&[0x48, 0x8B, 0x01]); // mov rax, [rcx]
    b.extend_from_slice(&[0x48, 0x8B, 0x51, 0x08]); // mov rdx, [rcx+8]
    movabs(&mut b, 1, BLOCK + B_RET0); // mov rcx, &ret0
    b.extend_from_slice(&[0x48, 0x89, 0x01]); // mov [rcx], rax
    b.extend_from_slice(&[0x48, 0x89, 0x51, 0x08]); // mov [rcx+8], rdx

    // 0x72: publish done with one aligned 8-byte store.
    movabs(&mut b, 0, BLOCK + B_STATUS); // mov rax, &status
    b.extend_from_slice(&[0x48, 0xC7, 0x00, 0x01, 0x00, 0x00, 0x00]); // mov qword [rax], 1

    // done: restore every register and the flags.
    let done_at = b.len();
    for op in [0x5Cu8, 0x5B, 0x5A, 0x59, 0x58] {
        b.extend_from_slice(&[0x41, op]); // pop r12, r11, r10, r9, r8
    }
    for op in [0x5Fu8, 0x5E, 0x5D, 0x5B, 0x5A, 0x59, 0x58] {
        b.push(op); // pop rdi, rsi, rbp, rbx, rdx, rcx, rax
    }
    b.push(0x9D); // popfq

    // Do the call the patched instruction used to make: same target, same ABI
    // alignment, then return to site+5. rsp is 8 mod 16 here (the patched call
    // left its return address on the stack), so realign for the call; lea
    // readjusts without touching the flags the lock call left.
    b.extend_from_slice(&[0x48, 0x83, 0xEC, 0x08]); // sub rsp, 8
    b.push(0xE8); // call LOCK, rel32 patched below
    let call_at = b.len();
    b.extend_from_slice(&[0, 0, 0, 0]);
    b.extend_from_slice(&[0x48, 0x8D, 0x64, 0x24, 0x08]); // lea rsp, [rsp+8]
    b.push(0xC3); // ret -> site+5

    let jz_rel = done_at as i64 - (jz_at as i64 + 4);
    b[jz_at..jz_at + 4].copy_from_slice(&(jz_rel as i32).to_le_bytes());
    let call_rel = LOCK as i64 - (STUB as i64 + call_at as i64 + 4);
    b[call_at..call_at + 4].copy_from_slice(&(call_rel as i32).to_le_bytes());

    Stub { bytes: b, done_at, jz_at, call_at }
}

/// Offline checks: stub size, fix-ups, layout and addresses. Returns a report.
pub fn static_check() -> Result<Vec<String>, String> {
    let st = build_stub();
    let mut out = Vec::new();

    if st.bytes.len() > STUB_LEN_MAX {
        return Err(format!("stub is {} bytes, limit {STUB_LEN_MAX}", st.bytes.len()));
    }
    if STUB + st.bytes.len() as u64 > BLOCK {
        return Err("stub would overlap the request block".to_string());
    }
    if st.bytes[st.jz_at - 2] != 0x0F || st.bytes[st.jz_at - 1] != 0x84 {
        return Err("jz opcode bytes are not 0F 84".to_string());
    }
    if st.bytes[st.call_at - 1] != 0xE8 {
        return Err("call opcode byte is not E8".to_string());
    }
    if st.bytes[0] != 0x9C {
        return Err("stub does not start with pushfq".to_string());
    }
    if st.jz_target() != st.done_target() {
        return Err(format!("jz target {:#x} != done {:#x}", st.jz_target(), st.done_target()));
    }
    if st.call_target() != LOCK {
        return Err(format!("stub call target {:#x} != lock {:#x}", st.call_target(), LOCK));
    }
    let patch = site_patch_rel32() as i64;
    if patch != STUB as i64 - (SITE as i64 + 5) {
        return Err("site patch rel32 does not fit in i32".to_string());
    }
    if (SITE as i64 + 5 + patch) as u64 != STUB {
        return Err("site patch does not land on the stub".to_string());
    }
    if BLOCK + BLOCK_LEN as u64 > IMAGE_END {
        return Err("request block crosses the end of the guest image".to_string());
    }
    if B_RET0 + 16 != B_CTX || B_CTX + 24 != B_RAW0 || B_RAW0 + 16 != B_ARGS {
        return Err("request block layout overlaps".to_string());
    }
    if B_CTXPTR + 0x18 > B_CTX || B_CTX + 24 > B_RAW0 {
        return Err("ctx header overlaps the block fields".to_string());
    }
    if B_ARGS as usize + ARG_MAX * 8 != BLOCK_LEN {
        return Err("request block length does not match the argument area".to_string());
    }

    out.push(format!("stub_len={} (max {STUB_LEN_MAX})", st.bytes.len()));
    out.push(format!("stub=[{STUB:#x},{:#x}) block=[{BLOCK:#x},{:#x})", STUB + st.bytes.len() as u64, BLOCK + BLOCK_LEN as u64));
    out.push(format!("span_len={SPAN_LEN:#x} image_end={IMAGE_END:#x}"));
    out.push(format!("jz rel32={} target={:#x} expected_done={:#x}", st.jz_rel32(), st.jz_target(), st.done_target()));
    out.push(format!("stub_call rel32={} target={:#x} expected_lock={:#x}", st.call_rel32(), st.call_target(), LOCK));
    out.push(format!("site_patch rel32={} target={:#x} expected_stub={:#x}", site_patch_rel32(), (SITE as i64 + 5 + patch) as u64, STUB));
    out.push(format!("preflight_install_script_bytes={} preflight_uninstall_script_bytes={}", install_script().len(), uninstall_script().len()));
    out.push(format!("stub_hex={}", hex(&st.bytes)));
    for line in st.hex_dump().lines() {
        out.push(line.to_string());
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// gdb installer / uninstaller.
// ---------------------------------------------------------------------------

const PY_PROLOGUE: &str = r#"set pagination off
set confirm off
python
import gdb, struct
INF = gdb.selected_inferior()
PID = INF.pid
B = 0x900000000
SITE = @SITE@
LOCK = @LOCK@
STUB = @STUB@
BLOCK = @BLOCK@
BLOCK_LEN = @BLOCKLEN@
SPAN_LEN = @SPANLEN@
IMAGE_END = @IMAGEEND@
ORIG = bytes.fromhex(@ORIGHEX@)
STUB_BYTES = bytes.fromhex(@STUBHEX@)

def rd(a, n):
    return bytes(INF.read_memory(a, n))

def wr(a, b):
    INF.write_memory(a, b)

def refuse(msg):
    print('TRAMP-REFUSE ' + str(msg))
    raise SystemExit

def mappings():
    out = []
    f = open('/proc/%d/maps' % PID)
    for line in f:
        p = line.split()
        lo, hi = [int(x, 16) for x in p[0].split('-')]
        out.append((lo, hi, p[1]))
    f.close()
    return out

def perm_at(a):
    for lo, hi, pr in mappings():
        if lo <= a < hi:
            return (pr, lo, hi)
    return None

def sign32(v):
    return v - (1 << 32) if v >= (1 << 31) else v

def thread_pc_in(lo, hi):
    for t in INF.threads():
        try:
            t.switch()
            pc = int(gdb.parse_and_eval('$pc'))
        except Exception:
            continue
        if lo <= pc < hi:
            return pc
    return 0

"#;

const PY_INSTALL_BODY: &str = r#"try:
    sp = perm_at(SITE)
    if sp is None:
        refuse('hook site is not mapped')
    if sp[1] != B or 'x' not in sp[0] or 'w' not in sp[0]:
        refuse('hook site is not in the rwxp guest image')
    bp = perm_at(BLOCK + BLOCK_LEN - 1)
    tp = perm_at(STUB)
    if bp is None or tp is None:
        refuse('scratch range is not mapped')
    if bp[1] != B or tp[1] != B or 'w' not in bp[0] or 'w' not in tp[0]:
        refuse('scratch range is not in the writable guest image')
    if BLOCK + BLOCK_LEN > IMAGE_END:
        refuse('scratch range crosses the end of the guest image')
    cur = rd(SITE, 5)
    print('TRAMP-SITE-BEFORE ' + cur.hex())
    if cur[0] != 0xE8:
        refuse('hook site is not a call: ' + cur.hex())
    rel = sign32(struct.unpack('<i', cur[1:5])[0])
    target = SITE + 5 + rel
    print('TRAMP-SITE-TARGET-BEFORE %#x' % target)
    if target == STUB:
        if rd(STUB, len(STUB_BYTES)) != STUB_BYTES:
            refuse('site already points at the stub but its bytes differ')
        print('TRAMP-ALREADY-INSTALLED')
        print('TRAMP-SITE-AFTER ' + cur.hex())
    elif target != LOCK:
        refuse('hook site calls %#x; not installing over an unknown patch' % target)
    else:
        span = rd(STUB, SPAN_LEN)
        if any(span):
            pc = thread_pc_in(STUB, STUB + SPAN_LEN)
            if pc:
                refuse('stale scratch is live (thread pc=%#x); cannot reinstall now' % pc)
            print('TRAMP-SCRATCH-RECLAIM stale scratch bytes from an earlier install')
        wr(STUB, STUB_BYTES)
        wr(BLOCK, bytes(BLOCK_LEN))
        if rd(STUB, len(STUB_BYTES)) != STUB_BYTES:
            refuse('stub write verification failed')
        if any(rd(BLOCK, BLOCK_LEN)):
            refuse('request block clear verification failed')
        nrel = STUB - (SITE + 5)
        if nrel < -0x80000000 or nrel > 0x7FFFFFFF:
            refuse('stub address is out of rel32 range')
        wr(SITE + 1, struct.pack('<i', nrel))
        after = rd(SITE, 5)
        if after[0] != 0xE8:
            refuse('site patch lost the call opcode: ' + after.hex())
        nrel2 = sign32(struct.unpack('<i', after[1:5])[0])
        if SITE + 5 + nrel2 != STUB:
            refuse('site patch verification failed: ' + after.hex())
        print('TRAMP-SITE-AFTER ' + after.hex())
        print('TRAMP-REL32 %d' % nrel)
    print('TRAMP-OK-INSTALL stub=%#x block=%#x len=%d' % (STUB, BLOCK, len(STUB_BYTES)))
except SystemExit:
    raise
except Exception as e:
    print('TRAMP-ERROR %s' % e)
    raise
"#;

const PY_UNINSTALL_BODY: &str = r#"try:
    cur = rd(SITE, 5)
    print('TRAMP-SITE-BEFORE ' + cur.hex())
    if cur[0] != 0xE8:
        refuse('hook site is not a call: ' + cur.hex())
    rel = sign32(struct.unpack('<i', cur[1:5])[0])
    target = SITE + 5 + rel
    print('TRAMP-SITE-TARGET-BEFORE %#x' % target)
    if target == LOCK:
        print('TRAMP-ALREADY-UNINSTALLED')
        print('TRAMP-SITE-AFTER ' + cur.hex())
    elif target == STUB:
        wr(SITE + 1, ORIG[1:5])
        after = rd(SITE, 5)
        if after != ORIG:
            refuse('site restore verification failed: ' + after.hex())
        print('TRAMP-SITE-AFTER ' + after.hex())
        print('TRAMP-SCRATCH-KEPT inert stub bytes left in the zero padding')
    else:
        refuse('hook site calls %#x; refusing to touch it' % target)
    print('TRAMP-OK-UNINSTALL')
except SystemExit:
    raise
except Exception as e:
    print('TRAMP-ERROR %s' % e)
    raise
"#;

fn render_py(template: &str) -> String {
    let st = build_stub();
    template
        .replace("@SITE@", &format!("{SITE:#x}"))
        .replace("@LOCK@", &format!("{LOCK:#x}"))
        .replace("@STUB@", &format!("{STUB:#x}"))
        .replace("@BLOCK@", &format!("{BLOCK:#x}"))
        .replace("@BLOCKLEN@", &format!("{BLOCK_LEN:#x}"))
        .replace("@SPANLEN@", &format!("{SPAN_LEN:#x}"))
        .replace("@IMAGEEND@", &format!("{IMAGE_END:#x}"))
        .replace("@ORIGHEX@", &format!("'{}'", hex(&ORIG_CALL)))
        .replace("@STUBHEX@", &format!("'{}'", hex(&st.bytes)))
}

fn install_script() -> String {
    let mut s = render_py(PY_PROLOGUE);
    s.push_str(&render_py(PY_INSTALL_BODY));
    s.push_str("end\n");
    s
}

fn uninstall_script() -> String {
    let mut s = render_py(PY_PROLOGUE);
    s.push_str(&render_py(PY_UNINSTALL_BODY));
    s.push_str("end\n");
    s
}

fn marker_line(text: &str, prefix: &str) -> Option<String> {
    text.lines().find(|l| l.trim_start().starts_with(prefix)).map(|l| l.trim().to_string())
}

fn tail_lines(text: &str, n: usize) -> String {
    let mut lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).rev().take(n).collect();
    lines.reverse();
    lines.join(" | ")
}

fn run_gdb(pid: u32, tag: &str, script: &str) -> io::Result<String> {
    let path = format!("/tmp/gta6menu-tramp-{tag}-{pid}.gdb");
    fs::write(&path, script)?;
    let out = Command::new("timeout")
        .args([
            "60",
            "gdb",
            "-nx",
            "-iex",
            "set debuginfod enabled off",
            "-p",
            &pid.to_string(),
            "-batch",
            "-x",
            &path,
        ])
        .output()?;
    Ok(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// Install the hook. Idempotent. Refuses if the site is not the verified call
/// or the scratch is not the expected zero range.
pub fn install(pid: u32) -> io::Result<String> {
    let text = run_gdb(pid, "install", &install_script())?;
    if let Some(line) = marker_line(&text, "TRAMP-REFUSE") {
        return Err(io::Error::other(line));
    }
    if let Some(line) = marker_line(&text, "TRAMP-ERROR") {
        return Err(io::Error::other(line));
    }
    if !text.contains("TRAMP-OK-INSTALL") {
        return Err(io::Error::other(format!("install did not confirm: {}", tail_lines(&text, 4))));
    }
    let st = status(pid)?;
    if !st.installed {
        return Err(io::Error::other(format!("install post-check failed: {}", st.summary())));
    }
    Ok(text)
}

/// Uninstall the hook: restore the original 5 bytes, zero the scratch when no
/// thread is executing in the stub range. Refuses to touch a foreign patch.
pub fn uninstall(pid: u32) -> io::Result<String> {
    let text = run_gdb(pid, "uninstall", &uninstall_script())?;
    if let Some(line) = marker_line(&text, "TRAMP-REFUSE") {
        return Err(io::Error::other(line));
    }
    if let Some(line) = marker_line(&text, "TRAMP-ERROR") {
        return Err(io::Error::other(line));
    }
    if !text.contains("TRAMP-OK-UNINSTALL") {
        return Err(io::Error::other(format!("uninstall did not confirm: {}", tail_lines(&text, 4))));
    }
    let st = status(pid)?;
    if st.installed {
        return Err(io::Error::other(format!("uninstall post-check failed: {}", st.summary())));
    }
    Ok(text)
}

pub struct Status {
    pub site_bytes: [u8; 5],
    pub site_target: Option<u64>,
    pub installed: bool,
    pub stub_present: bool,
    pub span_zero: bool,
    pub go: u64,
    pub done: u64,
}

impl Status {
    pub fn summary(&self) -> String {
        format!(
            "site={} target={} installed={} stub_present={} span_zero={} go={} done={}",
            hex(&self.site_bytes),
            match self.site_target {
                Some(t) => format!("{t:#x}"),
                None => "none".to_string(),
            },
            self.installed,
            self.stub_present,
            self.span_zero,
            self.go,
            self.done
        )
    }
}

/// Read-only status without stopping the game.
pub fn status(pid: u32) -> io::Result<Status> {
    let mem = Memory::attach(pid)?;
    let mut site = [0u8; 5];
    mem.read_at(SITE, &mut site)?;
    let site_target = call_target(&site);
    let installed = site_target == Some(STUB);
    let stub = build_stub();
    let mut stub_bytes = vec![0u8; stub.bytes.len()];
    let stub_present = mem.read_at(STUB, &mut stub_bytes).is_ok() && stub_bytes == stub.bytes;
    let mut span = vec![0u8; SPAN_LEN];
    let span_zero = mem.read_at(STUB, &mut span).map(|_| span.iter().all(|&b| b == 0)).unwrap_or(false);
    let go = mem.read_u64(BLOCK + B_GO)?;
    let done = mem.read_u64(BLOCK + B_STATUS)?;
    Ok(Status { site_bytes: site, site_target, installed, stub_present, span_zero, go, done })
}

// ---------------------------------------------------------------------------
// Read-only preflight (no debugger attach, no writes).
// ---------------------------------------------------------------------------

pub struct Preflight {
    pub site_bytes: [u8; 5],
    pub site_target: Option<u64>,
    pub state: &'static str,
    pub image_mapping: Option<String>,
    pub stub_mapping: Option<String>,
    pub scratch_zero: bool,
    pub scratch_reclaimable: bool,
    pub rel32: i64,
    pub issues: Vec<String>,
}

impl Preflight {
    pub fn ready(&self) -> bool {
        self.issues.is_empty()
            && matches!(self.state, "ready" | "already-installed")
            && (self.scratch_zero || self.scratch_reclaimable)
    }

    pub fn lines(&self) -> Vec<String> {
        let target = match self.site_target {
            Some(t) => format!("{t:#x}"),
            None => "none".to_string(),
        };
        let mut v = vec![
            format!(
                "state={} site={} target={} mapping={} stub_mapping={}",
                self.state,
                hex(&self.site_bytes),
                target,
                self.image_mapping.as_deref().unwrap_or("unmapped"),
                self.stub_mapping.as_deref().unwrap_or("unmapped")
            ),
            format!(
                "scratch_zero={} scratch_reclaimable={} site_patch_rel32={} ready={}",
                self.scratch_zero,
                self.scratch_reclaimable,
                self.rel32,
                self.ready()
            ),
        ];
        for issue in &self.issues {
            v.push(format!("issue={issue}"));
        }
        v
    }
}

fn mapping_of(maps: &str, addr: u64) -> Option<(u64, u64, String)> {
    for line in maps.lines() {
        let mut it = line.split_whitespace();
        let range = it.next()?;
        let perms = it.next().unwrap_or("").to_string();
        let mut parts = range.split('-');
        let lo = u64::from_str_radix(parts.next()?, 16).ok()?;
        let hi = u64::from_str_radix(parts.next()?, 16).ok()?;
        if lo <= addr && addr < hi {
            return Some((lo, hi, perms));
        }
    }
    None
}

fn check_image_writable(maps: &str, addr: u64, what: &str, issues: &mut Vec<String>) {
    match mapping_of(maps, addr) {
        Some((lo, hi, perms)) => {
            if lo != GUEST_BASE || !perms.contains('w') || !perms.contains('x') {
                issues.push(format!(
                    "{what} at {addr:#x} is in {lo:#x}-{hi:#x} {perms}, not the rwxp guest image"
                ));
            }
        }
        None => issues.push(format!("{what} at {addr:#x} is not mapped")),
    }
}

/// Check, without gdb and without writing anything, whether install() would be
/// accepted right now. Safe to run while the game runs.
pub fn preflight(pid: u32) -> io::Result<Preflight> {
    let mem = Memory::attach(pid)?;
    let maps = fs::read_to_string(format!("/proc/{pid}/maps"))?;
    let mut site = [0u8; 5];
    mem.read_at(SITE, &mut site)?;
    let site_target = call_target(&site);
    let state = if site[0] != 0xE8 {
        "not-a-call"
    } else if site_target == Some(STUB) {
        "already-installed"
    } else if site == ORIG_CALL {
        "ready"
    } else {
        "foreign"
    };
    let mut issues = Vec::new();
    if state == "foreign" {
        issues.push(format!(
            "hook site calls {:#x}, not the original lock function",
            site_target.unwrap_or(0)
        ));
    }
    if state == "not-a-call" {
        issues.push("hook site is not a call".to_string());
    }
    check_image_writable(&maps, SITE, "hook site", &mut issues);
    check_image_writable(&maps, STUB, "stub scratch", &mut issues);
    check_image_writable(&maps, BLOCK + BLOCK_LEN as u64 - 1, "request block", &mut issues);
    if BLOCK + BLOCK_LEN as u64 > IMAGE_END {
        issues.push("request block crosses the end of the guest image".to_string());
    }
    let mut span = vec![0u8; SPAN_LEN];
    let span_read = mem.read_at(STUB, &mut span).is_ok();
    let scratch_zero = span_read && span.iter().all(|&b| b == 0);
    let st = build_stub();
    let scratch_reclaimable = span_read
        && span.len() >= st.bytes.len()
        && span[..st.bytes.len()] == st.bytes[..]
        && span[st.bytes.len()..].iter().all(|&b| b == 0);
    let rel32 = STUB as i64 - (SITE as i64 + 5);
    if rel32 < i32::MIN as i64 || rel32 > i32::MAX as i64 {
        issues.push("stub address is out of rel32 range".to_string());
    }
    if !scratch_zero && !scratch_reclaimable {
        issues.push("scratch range holds unexpected bytes".to_string());
    }
    Ok(Preflight {
        site_bytes: site,
        site_target,
        state,
        image_mapping: mapping_of(&maps, SITE).map(|(lo, hi, p)| format!("{lo:#x}-{hi:#x} {p}")),
        stub_mapping: mapping_of(&maps, STUB).map(|(lo, hi, p)| format!("{lo:#x}-{hi:#x} {p}")),
        scratch_zero,
        scratch_reclaimable,
        rel32,
        issues,
    })
}

// ---------------------------------------------------------------------------
// Offline checks of the generated gdb scripts (no attach).
// ---------------------------------------------------------------------------

fn extract_python_block(script: &str) -> Option<String> {
    let start = script.find("\npython\n")? + "\npython\n".len();
    let rest = &script[start..];
    let end = rest.find("\nend\n")?;
    Some(rest[..end].to_string())
}

/// Public access to the two generated gdb scripts (for inspection and linting).
pub fn gdb_scripts() -> (String, String) {
    (install_script(), uninstall_script())
}

pub fn write_gdb_scripts(dir: &str) -> io::Result<Vec<String>> {
    let (install, uninstall) = gdb_scripts();
    let ipath = format!("{dir}/gta6menu-tramp-install.gdb");
    let upath = format!("{dir}/gta6menu-tramp-uninstall.gdb");
    fs::write(&ipath, install)?;
    fs::write(&upath, uninstall)?;
    Ok(vec![ipath, upath])
}

/// Compile the Python blocks of both gdb scripts with python3, without gdb.
pub fn lint_gdb_scripts() -> Vec<String> {
    let mut out = Vec::new();
    let scripts = [("install", install_script()), ("uninstall", uninstall_script())];
    for (name, script) in scripts {
        let py = match extract_python_block(&script) {
            Some(py) => py,
            None => {
                out.push(format!("gdbscript_{name}=FAIL no python block found"));
                continue;
            }
        };
        let py_path = format!("/tmp/gta6menu-tramp-lint-{name}.py");
        if let Err(e) = fs::write(&py_path, &py) {
            out.push(format!("gdbscript_{name}=FAIL cannot write {py_path}: {e}"));
            continue;
        }
        let res = Command::new("python3")
            .arg("-c")
            .arg("import sys;compile(open(sys.argv[1],encoding='utf-8').read(),sys.argv[1],'exec')")
            .arg(&py_path)
            .output();
        match res {
            Ok(o) if o.status.success() => {
                out.push(format!("gdbscript_{name}=ok python3-compile lines={} script_bytes={}", py.lines().count(), script.len()))
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                out.push(format!("gdbscript_{name}=FAIL {}", err.lines().last().unwrap_or("compile error")))
            }
            Err(e) => out.push(format!("gdbscript_{name}=skipped python3 unavailable ({e})")),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Request API.
// ---------------------------------------------------------------------------

static REQUEST_LOCK: Mutex<()> = Mutex::new(());

fn lock_requests() -> io::Result<std::sync::MutexGuard<'static, ()>> {
    REQUEST_LOCK.lock().map_err(|_| io::Error::other("trampoline request lock poisoned"))
}

fn ensure_installed(mem: &Memory) -> io::Result<()> {
    let mut site = [0u8; 5];
    mem.read_at(SITE, &mut site)?;
    match call_target(&site) {
        Some(t) if t == STUB => Ok(()),
        Some(t) => Err(io::Error::other(format!(
            "trampoline not installed: hook site calls {t:#x} (site bytes {})",
            hex(&site)
        ))),
        None => Err(io::Error::other(format!(
            "trampoline not installed: hook site is not a call (site bytes {})",
            hex(&site)
        ))),
    }
}

/// Fire one request with the default 2 s timeout.
pub fn request(pid: u32, handler_rva: u32, args: &[u64]) -> io::Result<u128> {
    request_timeout(pid, handler_rva, args, REQUEST_TIMEOUT)
}

/// Fire one request and wait up to timeout for the script tick to run it.
/// The 128-bit return value is (ret1 << 64) | ret0.
pub fn request_timeout(pid: u32, handler_rva: u32, args: &[u64], timeout: Duration) -> io::Result<u128> {
    let _guard = lock_requests()?;
    if args.len() > ARG_MAX {
        return Err(io::Error::other(format!("too many arguments: {} (max {ARG_MAX})", args.len())));
    }
    let handler_va = GUEST_BASE + handler_rva as u64;
    if !(GUEST_BASE..IMAGE_END).contains(&handler_va) {
        return Err(io::Error::other(format!("handler RVA {handler_rva:#x} is outside the guest image")));
    }
    let mem = Memory::attach(pid)?;
    ensure_installed(&mem)?;

    // A previous request can still be pending only after a timeout. Cancel it
    // and watch for a late completion before overwriting the block.
    if mem.read_u64(BLOCK + B_GO)? != 0 {
        mem.write_at(BLOCK + B_GO, &0u64.to_le_bytes())?;
        let t = Instant::now();
        while mem.read_u64(BLOCK + B_GO)? != 0 {
            if t.elapsed() > Duration::from_millis(100) {
                return Err(io::Error::other("a previous request is still pending; refusing to overwrite the block"));
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        if mem.read_u64(BLOCK + B_STATUS)? == STATUS_DONE {
            return Err(io::Error::other("a previous request completed late; its reply was discarded, retry is safe"));
        }
    }

    // Status, handler, ctx pointer, reply cells, ctx header, raw reply area.
    let ctx = BLOCK + B_CTX;
    let mut batch = Vec::with_capacity(0x50);
    batch.extend_from_slice(&0u64.to_le_bytes()); // status := 0
    batch.extend_from_slice(&handler_va.to_le_bytes()); // handler
    batch.extend_from_slice(&ctx.to_le_bytes()); // ctxptr
    batch.extend_from_slice(&0u64.to_le_bytes()); // ret0
    batch.extend_from_slice(&0u64.to_le_bytes()); // ret1
    batch.extend_from_slice(&(BLOCK + B_ARGS).to_le_bytes()); // ctx.args
    batch.extend_from_slice(&(BLOCK + B_RAW0).to_le_bytes()); // ctx.ret
    let mut argcpad = [0u8; 8];
    argcpad[..4].copy_from_slice(&(args.len() as u32).to_le_bytes());
    batch.extend_from_slice(&argcpad);
    batch.extend_from_slice(&[0u8; 16]); // raw0/raw1
    mem.write_at(BLOCK + B_STATUS, &batch)?;

    // Zero the whole argument window first: several native wrappers in this
    // build read a fixed number of slots regardless of argc, so stale slots
    // from a previous request must never be visible to the handler.
    let mut argbuf = vec![0u8; ARG_MAX * 8];
    for (i, a) in args.iter().enumerate() {
        argbuf[i * 8..i * 8 + 8].copy_from_slice(&a.to_le_bytes());
    }
    mem.write_at(BLOCK + B_ARGS, &argbuf)?;

    // One aligned 64-bit store releases the request to the next script tick.
    mem.write_at(BLOCK + B_GO, &1u64.to_le_bytes())?;

    let start = Instant::now();
    loop {
        if mem.read_u64(BLOCK + B_STATUS)? == STATUS_DONE {
            break;
        }
        if start.elapsed() >= timeout {
            let _ = mem.write_at(BLOCK + B_GO, &0u64.to_le_bytes());
            let mut late = false;
            let settle = Instant::now();
            while settle.elapsed() < Duration::from_millis(100) {
                if mem.read_u64(BLOCK + B_STATUS).unwrap_or(0) == STATUS_DONE {
                    late = true;
                    break;
                }
                std::thread::sleep(Duration::from_micros(500));
            }
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "trampoline request timed out after {} ms (handler RVA {handler_rva:#x}); \
                     pending flag cleared, late_completion={late}",
                    timeout.as_millis()
                ),
            ));
        }
        std::thread::sleep(Duration::from_micros(250));
    }
    let lo = mem.read_u64(BLOCK + B_RET0)?;
    let hi = mem.read_u64(BLOCK + B_RET1)?;
    Ok(((hi as u128) << 64) | lo as u128)
}

/// Resolve a native hash through native.rs and fire it on the script tick.
pub fn request_hash(pid: u32, hash: u64, args: &[u64]) -> io::Result<u128> {
    let rva = crate::native::handler(hash)
        .ok_or_else(|| io::Error::other(format!("native {hash:#018x} is not in the handler table")))?;
    request(pid, rva, args)
}

/// Small handle for callers that want to keep the pid around.
pub struct Trampoline {
    pub pid: u32,
}

impl Trampoline {
    pub fn attach(pid: u32) -> io::Result<Trampoline> {
        Memory::attach(pid)?;
        Ok(Trampoline { pid })
    }

    pub fn install(&self) -> io::Result<String> {
        install(self.pid)
    }

    pub fn uninstall(&self) -> io::Result<String> {
        uninstall(self.pid)
    }

    pub fn status(&self) -> io::Result<Status> {
        status(self.pid)
    }

    pub fn request(&self, handler_rva: u32, args: &[u64]) -> io::Result<u128> {
        request(self.pid, handler_rva, args)
    }

    pub fn request_hash(&self, hash: u64, args: &[u64]) -> io::Result<u128> {
        request_hash(self.pid, hash, args)
    }
}

// ---------------------------------------------------------------------------
// Argument helpers (same ABI as the documented CallContext).
// ---------------------------------------------------------------------------

pub fn f32_bits(v: f32) -> u64 {
    v.to_bits() as u64
}

pub fn pack_xy(x: f32, y: f32) -> u64 {
    (x.to_bits() as u64) | ((y.to_bits() as u64) << 32)
}

/// Vector3 arguments occupy two u64 slots: {x, y} packed, then {z, 0}.
pub fn vec3(x: f32, y: f32, z: f32) -> [u64; 2] {
    [pack_xy(x, y), z.to_bits() as u64]
}

// ===========================================================================
// Vehicle spawn through the script tick (gta6-menu-base Gta6.cpp port).
//
// The reference sequence, executed by the PS5 menu from its own script tick:
//
//   LookupModel(hash)             archetype hash map at g_base+0xE561800
//   StreamRequest(0x1908520)      (&req, &value, g_base+0xCC64B30, 0, 9, 1, 0, aux[16])
//   ready = req&0x3FFF && ReadyA(&req) && ReadyB(&req)      RVA 0x693730 / 0x685DF0
//   kLastCheatVehicle = 0x1FFFF; SpawnVehicleByHash64(hash) (RVA 0x5378380)
//   kLastCheatVehicle = 0x1FFFF; wait for the handle there
//   StreamRelease(&req)           RVA 0x6B9DA0
//
// Those engine functions are plain SysV C functions, while the trampoline
// handler ABI hands the handler a CallContext pointer in rdi. So every call
// below targets a 53-byte guest "SysV bridge" written into zero padding: it
// loads the target VA from args[0], the six register arguments from args[1..6],
// the two stack arguments from args[7..8], calls the target, stores rax in the
// trampoline reply slot and returns.
//
// Scratch (inside the rwxp guest image, below IMAGE_END and above the
// installer's checked span; verified zero before first use):
//   0x908F6B000  bridge thunk (53 bytes)
//   0x908F6B080  req u16, 0x84 pad, 0x88 value u32
//   0x908F6B090  aux[16]
//   0x908F6B0B0  entity Ref out (lo, hi)
//   0x908F6B100  pure-guest bridge self-test function (29 bytes)
//   0x908F6B150  bridge self-test result cell
//
// spawn_vehicle() assumes the hook is installed (the menu owns it when it runs)
// and returns io::Error("trampoline not installed") otherwise; it never runs gdb.
// ===========================================================================

pub const K_ARCHETYPE_MAP: u64 = 0xE561800;
pub const K_ARCH_ARRAY: u64 = 0xE758058;
pub const K_ARCH_STRIDE: u64 = 0xE758060;
pub const K_ARCH_VALID: u64 = 0xE758078;
pub const K_STREAM_REQUEST: u64 = 0x1908520;
pub const K_STREAM_READY_A: u64 = 0x693730;
pub const K_STREAM_READY_B: u64 = 0x685DF0;
pub const K_STREAM_RELEASE: u64 = 0x6B9DA0;
pub const K_STREAM_CTX_DEFAULT: u64 = 0xCC64B30;
pub const K_SPAWN_VEHICLE: u64 = 0x5378380;
pub const K_LAST_CHEAT_VEHICLE: u64 = 0xA753E4C;
pub const K_VEHICLE_POOL: u64 = 0xE799510;
pub const K_REF_OF: u64 = 0x8962F0;
pub const K_GET_ENTITY_MODEL: u64 = 0x6DEF2C9A2589560C;
pub const VEHICLE_STREAM_FLAGS: u64 = 9;
pub const VEHICLE_SENTINEL: u32 = 0x1FFFF;

pub const SPAWN_SCRATCH_RVA: u64 = 0x8F6B000;
pub const SPAWN_SCRATCH: u64 = GUEST_BASE + SPAWN_SCRATCH_RVA;
pub const SPAWN_SCRATCH_RVA_U32: u32 = 0x8F6B000;
pub const SPAWN_SCRATCH_LEN: usize = 0x200;
pub const SP_REQ: u64 = SPAWN_SCRATCH + 0x80;
pub const SP_VALUE: u64 = SPAWN_SCRATCH + 0x88;
pub const SP_AUX: u64 = SPAWN_SCRATCH + 0x90;
pub const SP_REF_OUT: u64 = SPAWN_SCRATCH + 0xB0;
pub const SP_GTEST: u64 = SPAWN_SCRATCH + 0x100;
pub const SP_GTEST_RESULT: u64 = SPAWN_SCRATCH + 0x150;
pub const SP_DATA_LO: usize = 0x80;
pub const SP_DATA_HI: usize = 0x160;
pub const SP_THUNK_LEN: usize = 53;

pub const K_PLAYER_PED: u64 = 0xDCDBCB0;
pub const K_LOCAL_PLAYER_VEH: u64 = 0xDCEBCE0;
pub const NATIVE_PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;
pub const N_SET_ENTITY_COORDS: u64 = 0xF9F5FD94F97BC258;
pub const N_SET_ENTITY_VELOCITY: u64 = 0x91692E90E3664484;
pub const N_SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F80AD8D9CCCDA;
pub const N_SET_PED_INTO_VEHICLE: u64 = 0xEE3A097B6582F6EB;
pub const N_SET_VEHICLE_ENGINE_ON: u64 = 0x3465D18749B305EB;
pub const N_GET_ENTITY_HEIGHT_ABOVE_GROUND: u64 = 0x5F709C16F2C4A451;
pub const N_SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION: u64 = 0x09FD360B8BF34B0C;

/// How a spawn should be finished after the model streamed in and the handler
/// appeared: drop it to the ground 3-5 m in front of the player, and/or put the
/// player into it (the reference menu's ground routine + seat warp).
#[derive(Clone, Copy, Debug)]
pub struct SpawnOptions {
    pub ground: bool,
    pub warp: bool,
}

impl Default for SpawnOptions {
    fn default() -> Self {
        SpawnOptions { ground: true, warp: false }
    }
}

fn read_u16(mem: &Memory, addr: u64) -> io::Result<u16> {
    let mut b = [0u8; 2];
    mem.read_at(addr, &mut b)?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32(mem: &Memory, addr: u64) -> io::Result<u32> {
    let mut b = [0u8; 4];
    mem.read_at(addr, &mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u32_opt(mem: &Memory, addr: u64) -> Option<u32> {
    read_u32(mem, addr).ok()
}

fn read_u64_opt(mem: &Memory, addr: u64) -> Option<u64> {
    mem.read_u64(addr).ok()
}

fn read_bytes_opt(mem: &Memory, addr: u64, len: usize) -> Option<Vec<u8>> {
    if addr == 0 || len == 0 || len > 1 << 20 {
        return None;
    }
    let mut b = vec![0u8; len];
    mem.read_at(addr, &mut b).ok()?;
    Some(b)
}

fn write_u32(mem: &Memory, addr: u64, v: u32) -> io::Result<()> {
    mem.write_at(addr, &v.to_le_bytes())
}

fn read_f32_opt(mem: &Memory, addr: u64) -> Option<f32> {
    let b = read_bytes_opt(mem, addr, 4)?;
    Some(f32::from_le_bytes(b[..4].try_into().unwrap()))
}

fn read_i16_opt(mem: &Memory, addr: u64) -> Option<i16> {
    let b = read_bytes_opt(mem, addr, 2)?;
    Some(i16::from_le_bytes(b[..2].try_into().unwrap()))
}

/// Reference GetPos(): absolute position, x/y are a 32 m grid + fraction.
pub fn entity_position(mem: &Memory, ent: u64) -> Option<(f32, f32, f32)> {
    if ent == 0 {
        return None;
    }
    let x = read_f32_opt(mem, ent + 0x70)? + 32.0 * read_i16_opt(mem, ent + 0x7C)? as f32;
    let y = read_f32_opt(mem, ent + 0x74)? + 32.0 * read_i16_opt(mem, ent + 0x7E)? as f32;
    let z = read_f32_opt(mem, ent + 0x78)?;
    Some((x, y, z))
}

/// Entity basis Y (forward) at +0x50, normalised in the xy plane.
pub fn entity_forward_xy(mem: &Memory, ent: u64) -> Option<(f32, f32)> {
    if ent == 0 {
        return None;
    }
    let fx = read_f32_opt(mem, ent + 0x50)?;
    let fy = read_f32_opt(mem, ent + 0x54)?;
    let len = (fx * fx + fy * fy).sqrt();
    if len > 0.0001 {
        Some((fx / len, fy / len))
    } else {
        Some((0.0, 1.0))
    }
}

/// Guest SysV bridge used as the trampoline handler for every engine call.
pub fn spawn_bridge_bytes() -> Vec<u8> {
    vec![
        0x53, // push rbx
        0x48, 0x8B, 0x5F, 0x08, // mov rbx, [rdi+8]    (ret slot)
        0x48, 0x8B, 0x07, // mov rax, [rdi]      (args base)
        0x4C, 0x8B, 0x18, // mov r11, [rax]      (target VA)
        0xFF, 0x70, 0x40, // push qword [rax+0x40]  (stack arg 2)
        0xFF, 0x70, 0x38, // push qword [rax+0x38]  (stack arg 1)
        0x48, 0x8B, 0x78, 0x08, // mov rdi, [rax+8]
        0x48, 0x8B, 0x70, 0x10, // mov rsi, [rax+0x10]
        0x48, 0x8B, 0x50, 0x18, // mov rdx, [rax+0x18]
        0x48, 0x8B, 0x48, 0x20, // mov rcx, [rax+0x20]
        0x4C, 0x8B, 0x40, 0x28, // mov r8,  [rax+0x28]
        0x4C, 0x8B, 0x48, 0x30, // mov r9,  [rax+0x30]
        0x41, 0xFF, 0xD3, // call r11
        0x48, 0x83, 0xC4, 0x10, // add rsp, 16
        0x48, 0x89, 0x03, // mov [rbx], rax
        0x5B, // pop rbx
        0xC3, // ret
    ]
}

fn spawn_bridge_ok(buf: &[u8]) -> bool {
    buf.len() >= SP_THUNK_LEN && buf[..SP_THUNK_LEN] == spawn_bridge_bytes()[..]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScratchKind {
    Zero,
    Ours,
    Foreign,
}

impl ScratchKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ScratchKind::Zero => "zero",
            ScratchKind::Ours => "ours",
            ScratchKind::Foreign => "foreign",
        }
    }
}

pub fn spawn_scratch_kind(mem: &Memory) -> io::Result<ScratchKind> {
    let mut buf = vec![0u8; SPAWN_SCRATCH_LEN];
    mem.read_at(SPAWN_SCRATCH, &mut buf)?;
    if buf.iter().all(|&b| b == 0) {
        return Ok(ScratchKind::Zero);
    }
    let thunk = spawn_bridge_bytes();
    // the thunk bytes are our own code; the gap after it and the tail after the
    // data block must be untouched zero
    let ours = buf[..SP_THUNK_LEN] == thunk[..]
        && buf[SP_THUNK_LEN..SP_DATA_LO].iter().all(|&b| b == 0)
        && buf[SP_DATA_HI..].iter().all(|&b| b == 0);
    Ok(if ours { ScratchKind::Ours } else { ScratchKind::Foreign })
}

fn prepare_spawn_scratch(mem: &Memory, value: u32) -> io::Result<ScratchKind> {
    let kind = spawn_scratch_kind(mem)?;
    if kind == ScratchKind::Foreign {
        return Err(io::Error::other(format!(
            "spawn scratch at {SPAWN_SCRATCH:#x} holds foreign bytes; refusing to write"
        )));
    }
    mem.write_at(SPAWN_SCRATCH, &spawn_bridge_bytes())?;
    mem.write_at(SPAWN_SCRATCH + SP_DATA_LO as u64, &vec![0u8; SP_DATA_HI - SP_DATA_LO])?;
    mem.write_at(SP_VALUE, &value.to_le_bytes())?;
    let mut back = vec![0u8; SP_DATA_HI];
    mem.read_at(SPAWN_SCRATCH, &mut back)?;
    if !spawn_bridge_ok(&back) {
        return Err(io::Error::other("spawn scratch bridge write verification failed"));
    }
    if read_u32(mem, SP_VALUE)? != value {
        return Err(io::Error::other("spawn scratch value write verification failed"));
    }
    Ok(kind)
}

fn ensure_spawn_mode(mem: &Memory) -> io::Result<()> {
    let mut site = [0u8; 5];
    mem.read_at(SITE, &mut site)?;
    match call_target(&site) {
        Some(t) if t == STUB => Ok(()),
        _ => Err(io::Error::other(
            "trampoline not installed: the menu/gtavicall must install the hook first".to_string(),
        )),
    }
}

/// Call engine function target_va inside the script tick with up to eight SysV
/// arguments, through the guest bridge.
pub fn spawn_sysv_call(pid: u32, target_va: u64, args: &[u64], timeout: Duration) -> io::Result<u64> {
    if args.len() > 8 {
        return Err(io::Error::other(format!("spawn_sysv_call: {} args (max 8)", args.len())));
    }
    let mut slots = [0u64; 9];
    slots[0] = target_va;
    for (i, a) in args.iter().enumerate() {
        slots[i + 1] = *a;
    }
    let v = request_timeout(pid, SPAWN_SCRATCH_RVA_U32, &slots, timeout)?;
    Ok(v as u64)
}

pub struct ModelLookup {
    pub value: u32,
    pub slot: u32,
    pub kind: i32,
    pub arch: u64,
    pub arch_valid: bool,
    pub buckets: u32,
    pub bucket_off: u64,
    pub bucket_n: u32,
}

pub enum LookupResult {
    Found(ModelLookup),
    Excluded(u32),
    NotFound,
}

/// Reference LookupModel(): archetype hash map.
///   map + 0x04 bucket count, buckets stride 0x58 from map + 0x08:
///     +0x04 count, +0x08 u64* keys, +0x18 u32* values, +0x24 excluded count,
///     +0x28 u32* excluded, +0x48 u8* secondary array, +0x50 u16 secondary count
/// The value is assigned per launch, so this must run on the live map each time.
pub fn lookup_model(pid: u32, hash: u64) -> io::Result<LookupResult> {
    let mem = Memory::attach(pid)?;
    let map = GUEST_BASE + K_ARCHETYPE_MAP;
    let buckets = read_u32(&mem, map + 4)?;
    if buckets == 0 || buckets > 1_000_000 {
        return Err(io::Error::other(format!("archetype map bucket count {buckets} is implausible")));
    }
    let bucket_off = (hash % buckets as u64) * 0x58;
    let b = map + 8 + bucket_off;
    let n = read_u32(&mem, b + 4).unwrap_or(0);
    let mut value: Option<u32> = None;
    if n > 0 && n <= 4096 {
        if let (Some(keys), Some(vals)) = (read_u64_opt(&mem, b + 8), read_u64_opt(&mem, b + 0x18)) {
            if keys != 0 && vals != 0 {
                if let (Some(kb), Some(vb)) =
                    (read_bytes_opt(&mem, keys, 8 * n as usize), read_bytes_opt(&mem, vals, 4 * n as usize))
                {
                    for i in 0..n as usize {
                        let k = u64::from_le_bytes(kb[i * 8..i * 8 + 8].try_into().unwrap());
                        if k == hash {
                            value = Some(u32::from_le_bytes(vb[i * 4..i * 4 + 4].try_into().unwrap()));
                            break;
                        }
                    }
                }
            }
        }
    }
    if value.is_none() {
        let arr = read_u64_opt(&mem, b + 0x48).unwrap_or(0);
        let cnt = read_u16(&mem, b + 0x50).unwrap_or(0);
        if arr != 0 && cnt > 0 && cnt <= 4096 {
            if let Some(ab) = read_bytes_opt(&mem, arr, 16 * cnt as usize) {
                for i in 0..cnt as usize {
                    let k = u64::from_le_bytes(ab[i * 16..i * 16 + 8].try_into().unwrap());
                    if k == hash {
                        value = Some(u32::from_le_bytes(ab[i * 16 + 8..i * 16 + 12].try_into().unwrap()));
                        break;
                    }
                }
            }
        }
    }
    let value = match value {
        Some(v) => v,
        None => return Ok(LookupResult::NotFound),
    };
    let ex = read_u32_opt(&mem, b + 0x24).unwrap_or(0);
    let exl = read_u64_opt(&mem, b + 0x28).unwrap_or(0);
    if ex > 0 && ex <= 4096 && exl != 0 {
        if let Some(eb) = read_bytes_opt(&mem, exl, 4 * ex as usize) {
            for i in 0..ex as usize {
                let e = u32::from_le_bytes(eb[i * 4..i * 4 + 4].try_into().unwrap());
                if ((value ^ e) & 0x3FFFFF) == 0 {
                    return Ok(LookupResult::Excluded(value));
                }
            }
        }
    }
    let slot = value & 0x3FFFFF;
    let mut arch = 0u64;
    let mut kind = -1i32;
    let mut arch_valid = false;
    let arr = read_u64_opt(&mem, GUEST_BASE + K_ARCH_ARRAY).unwrap_or(0);
    let stride = read_u32_opt(&mem, GUEST_BASE + K_ARCH_STRIDE).unwrap_or(0);
    let validp = read_u64_opt(&mem, GUEST_BASE + K_ARCH_VALID).unwrap_or(0);
    if arr != 0 && stride != 0 {
        if validp != 0 {
            if let Some(bit) = read_bytes_opt(&mem, validp + (slot >> 3) as u64, 1) {
                arch_valid = (bit[0] & (1u8 << (slot & 7))) != 0;
            }
        }
        if let Some(a) = read_u64_opt(&mem, arr + slot as u64 * stride as u64) {
            arch = a;
            if arch != 0 {
                if let Some(k) = read_u32_opt(&mem, arch + 153) {
                    kind = (k & 7) as i32;
                }
            }
        }
    }
    Ok(LookupResult::Found(ModelLookup {
        value,
        slot,
        kind,
        arch,
        arch_valid,
        buckets,
        bucket_off,
        bucket_n: n,
    }))
}

pub struct SpawnEnt {
    pub obj: u64,
    pub arch: u64,
    pub stored_handle: u32,
}

/// Reference ResolveVehicle(): pool +0x00 base, +0x08 stride, +0x0C capacity;
/// base + (handle & 0x1FFFF) * stride + 0x9C holds the handle.
pub fn resolve_vehicle(mem: &Memory, handle: u32) -> io::Result<Option<SpawnEnt>> {
    let pool = read_u64_opt(mem, GUEST_BASE + K_VEHICLE_POOL).unwrap_or(0);
    if pool == 0 {
        return Ok(None);
    }
    let base = read_u64_opt(mem, pool).unwrap_or(0);
    let stride = read_u32_opt(mem, pool + 8).unwrap_or(0);
    let cap = read_u32_opt(mem, pool + 0xC).unwrap_or(0);
    let slot = (handle & 0x1FFFF) as u64;
    if base == 0 || stride == 0 || slot >= cap as u64 {
        return Ok(None);
    }
    let obj = base + slot * stride as u64;
    let stored = match read_u32_opt(mem, obj + 0x9C) {
        Some(v) => v,
        None => return Ok(None),
    };
    let arch = read_u64_opt(mem, obj + 0x20).unwrap_or(0);
    if (stored & 0x1FFFF) != (handle & 0x1FFFF) {
        return Ok(None);
    }
    Ok(Some(SpawnEnt { obj, arch, stored_handle: stored }))
}

/// Reference RefOf(): entity pointer -> 128-bit script reference (two slots).
pub fn spawn_ref_of(pid: u32, mem: &Memory, ent_ptr: u64) -> io::Result<Option<(u64, u64)>> {
    mem.write_at(SP_REF_OUT, &[0u8; 16])?;
    spawn_sysv_call(pid, GUEST_BASE + K_REF_OF, &[ent_ptr, SP_REF_OUT, 2], Duration::from_millis(1500))?;
    let lo = mem.read_u64(SP_REF_OUT)?;
    let hi = mem.read_u64(SP_REF_OUT + 8)?;
    if lo == 0 && hi == 0 {
        Ok(None)
    } else {
        Ok(Some((lo, hi)))
    }
}

/// Reference ModelHashOfEntity(): walk the whole archetype map and return the
/// registered hash whose archetype slot points at arch.
pub fn scan_model_hash(mem: &Memory, arch: u64) -> io::Result<Option<u64>> {
    if arch == 0 {
        return Ok(None);
    }
    let arr = read_u64_opt(mem, GUEST_BASE + K_ARCH_ARRAY).unwrap_or(0);
    let stride = read_u32_opt(mem, GUEST_BASE + K_ARCH_STRIDE).unwrap_or(0);
    if arr == 0 || stride == 0 {
        return Ok(None);
    }
    let map = GUEST_BASE + K_ARCHETYPE_MAP;
    let buckets = read_u32(mem, map + 4)?;
    if buckets == 0 || buckets > 1_000_000 {
        return Ok(None);
    }
    for bi in 0..buckets as u64 {
        let b = map + 8 + bi * 0x58;
        let hdr = match read_bytes_opt(mem, b, 0x58) {
            Some(h) => h,
            None => return Ok(None),
        };
        let n = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let keys = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
        let vals = u64::from_le_bytes(hdr[0x18..0x20].try_into().unwrap());
        if n > 0 && n <= 4096 && keys != 0 && vals != 0 {
            if let (Some(kb), Some(vb)) =
                (read_bytes_opt(mem, keys, 8 * n as usize), read_bytes_opt(mem, vals, 4 * n as usize))
            {
                for i in 0..n as usize {
                    let v = u32::from_le_bytes(vb[i * 4..i * 4 + 4].try_into().unwrap());
                    let cell = arr + (v as u64 & 0x3FFFFF) * stride as u64;
                    if read_u64_opt(mem, cell) == Some(arch) {
                        return Ok(Some(u64::from_le_bytes(kb[i * 8..i * 8 + 8].try_into().unwrap())));
                    }
                }
            }
        }
        let arr2 = u64::from_le_bytes(hdr[0x48..0x50].try_into().unwrap());
        let cnt = u16::from_le_bytes(hdr[0x50..0x52].try_into().unwrap());
        if arr2 != 0 && cnt > 0 && cnt <= 4096 {
            if let Some(ab) = read_bytes_opt(mem, arr2, 16 * cnt as usize) {
                for i in 0..cnt as usize {
                    let v = u32::from_le_bytes(ab[i * 16 + 8..i * 16 + 12].try_into().unwrap());
                    let cell = arr + (v as u64 & 0x3FFFFF) * stride as u64;
                    if read_u64_opt(mem, cell) == Some(arch) {
                        return Ok(Some(u64::from_le_bytes(ab[i * 16..i * 16 + 8].try_into().unwrap())));
                    }
                }
            }
        }
    }
    Ok(None)
}

pub fn stream_ready(pid: u32) -> io::Result<Option<(u64, u64)>> {
    let a = spawn_sysv_call(pid, GUEST_BASE + K_STREAM_READY_A, &[SP_REQ], Duration::from_millis(800))?;
    let b = spawn_sysv_call(pid, GUEST_BASE + K_STREAM_READY_B, &[SP_REQ], Duration::from_millis(800))?;
    Ok(if a != 0 && b != 0 { Some((a, b)) } else { None })
}

pub fn stream_request(pid: u32, mem: &Memory) -> io::Result<(u16, u32)> {
    let ctx = GUEST_BASE + K_STREAM_CTX_DEFAULT;
    let args = [SP_REQ, SP_VALUE, ctx, 0, VEHICLE_STREAM_FLAGS, 1, 0, SP_AUX];
    spawn_sysv_call(pid, GUEST_BASE + K_STREAM_REQUEST, &args, Duration::from_millis(2000))?;
    Ok((read_u16(mem, SP_REQ)?, read_u32(mem, SP_VALUE)?))
}

pub fn stream_release(pid: u32) -> io::Result<()> {
    spawn_sysv_call(pid, GUEST_BASE + K_STREAM_RELEASE, &[SP_REQ], Duration::from_millis(1500))?;
    Ok(())
}

pub struct SpawnReport {
    pub handle: u32,
    pub model_hash: u64,
    pub value: u32,
    pub captured_ms: u128,
    /// ground placement ran and the natives were accepted
    pub placed: bool,
    /// the player was seated in the new vehicle
    pub warped: bool,
}

type Say<'a> = &'a mut dyn FnMut(&str);

fn wait_stream_ready(pid: u32, mem: &Memory, budget: Duration, say: Say) -> io::Result<bool> {
    let start = Instant::now();
    let mut attempts = 0u32;
    let mut last_print = Instant::now();
    while start.elapsed() < budget {
        attempts += 1;
        let req = read_u16(mem, SP_REQ).unwrap_or(0);
        if req & 0x3FFF != 0 {
            match stream_ready(pid) {
                Ok(Some((a, b))) => {
                    say(&format!(
                        "TRAMP-SPAWN ready=true after_ms={} attempts={attempts} readyA={a:#x} readyB={b:#x} req={req:#06x}",
                        start.elapsed().as_millis()
                    ));
                    return Ok(true);
                }
                Ok(None) => {}
                Err(e) => {
                    if start.elapsed().as_millis() > 150 {
                        say(&format!("TRAMP-SPAWN ready_retry error={e}"));
                    }
                }
            }
        } else {
            say(&format!(
                "TRAMP-SPAWN stream request returned no valid req (req={req:#06x}); waiting for the engine to fill it"
            ));
            std::thread::sleep(Duration::from_millis(200));
        }
        if last_print.elapsed() > Duration::from_millis(700) {
            last_print = Instant::now();
            let req = read_u16(mem, SP_REQ).unwrap_or(0);
            say(&format!(
                "TRAMP-SPAWN ready_poll attempts={attempts} elapsed_ms={} req={req:#06x}",
                start.elapsed().as_millis()
            ));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(false)
}

fn spawn_cleanup(pid: u32, mem: &Memory, req: u16, say: Say) {
    if req & 0x3FFF != 0 {
        match stream_release(pid) {
            Ok(()) => say("TRAMP-SPAWN cleanup stream_release ok"),
            Err(e) => say(&format!("TRAMP-SPAWN cleanup stream_release FAILED: {e}")),
        }
    }
    let _ = write_u32(mem, GUEST_BASE + K_LAST_CHEAT_VEHICLE, VEHICLE_SENTINEL);
}

fn spawn_verify(pid: u32, mem: &Memory, handle: u32, want_hash: u64, want_value: u32, say: Say) {
    match resolve_vehicle(mem, handle) {
        Ok(Some(ent)) => {
            say(&format!(
                "TRAMP-SPAWN entity resolved=true obj={:#x} stored_handle={:#x} arch={:#x}",
                ent.obj, ent.stored_handle, ent.arch
            ));
            let arr = read_u64_opt(mem, GUEST_BASE + K_ARCH_ARRAY).unwrap_or(0);
            let stride = read_u32_opt(mem, GUEST_BASE + K_ARCH_STRIDE).unwrap_or(0);
            if arr != 0 && stride != 0 && ent.arch != 0 {
                let expected = read_u64_opt(mem, arr + (want_value as u64 & 0x3FFFFF) * stride as u64).unwrap_or(0);
                say(&format!(
                    "TRAMP-SPAWN entity arch_matches_model={} expected_arch={expected:#x}",
                    expected == ent.arch
                ));
            }
            match spawn_ref_of(pid, mem, ent.obj) {
                Ok(Some((lo, hi))) => {
                    say(&format!("TRAMP-SPAWN ref lo={lo:#x} hi={hi:#x}"));
                    match request_hash(pid, K_GET_ENTITY_MODEL, &[lo, hi]) {
                        Ok(v) => {
                            let m = v as u64;
                            say(&format!(
                                "TRAMP-SPAWN model_native={m:#018x} matches_requested={}",
                                m == want_hash
                            ));
                        }
                        Err(e) => say(&format!("TRAMP-SPAWN model_native FAILED: {e}")),
                    }
                }
                Ok(None) => say("TRAMP-SPAWN ref FAILED: RefOf returned 0/0"),
                Err(e) => say(&format!("TRAMP-SPAWN ref FAILED: {e}")),
            }
            let t = Instant::now();
            match scan_model_hash(mem, ent.arch) {
                Ok(Some(h)) => say(&format!(
                    "TRAMP-SPAWN model_scanned={h:#018x} matches_requested={} scan_ms={}",
                    h == want_hash,
                    t.elapsed().as_millis()
                )),
                Ok(None) => say(&format!("TRAMP-SPAWN model_scanned=none scan_ms={}", t.elapsed().as_millis())),
                Err(e) => say(&format!("TRAMP-SPAWN model_scanned FAILED: {e}")),
            }
        }
        Ok(None) => say(&format!(
            "TRAMP-SPAWN entity resolved=false (handle {handle:#x} not in the vehicle pool)"
        )),
        Err(e) => say(&format!("TRAMP-SPAWN entity verify FAILED: {e}")),
    }
}

/// Wait until the new handle is resolvable in the vehicle pool (the spawner
/// allocates asynchronously after writing kLastCheatVehicle).
fn wait_pool_entity(mem: &Memory, handle: u32, budget: Duration) -> Option<SpawnEnt> {
    let start = Instant::now();
    while start.elapsed() < budget {
        match resolve_vehicle(mem, handle) {
            Ok(Some(e)) if e.arch != 0 => return Some(e),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    resolve_vehicle(mem, handle).ok().flatten()
}

fn height_above_ground(pid: u32, lo: u64, hi: u64) -> Option<f32> {
    match request_hash(pid, N_GET_ENTITY_HEIGHT_ABOVE_GROUND, &[lo, hi, 1]) {
        Ok(v) => Some(f32::from_bits(v as u32)),
        Err(_) => None,
    }
}

/// Land the newly spawned vehicle: 3-5 m in front of the player, wheels on the
/// ground.
///
/// The cheat spawner drops the vehicle at the player's 3D position and the engine
/// may hold it frozen until its collision streams in ("floating car" symptom), so
/// this does what the reference ScriptGround does and closes the loop on it:
///   1. SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION(veh, false) + engine on
///   2. SET_ENTITY_COORDS to player_pos + forward*4 at the player's z
///   3. repeat up to 8 times: SET_ENTITY_VELOCITY(0,0,-3) and
///      SET_VEHICLE_ON_GROUND_PROPERLY, then measure
///      GET_ENTITY_HEIGHT_ABOVE_GROUND; stop when it is <= 1.2 m (= chassis on
///      its wheels), otherwise lower the entity by the excess and try again.
/// Returns the final height above ground.
fn place_vehicle_on_ground(pid: u32, mem: &Memory, veh: &SpawnEnt, say: Say) -> io::Result<f32> {
    let dist = 4.0f32;
    let Some((lo, hi)) = spawn_ref_of(pid, mem, veh.obj)? else {
        return Err(io::Error::other("no script ref for the new vehicle"));
    };
    // 1) let physics take over: a freshly spawned vehicle can wait on collision.
    match request_hash(pid, N_SET_ENTITY_SHOULD_FREEZE_WAITING_ON_COLLISION, &[lo, hi, 0]) {
        Ok(_) => say("TRAMP-SPAWN place unfreeze_collision=true"),
        Err(e) => say(&format!("TRAMP-SPAWN place unfreeze_collision FAILED: {e}")),
    }
    match request_hash(pid, N_SET_VEHICLE_ENGINE_ON, &[lo, hi, 1, 1, 0]) {
        Ok(_) => say("TRAMP-SPAWN place engine_on=true"),
        Err(e) => say(&format!("TRAMP-SPAWN place engine_on FAILED: {e}")),
    }
    // 2) move it in front of the player (only if the player exists)
    let ped = read_u64_opt(mem, GUEST_BASE + K_PLAYER_PED).unwrap_or(0);
    if ped != 0 {
        if let (Some((px, py, pz)), Some((fx, fy))) = (entity_position(mem, ped), entity_forward_xy(mem, ped)) {
            let nx = px + fx * dist;
            let ny = py + fy * dist;
            request_hash(
                pid,
                N_SET_ENTITY_COORDS,
                &[lo, hi, pack_xy(nx, ny), pz.to_bits() as u64, 1, 1, 1, 0],
            )?;
            say(&format!(
                "TRAMP-SPAWN place coords in_front_m={dist} player=({px:.2},{py:.2},{pz:.2}) target=({nx:.2},{ny:.2},{pz:.2})"
            ));
        }
    }
    // 3) feedback loop: downward nudge + on-ground snap, check the height
    let mut last_h = f32::NAN;
    for attempt in 1..=8u32 {
        request_hash(
            pid,
            N_SET_ENTITY_VELOCITY,
            &[lo, hi, pack_xy(0.0, 0.0), (-3.0f32).to_bits() as u64],
        )?;
        request_hash(pid, N_SET_VEHICLE_ON_GROUND_PROPERLY, &[lo, hi, 1, 0, 0])?;
        std::thread::sleep(Duration::from_millis(260));
        let h = height_above_ground(pid, lo, hi).unwrap_or(0.0);
        last_h = h;
        say(&format!("TRAMP-SPAWN place attempt={attempt} height_above_ground={h:.2}"));
        if h.is_finite() && h <= 1.2 {
            return Ok(h);
        }
        if h.is_finite() && h > 1.2 {
            // still in the air: lower the entity by the excess, then let the next
            // round's velocity/on-ground finish the job
            if let Some((x, y, z)) = entity_position(mem, veh.obj) {
                let nz = z - (h - 0.6);
                let _ = request_hash(
                    pid,
                    N_SET_ENTITY_COORDS,
                    &[lo, hi, pack_xy(x, y), nz.to_bits() as u64, 1, 1, 1, 0],
                );
            }
        }
    }
    Err(io::Error::other(format!(
        "vehicle still {last_h:.2} m above ground after 8 attempts"
    )))
}

/// Warp the player into the spawned vehicle with SET_PED_INTO_VEHICLE./// Warp the player into the spawned vehicle with SET_PED_INTO_VEHICLE.
///
/// The player ref comes from the PLAYER_PED_ID native (the ref the game hands
/// out; the reference's NatWarpLast does the same), the vehicle ref from the
/// engine RefOf. -1 (any/driver) is tried first, then seat 0; after each call we
/// read kLocalPlayerVeh and retry a few times, because a vehicle that was just
/// spawned by the cheat spawner may not be seatable on the first tick.
fn warp_into_vehicle(pid: u32, mem: &Memory, veh: &SpawnEnt, say: Say) -> io::Result<()> {
    let ped = read_u64_opt(mem, GUEST_BASE + K_PLAYER_PED).unwrap_or(0);
    let mut pref: Option<(u64, u64)> = None;
    if let Ok(v) = request_hash(pid, NATIVE_PLAYER_PED_ID, &[]) {
        let lo = v as u64;
        let hi = (v >> 64) as u64;
        if lo != 0 || hi != 0 {
            pref = Some((lo, hi));
        }
    }
    if pref.is_none() && ped != 0 {
        pref = spawn_ref_of(pid, mem, ped)?;
    }
    let Some((plo, phi)) = pref else {
        return Err(io::Error::other("no player ped ref (PLAYER_PED_ID and RefOf both empty)"));
    };
    let Some((vlo, vhi)) = spawn_ref_of(pid, mem, veh.obj)? else {
        return Err(io::Error::other("no script ref for the vehicle"));
    };
    say(&format!(
        "TRAMP-SPAWN warp refs ped={plo:#x}/{phi:#x} veh={vlo:#x}/{vhi:#x}"
    ));
    let mut last_seat = 0i64;
    for attempt in 1..=4u32 {
        for seat in [-1i64, 0i64] {
            last_seat = seat;
            request_hash(pid, N_SET_PED_INTO_VEHICLE, &[plo, phi, vlo, vhi, seat as u64])?;
            std::thread::sleep(Duration::from_millis(220));
            let in_veh = read_u64_opt(mem, GUEST_BASE + K_LOCAL_PLAYER_VEH).unwrap_or(0);
            if in_veh != 0 && (in_veh & 0x1FFFF) == (veh.obj as u64 & 0x1FFFF) {
                say(&format!(
                    "TRAMP-SPAWN warp seated=true attempt={attempt} seat={seat} kLocalPlayerVeh={in_veh:#x}"
                ));
                return Ok(());
            }
            if in_veh == 0 && attempt > 1 {
                // still on foot: keep trying the other seat / next attempt
            }
        }
    }
    Err(io::Error::other(format!(
        "SET_PED_INTO_VEHICLE did not seat the player after 4 attempts (last seat {last_seat}, kLocalPlayerVeh={:#x})",
        read_u64_opt(mem, GUEST_BASE + K_LOCAL_PLAYER_VEH).unwrap_or(0)
    )))
}

/// Spawn one vehicle model on the script tick. THE HOOK MUST ALREADY BE
/// INSTALLED (phone_menu installs it for its lifetime; gtavicall does it in the
/// CLI wrapper). Returns the new vehicle handle.
pub fn spawn_vehicle(pid: u32, model_hash: u64) -> io::Result<u64> {
    spawn_vehicle_with(pid, model_hash, SpawnOptions::default())
}

/// Spawn with explicit finish options (ground placement / seat warp).
pub fn spawn_vehicle_with(pid: u32, model_hash: u64, opts: SpawnOptions) -> io::Result<u64> {
    spawn_vehicle_report(pid, model_hash, opts).map(|r| r.handle as u64)
}

/// Full result (handle + whether ground placement / the seat warp worked).
pub fn spawn_vehicle_report(pid: u32, model_hash: u64, opts: SpawnOptions) -> io::Result<SpawnReport> {
    let mut quiet = |_l: &str| {};
    spawn_vehicle_inner(pid, model_hash, opts, &mut quiet)
}

/// Same as spawn_vehicle but prints every TRAMP-SPAWN step (CLI / diagnostics).
pub fn spawn_vehicle_verbose(pid: u32, model_hash: u64) -> io::Result<u64> {
    spawn_vehicle_verbose_with(pid, model_hash, SpawnOptions::default())
}

/// Verbose spawn with explicit finish options (CLI --warp / --no-ground).
pub fn spawn_vehicle_verbose_with(pid: u32, model_hash: u64, opts: SpawnOptions) -> io::Result<u64> {
    let mut out = |l: &str| println!("{l}");
    spawn_vehicle_inner(pid, model_hash, opts, &mut out).map(|r| r.handle as u64)
}

fn spawn_vehicle_inner(
    pid: u32,
    model_hash: u64,
    opts: SpawnOptions,
    say: &mut dyn FnMut(&str),
) -> io::Result<SpawnReport> {
    say(&format!("TRAMP-SPAWN start hash={model_hash:#018x} pid={pid}"));
    let mem = Memory::attach(pid)?;
    ensure_spawn_mode(&mem)?;

    let lookup = match lookup_model(pid, model_hash)? {
        LookupResult::Found(l) => l,
        LookupResult::Excluded(v) => {
            return Err(io::Error::other(format!(
                "model {model_hash:#018x} is in the archetype map (value {v:#x}) but excluded by the reference lookup"
            )))
        }
        LookupResult::NotFound => {
            return Err(io::Error::other(format!(
                "model {model_hash:#018x} is not registered in the archetype map"
            )))
        }
    };
    say(&format!(
        "TRAMP-SPAWN model value={:#010x} slot={} kind={} arch={:#x} arch_valid={} buckets={} bucket_n={}",
        lookup.value, lookup.slot, lookup.kind, lookup.arch, lookup.arch_valid, lookup.buckets, lookup.bucket_n
    ));

    let scratch = prepare_spawn_scratch(&mem, lookup.value)?;
    say(&format!("TRAMP-SPAWN scratch kind={} value_written={:#010x}", scratch.as_str(), lookup.value));
    let (mut req, mut value) = stream_request(pid, &mem)?;
    say(&format!("TRAMP-SPAWN stream_request req={req:#06x} value_out={value:#010x}"));
    if req & 0x3FFF == 0 {
        std::thread::sleep(Duration::from_millis(200));
        let (r2, v2) = stream_request(pid, &mem)?;
        say(&format!("TRAMP-SPAWN stream_request_retry req={r2:#06x} value_out={v2:#010x}"));
        req = r2;
        value = v2;
    }
    if req & 0x3FFF == 0 {
        spawn_cleanup(pid, &mem, req, say);
        return Err(io::Error::other(format!("StreamRequest returned req={req:#06x}")));
    }
    let ready = match wait_stream_ready(pid, &mem, Duration::from_millis(6000), say) {
        Ok(r) => r,
        Err(e) => {
            spawn_cleanup(pid, &mem, req, say);
            return Err(io::Error::other(format!("ready polling failed: {e}")));
        }
    };
    if !ready {
        spawn_cleanup(pid, &mem, req, say);
        return Err(io::Error::other(format!("model did not stream in within 6 s (req={req:#06x})")));
    }

    let last = GUEST_BASE + K_LAST_CHEAT_VEHICLE;
    write_u32(&mem, last, VEHICLE_SENTINEL)?;
    say(&format!("TRAMP-SPAWN sentinel_pre=0x{VEHICLE_SENTINEL:x}"));
    let t = Instant::now();
    let spawn_ret = match spawn_sysv_call(pid, GUEST_BASE + K_SPAWN_VEHICLE, &[model_hash], Duration::from_millis(3000)) {
        Ok(r) => r,
        Err(e) => {
            spawn_cleanup(pid, &mem, req, say);
            return Err(io::Error::other(format!("SpawnVehicleByHash64 call failed: {e}")));
        }
    };
    write_u32(&mem, last, VEHICLE_SENTINEL)?;
    say(&format!(
        "TRAMP-SPAWN spawner rva={K_SPAWN_VEHICLE:#x} ret={spawn_ret:#x} elapsed_ms={} sentinel_post=0x{VEHICLE_SENTINEL:x}",
        t.elapsed().as_millis()
    ));

    let t = Instant::now();
    let mut handle = 0u32;
    while t.elapsed() < Duration::from_millis(8000) {
        let h = read_u32(&mem, last).unwrap_or(VEHICLE_SENTINEL);
        if h != VEHICLE_SENTINEL && h != 0 {
            handle = h;
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if handle == 0 {
        spawn_cleanup(pid, &mem, req, say);
        return Err(io::Error::other(format!(
            "no handle appeared in kLastCheatVehicle within 8 s (last={:#x})",
            read_u32(&mem, last).unwrap_or(0)
        )));
    }
    let captured_ms = t.elapsed().as_millis();
    say(&format!(
        "TRAMP-SPAWN handle={handle:#010x} capture_ms={captured_ms} handle_type={}",
        (handle >> 17) & 0x1F
    ));
    match stream_release(pid) {
        Ok(()) => say(&format!("TRAMP-SPAWN stream_release ok req={req:#06x}")),
        Err(e) => say(&format!("TRAMP-SPAWN stream_release FAILED: {e}")),
    }

    // finish: place it on the ground in front of the player and/or seat the player.
    // These are natives (the script-tick trampoline serves them like any other
    // menu native); a placement failure is reported but does not undo the spawn.
    let mut placed = false;
    let mut warped = false;
    if opts.ground || opts.warp {
        match wait_pool_entity(&mem, handle, Duration::from_millis(1200)) {
            Some(veh) => {
                if opts.ground {
                    match place_vehicle_on_ground(pid, &mem, &veh, say) {
                        Ok(h) => {
                            placed = true;
                            say(&format!("TRAMP-SPAWN placed=true height_above_ground={h:.2}"));
                        }
                        Err(e) => say(&format!("TRAMP-SPAWN placed=false FAILED: {e}")),
                    }
                }
                if opts.warp {
                    match warp_into_vehicle(pid, &mem, &veh, say) {
                        Ok(()) => {
                            warped = true;
                            say("TRAMP-SPAWN warped=true");
                        }
                        Err(e) => say(&format!("TRAMP-SPAWN warped=false FAILED: {e}")),
                    }
                }
            }
            None => say("TRAMP-SPAWN place skipped=true (handle not resolvable in the pool)"),
        }
    }

    spawn_verify(pid, &mem, handle, model_hash, lookup.value, say);
    say(&format!(
        "TRAMP-SPAWN OK hash={model_hash:#018x} handle={handle:#010x} value={value:#010x}"
    ));
    Ok(SpawnReport { handle, model_hash, value, captured_ms, placed, warped })
}

/// gtavicall tramp lookup / scratch / thunk / sysv helpers.
pub fn spawn_cmd_lookup(pid: u32, hash: u64) -> io::Result<()> {
    match lookup_model(pid, hash)? {
        LookupResult::Found(l) => println!(
            "TRAMP-LOOKUP hash={hash:#018x} found=true excluded=false value={:#010x} slot={} kind={} arch={:#x} arch_valid={} buckets={} bucket_off={:#x} bucket_n={}",
            l.value, l.slot, l.kind, l.arch, l.arch_valid, l.buckets, l.bucket_off, l.bucket_n
        ),
        LookupResult::Excluded(v) => println!(
            "TRAMP-LOOKUP hash={hash:#018x} found=true excluded=true value={v:#010x}"
        ),
        LookupResult::NotFound => {
            println!("TRAMP-LOOKUP hash={hash:#018x} found=false (not registered in its bucket)")
        }
    }
    Ok(())
}

pub fn spawn_cmd_scratch(pid: u32) -> io::Result<()> {
    let mem = Memory::attach(pid)?;
    let kind = spawn_scratch_kind(&mem)?;
    let req = read_u16(&mem, SP_REQ).unwrap_or(0);
    let value = read_u32(&mem, SP_VALUE).unwrap_or(0);
    println!(
        "TRAMP-SCRATCH addr={SPAWN_SCRATCH:#x} kind={} req={req:#06x} value={value:#010x} thunk_len={SP_THUNK_LEN}",
        kind.as_str()
    );
    Ok(())
}

/// Pure-guest bridge self-test: rax = ((rdi ^ rsi) + rdx + r8 + r9); *rcx = rax;
/// rax += [rsp+8] + [rsp+16]; ret. No engine code runs, so a failure can only be
/// a bug in the bridge; needs the hook installed.
pub fn spawn_cmd_thunk(pid: u32) -> io::Result<()> {
    let mem = Memory::attach(pid)?;
    ensure_spawn_mode(&mem)?;
    prepare_spawn_scratch(&mem, 0)?;
    let gtest: Vec<u8> = vec![
        0x48, 0x89, 0xF8, // mov rax, rdi
        0x48, 0x31, 0xF0, // xor rax, rsi
        0x48, 0x01, 0xD0, // add rax, rdx
        0x4C, 0x01, 0xC0, // add rax, r8
        0x4C, 0x01, 0xC8, // add rax, r9
        0x48, 0x89, 0x01, // mov [rcx], rax
        0x48, 0x03, 0x44, 0x24, 0x08, // add rax, [rsp+8]
        0x48, 0x03, 0x44, 0x24, 0x10, // add rax, [rsp+0x10]
        0xC3, // ret
    ];
    mem.write_at(SP_GTEST, &gtest)?;
    let gtest_off = (SP_GTEST - SPAWN_SCRATCH) as usize;
    let back = read_bytes_opt(&mem, SPAWN_SCRATCH, SP_DATA_HI).unwrap_or_default();
    if !spawn_bridge_ok(&back) || back[gtest_off..gtest_off + gtest.len()] != gtest[..] {
        return Err(io::Error::other("scratch write verification failed"));
    }
    let args = [0x1111u64, 0x0F0Fu64, 0x1000u64, SP_GTEST_RESULT, 0x0101u64, 0x0202u64, 0x0303u64, 0x0404u64];
    let expect_stored = (0x1111u64 ^ 0x0F0F) + 0x1000 + 0x0101 + 0x0202;
    let expect_ret = expect_stored.wrapping_add(0x0303).wrapping_add(0x0404);
    let t = Instant::now();
    let ret = spawn_sysv_call(pid, SP_GTEST, &args, Duration::from_millis(2000))?;
    let stored = mem.read_u64(SP_GTEST_RESULT)?;
    let pass = ret == expect_ret && stored == expect_stored;
    println!(
        "TRAMP-THUNK pass={pass} ret={ret:#x} expected_ret={expect_ret:#x} stored={stored:#x} expected_stored={expect_stored:#x} elapsed_ms={}",
        t.elapsed().as_millis()
    );
    if !pass {
        return Err(io::Error::other("bridge self-test mismatch".to_string()));
    }
    Ok(())
}

pub fn spawn_cmd_sysv(pid: u32, target_rva: u64, args: &[u64]) -> io::Result<()> {
    let mem = Memory::attach(pid)?;
    ensure_spawn_mode(&mem)?;
    let kind = spawn_scratch_kind(&mem)?;
    if kind == ScratchKind::Foreign {
        return Err(io::Error::other(format!("spawn scratch at {SPAWN_SCRATCH:#x} holds foreign bytes")));
    }
    if !spawn_bridge_ok(&read_bytes_opt(&mem, SPAWN_SCRATCH, SP_THUNK_LEN).unwrap_or_default()) {
        mem.write_at(SPAWN_SCRATCH, &spawn_bridge_bytes())?;
    }
    let t = Instant::now();
    let ret = spawn_sysv_call(pid, GUEST_BASE + target_rva, args, Duration::from_millis(3000))?;
    println!(
        "TRAMP-SYSV rva={target_rva:#x} argc={} ret={ret:#x} elapsed_ms={}",
        args.len(),
        t.elapsed().as_millis()
    );
    Ok(())
}

// ===========================================================================
// Player model change (the reference menus' "Player model" page).
//
// SET_PLAYER_MODEL 0x895CEAF912BFC7FF is a DEAD STUB in this build. Its handler
// (RVA 0x6C7D0A0, disassembled from the live image) only writes
// {u8 player, u32 0x1FFFF, u64 hash, u8 flag} into a 16-entry queue at
// 0x90A95EAB0 and returns. A full-image xref scan finds only the two producer
// wrappers referencing that table/counters (0x6C7D0A0 and 0x6C3A400); nothing
// consumes the queue and queued entries keep the 0x1FFFF ped-handle sentinel
// forever. That is why the reference menu never uses this native.
//
// The route that works (reference Gta6.cpp EngineCreatePed + SwapTakeControl,
// live-verified here) is entirely on the script tick through this trampoline:
//
//   1. StreamRequest(0x1908520) with the ped archetype value and flags 6
//      (kPedStreamFlags; vehicles use 9), then poll ReadyA/ReadyB as for spawn.
//   2. Fill a 0x170-byte descriptor with the game's own initializer (0x8794E0),
//      then set the fields exactly like Gta6.cpp EngineCreatePed:
//        [0x00]=5 u16, [0x04]=0 u32, [0x08]=33, [0x09]=0, [0x0C]=archetype value,
//        [0x40..0x50]=x,y,z+0.2,0, [0x60]=0, [0x61..0x63]=1, [0x64]=0, [0x6D]=1.
//   3. Ped_CreateFromDescriptor 0x2AF2290(desc, 1, functornull x4) -> handle.
//      Disassembly: rdi=descriptor, esi=second arg, [rdi+0xC]=archetype value;
//      the four 32-byte functors are stack struct arguments at [rbp+0x10/0x30/
//      0x50/0x70], so the call needs 16 zero stack qwords (see model_thunk).
//      The returned handle is PROVISIONAL - the real ped appears in the ped pool
//      (g_base+0xE799518) a frame or two later, sometimes under a different
//      handle, so resolve by slot+type and fall back to scanning the pool for
//      the archetype (reference FindPedWithArchetype), as this code does.
//   4. If a ped of the target model already exists in the world, skip 1-3 and
//      take control of it (reference SpawnControl shortcut; this is how going
//      back to a story body re-uses the original ped).
//   5. CHANGE_PLAYER_PED 0x0AB768C90340657C(Player 0, Entity ped, 0,0,0) -> BOOL
//      (ref from the engine RefOf 0x8962F0), CLEAR_PED_TASKS_IMMEDIATELY
//      0x8A0947B3918CD635, then verify: PLAYER_PED_ID + GET_ENTITY_MODEL must
//      report the requested hash (max ~4 s of polling, no retry loop on a bad
//      model).
//
// Live evidence (game 439151): Jason 0x6B13B6B43F959856 -> 0xFBF1DAE41545B75D
// verified; Mandy 0x95460BFDB3907738 created by the factory and verified;
// revert to Lucia took the existing body and verified; game stayed alive.
// ===========================================================================

pub const N_SET_PLAYER_MODEL: u64 = 0x895CEAF912BFC7FF;
pub const N_CREATE_PED: u64 = 0xC3A8018F37C83A00;
pub const K_PED_POOL: u64 = 0xE799518;
pub const E_PED_DESC_INIT: u64 = 0x8794E0;
pub const E_PED_CREATE_FROM_DESC: u64 = 0x2AF2290;
pub const PED_STREAM_FLAGS: u64 = 6;
pub const MODEL_DESC: u64 = SPAWN_SCRATCH + 0x200;
pub const MODEL_DESC_LEN: usize = 0x170;
pub const MODEL_THUNK: u64 = SPAWN_SCRATCH + 0x380;
pub const MODEL_THUNK_LEN: usize = 58;
pub const N_CHANGE_PLAYER_PED: u64 = 0x0AB768C90340657C;
pub const N_CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x8A0947B3918CD635;
pub const N_REQUEST_MODEL: u64 = 0x9DB903CF05D701C5;
pub const N_HAS_MODEL_LOADED: u64 = 0x622A2E49ED7C4747;
pub const N_IS_MODEL_VALID: u64 = 0xF848F103C6D37271;
pub const N_PLAYER_PED_ID: u64 = 0x6471F11FF69D8A77;

fn native_flag(pid: u32, hash: u64, args: &[u64]) -> io::Result<bool> {
    Ok((request_hash(pid, hash, args)? as u64) & 1 != 0)
}

/// The player's current 128-bit script ped ref from the PLAYER_PED_ID native.
pub fn player_ped_ref(pid: u32) -> io::Result<Option<(u64, u64)>> {
    if let Ok(v) = request_hash(pid, N_PLAYER_PED_ID, &[]) {
        let lo = v as u64;
        let hi = (v >> 64) as u64;
        if lo != 0 || hi != 0 {
            return Ok(Some((lo, hi)));
        }
    }
    Ok(None)
}

/// The player's current model hash (PLAYER_PED_ID + GET_ENTITY_MODEL).
pub fn current_player_model(pid: u32) -> io::Result<Option<u64>> {
    match player_ped_ref(pid)? {
        Some((lo, hi)) => Ok(ped_model(pid, lo, hi)),
        None => Ok(None),
    }
}

/// GET_ENTITY_MODEL for a ped ref (the native returns the 64-bit hash in slot 0).
pub fn ped_model(pid: u32, lo: u64, hi: u64) -> Option<u64> {
    match request_hash(pid, K_GET_ENTITY_MODEL, &[lo, hi]) {
        Ok(v) => Some(v as u64),
        Err(_) => None,
    }
}

/// The block after the spawn scratch (0x908F6B200..0x908F6B400) holds the ped
/// factory descriptor and the 16-stack-argument call thunk. It must be zero
/// before the first use (it is part of the same verified zero padding).
fn ensure_model_scratch(pid: u32, mem: &Memory) -> io::Result<()> {
    let mut buf = vec![0u8; 0x200];
    mem.read_at(SPAWN_SCRATCH + 0x200, &mut buf)?;
    let mut thunk = model_thunk_bytes();
    if buf.iter().all(|&b| b == 0) {
        mem.write_at(MODEL_THUNK, &thunk)?;
    } else {
        // our own thunk from an earlier model change in this process?
        let off = (MODEL_THUNK - (SPAWN_SCRATCH + 0x200)) as usize;
        let thunk_area = &buf[off..off + MODEL_THUNK_LEN];
        if thunk_area != thunk.as_slice() {
            return Err(io::Error::other(format!(
                "model scratch at {:#x} holds foreign bytes; refusing to write",
                SPAWN_SCRATCH + 0x200
            )));
        }
    }
    let mut back = vec![0u8; MODEL_THUNK_LEN];
    mem.read_at(MODEL_THUNK, &mut back)?;
    if back != thunk {
        return Err(io::Error::other("model factory thunk write verification failed"));
    }
    let _ = pid;
    Ok(())
}

/// Guest thunk for the Ped_CreateFromDescriptor call:
///   args[0] = target VA, args[1] = descriptor pointer, args[2] = second arg
///   call target(descriptor, second_arg, {0,0,0,0} x4 by value)
/// The four 32-byte null functors are passed on the stack (128 zero bytes), i.e.
/// the SysV struct-by-value layout the reference uses for 0x2AF2290.
pub fn model_thunk_bytes() -> Vec<u8> {
    let mut b: Vec<u8> = Vec::with_capacity(MODEL_THUNK_LEN);
    b.push(0x53); // push rbx
    b.extend_from_slice(&[0x48, 0x8B, 0x5F, 0x08]); // mov rbx,[rdi+8]  (reply slot)
    b.extend_from_slice(&[0x48, 0x8B, 0x07]); // mov rax,[rdi]    (args base)
    b.extend_from_slice(&[0x4C, 0x8B, 0x10]); // mov r10,[rax]    (target)
    b.extend_from_slice(&[0x4C, 0x8B, 0x58, 0x08]); // mov r11,[rax+8]  (descriptor)
    b.extend_from_slice(&[0x4C, 0x8B, 0x48, 0x10]); // mov r9,[rax+0x10] (int arg)
    b.extend_from_slice(&[0x31, 0xC0]); // xor eax,eax
    for _ in 0..16 {
        b.push(0x50); // push rax  (128 zero bytes of struct-by-value arguments)
    }
    b.extend_from_slice(&[0x4C, 0x89, 0xDF]); // mov rdi,r11
    b.extend_from_slice(&[0x4C, 0x89, 0xCE]); // mov rsi,r9
    b.extend_from_slice(&[0x41, 0xFF, 0xD2]); // call r10
    b.extend_from_slice(&[0x48, 0x81, 0xC4, 0x80, 0x00, 0x00, 0x00]); // add rsp,0x80
    b.extend_from_slice(&[0x48, 0x89, 0x03]); // mov [rbx],rax
    b.push(0x5B); // pop rbx
    b.push(0xC3); // ret
    b
}

fn model_thunk_ok(buf: &[u8]) -> bool {
    buf.len() >= MODEL_THUNK_LEN && buf[..MODEL_THUNK_LEN] == model_thunk_bytes()[..]
}

/// Pel_CreateFromDescriptor(desc, 1, null x4) -> ped handle.
fn factory_create_ped(pid: u32, desc: u64) -> io::Result<u32> {
    let v = request_timeout(
        pid,
        (MODEL_THUNK - GUEST_BASE) as u32,
        &[GUEST_BASE + E_PED_CREATE_FROM_DESC, desc, 1],
        Duration::from_millis(3000),
    )?;
    Ok(v as u32)
}

/// Reference ResolvePed(): a ped handle (type bits 3) in the ped pool at
/// g_base+0xE799518; the pool object's +0x9C word repeats the handle.
pub fn resolve_ped(mem: &Memory, handle: u32) -> Option<u64> {
    if (handle >> 17) & 0x1F != 3 {
        return None;
    }
    let pool = read_u64_opt(mem, GUEST_BASE + K_PED_POOL)?;
    if pool == 0 {
        return None;
    }
    let base = read_u64_opt(mem, pool)?;
    let stride = read_u32_opt(mem, pool + 8)?;
    let cap = read_u32_opt(mem, pool + 0xC)?;
    let slot = (handle & 0x1FFFF) as u64;
    if base == 0 || stride == 0 || slot >= cap as u64 {
        return None;
    }
    let obj = base + slot * stride as u64;
    if read_u32_opt(mem, obj + 0x9C)? != handle {
        return None;
    }
    if read_bytes_opt(mem, obj + 0x30, 1)?[0] != 3 {
        return None;
    }
    Some(obj)
}

/// Reference ResolvePed() tolerance: the handle generation bits may change
/// while the ped is being created, so match on the slot (low 17 bits) and the
/// ped type (3) only, and still require the type byte at +0x30 to be 3.
pub fn resolve_ped_slot(mem: &Memory, handle: u32) -> Option<u64> {
    let pool = read_u64_opt(mem, GUEST_BASE + K_PED_POOL)?;
    if pool == 0 {
        return None;
    }
    let base = read_u64_opt(mem, pool)?;
    let stride = read_u32_opt(mem, pool + 8)?;
    let cap = read_u32_opt(mem, pool + 0xC)?;
    let slot = (handle & 0x1FFFF) as u64;
    if base == 0 || stride == 0 || slot >= cap as u64 {
        return None;
    }
    let obj = base + slot * stride as u64;
    if read_u32_opt(mem, obj + 0x9C)? & 0x1FFFF != handle & 0x1FFFF {
        return None;
    }
    if read_bytes_opt(mem, obj + 0x30, 1)?[0] != 3 {
        return None;
    }
    Some(obj)
}

/// Scan the ped pool for a ped whose archetype pointer is arch (reference
/// FindPedWithArchetype fallback: the factory can commit the ped a few frames
/// later, or under a different handle than it returned).
pub fn find_ped_by_arch(mem: &Memory, arch: u64) -> Option<u64> {
    if arch == 0 {
        return None;
    }
    let pool = read_u64_opt(mem, GUEST_BASE + K_PED_POOL)?;
    let base = read_u64_opt(mem, pool)?;
    let stride = read_u32_opt(mem, pool + 8)?;
    let cap = read_u32_opt(mem, pool + 0xC)?;
    if base == 0 || stride == 0 || cap == 0 || cap > 4096 {
        return None;
    }
    for s in 0..cap as u64 {
        let obj = base + s * stride as u64;
        if read_u64_opt(mem, obj + 0x20) == Some(arch) && read_bytes_opt(mem, obj + 0x30, 1)?[0] == 3 {
            return Some(obj);
        }
    }
    None
}

/// StreamRequest with an explicit flags argument (6 for peds, 9 for vehicles).
fn stream_request_flags(pid: u32, mem: &Memory, flags: u64) -> io::Result<(u16, u32)> {
    let ctx = GUEST_BASE + K_STREAM_CTX_DEFAULT;
    let args = [SP_REQ, SP_VALUE, ctx, 0, flags, 1, 0, SP_AUX];
    spawn_sysv_call(pid, GUEST_BASE + K_STREAM_REQUEST, &args, Duration::from_millis(2000))?;
    Ok((read_u16(mem, SP_REQ)?, read_u32(mem, SP_VALUE)?))
}

pub struct ModelChange {
    pub before_ped: (u64, u64),
    pub after_ped: (u64, u64),
    pub before_model: u64,
    pub after_model: u64,
    pub queued_ms: u128,
    pub loaded_ms: u128,
}

/// Request a ped model and wait for the streamer (IS_MODEL_VALID,
/// REQUEST_MODEL, then HAS_MODEL_LOADED every 200 ms for up to 10 s).
pub fn ensure_model_loaded(pid: u32, model_hash: u64) -> io::Result<u128> {
    if !native_flag(pid, N_IS_MODEL_VALID, &[model_hash])? {
        return Err(io::Error::other(format!(
            "model {model_hash:#018x} is not valid in this build (IS_MODEL_VALID=false)"
        )));
    }
    request_hash(pid, N_REQUEST_MODEL, &[model_hash])?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(10000) {
        std::thread::sleep(Duration::from_millis(200));
        if native_flag(pid, N_HAS_MODEL_LOADED, &[model_hash])? {
            return Ok(start.elapsed().as_millis());
        }
    }
    Err(io::Error::other(format!(
        "model {model_hash:#018x} did not stream in within 10 s (HAS_MODEL_LOADED stayed false)"
    )))
}

/// Change the player body to model_hash. Verifies through GET_ENTITY_MODEL on
/// the live PLAYER_PED_ID ref; at most two SET_PLAYER_MODEL attempts (player
/// index 0, BOOL p2 = 1 then 0) so a bad model cannot be retried into a loop.
pub fn set_player_model(pid: u32, model_hash: u64) -> io::Result<ModelChange> {
    // The archetype must be a live ped (kind 6) before anything is created.
    let (value, arch_ptr) = match lookup_model(pid, model_hash)? {
        LookupResult::Found(l) if l.kind == 6 && l.arch_valid => (l.value, l.arch),
        LookupResult::Found(l) => {
            return Err(io::Error::other(format!(
                "model {model_hash:#018x} is not a loaded ped archetype (kind={}, arch_valid={})",
                l.kind, l.arch_valid
            )))
        }
        LookupResult::Excluded(v) => {
            return Err(io::Error::other(format!(
                "model {model_hash:#018x} is excluded (value {v:#x})"
            )))
        }
        LookupResult::NotFound => {
            return Err(io::Error::other(format!(
                "model {model_hash:#018x} is not registered in the archetype map"
            )))
        }
    };

    let before_ped = player_ped_ref(pid)?
        .ok_or_else(|| io::Error::other("PLAYER_PED_ID returned an empty ref (not in gameplay)"))?;
    let before_model = ped_model(pid, before_ped.0, before_ped.1).unwrap_or(0);
    if before_model == model_hash {
        return Ok(ModelChange {
            before_ped,
            after_ped: before_ped,
            before_model,
            after_model: before_model,
            queued_ms: 0,
            loaded_ms: 0,
        });
    }

    let mem = Memory::attach(pid)?;
    ensure_model_scratch(pid, &mem)?;
    let t0 = Instant::now();
    let ped_ptr = read_u64_opt(&mem, GUEST_BASE + K_PLAYER_PED).unwrap_or(0);

    // reference SpawnControl: if a ped of this model already exists in the
    // world, take control of it instead of creating another one (this is also
    // how switching back to a story body re-uses the original ped).
    if let Some(existing) = find_ped_by_arch(&mem, arch_ptr) {
        if existing != ped_ptr {
            if let Some((rlo, rhi)) = spawn_ref_of(pid, &mem, existing)? {
                println!(
                    "TRAMP-MODEL taking control of existing ped obj={existing:#x} handle={:#x}",
                    read_u32_opt(&mem, existing + 0x9C).unwrap_or(0)
                );
                let changed = (request_hash(pid, N_CHANGE_PLAYER_PED, &[0, rlo, rhi, 0, 0, 0])? as u64) & 1 != 0;
                if changed {
                    let _ = request_hash(pid, N_CLEAR_PED_TASKS_IMMEDIATELY, &[rlo, rhi]);
                    let mut after_ped = before_ped;
                    let mut after_model = before_model;
                    let t = Instant::now();
                    while t.elapsed() < Duration::from_millis(4000) {
                        std::thread::sleep(Duration::from_millis(120));
                        let Some((lo, hi)) = player_ped_ref(pid)? else { continue };
                        let Some(m) = ped_model(pid, lo, hi) else { continue };
                        after_ped = (lo, hi);
                        after_model = m;
                        if m == model_hash {
                            return Ok(ModelChange {
                                before_ped,
                                after_ped,
                                before_model,
                                after_model,
                                queued_ms: t0.elapsed().as_millis(),
                                loaded_ms: 0,
                            });
                        }
                    }
                }
            }
        }
    }

    // 1) stream the ped archetype exactly like the reference SpawnControl path
    //    (StreamRequest flags 6 instead of the vehicle flags 9, then ReadyA/B).
    prepare_spawn_scratch(&mem, value)?;
    let (mut req, _vout) = stream_request_flags(pid, &mem, PED_STREAM_FLAGS)?;
    if req & 0x3FFF == 0 {
        std::thread::sleep(Duration::from_millis(200));
        let (r2, v2) = stream_request_flags(pid, &mem, PED_STREAM_FLAGS)?;
        req = r2;
        let _ = v2;
    }
    if req & 0x3FFF == 0 {
        return Err(io::Error::other(format!("ped StreamRequest returned req={req:#06x}")));
    }
    let ready_t = Instant::now();
    let mut ready = false;
    while ready_t.elapsed() < Duration::from_millis(6000) {
        match stream_ready(pid) {
            Ok(Some(_)) => {
                ready = true;
                break;
            }
            Ok(None) => {}
            Err(_) => {}
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let loaded_ms = ready_t.elapsed().as_millis();
    if !ready {
        let _ = stream_release(pid);
        return Err(io::Error::other(format!(
            "ped model {model_hash:#018x} did not stream in within 6 s (req={req:#06x})"
        )));
    }

    // 2) build the reference EngineCreatePed descriptor and call the game's own
    //    ped factory (Gta6.cpp EngineCreatePed: init 0x8794E0, then
    //    Ped_CreateFromDescriptor 0x2AF2290 with four null 32-byte functors).
    let ped_ptr = read_u64_opt(&mem, GUEST_BASE + K_PLAYER_PED).unwrap_or(0);
    let (px, py, pz) = entity_position(&mem, ped_ptr)
        .ok_or_else(|| io::Error::other("cannot read the player position"))?;
    mem.write_at(MODEL_DESC, &vec![0u8; MODEL_DESC_LEN])?;
    spawn_sysv_call(pid, GUEST_BASE + E_PED_DESC_INIT, &[MODEL_DESC], Duration::from_millis(1500))?;
    let mut d = vec![0u8; MODEL_DESC_LEN];
    mem.read_at(MODEL_DESC, &mut d)?;
    d[0x00..0x02].copy_from_slice(&5u16.to_le_bytes());
    d[0x04..0x08].copy_from_slice(&0u32.to_le_bytes());
    d[0x08] = 33;
    d[0x09] = 0;
    d[0x0C..0x10].copy_from_slice(&value.to_le_bytes());
    d[0x40..0x44].copy_from_slice(&px.to_le_bytes());
    d[0x44..0x48].copy_from_slice(&py.to_le_bytes());
    d[0x48..0x4C].copy_from_slice(&(pz + 0.2).to_le_bytes());
    d[0x4C..0x50].copy_from_slice(&0f32.to_le_bytes());
    d[0x60] = 0;
    d[0x61] = 1;
    d[0x62] = 1;
    d[0x63] = 1;
    d[0x64] = 0;
    d[0x6D] = 1;
    mem.write_at(MODEL_DESC, &d)?;
    let handle = factory_create_ped(pid, MODEL_DESC)?;
    println!(
        "TRAMP-MODEL factory handle={handle:#x} slot={} type_ok={} value={value:#x} arch={arch_ptr:#x}",
        handle & 0x1FFFF,
        ((handle >> 17) & 0x1F) == 3
    );
    // the new ped now owns the archetype; release the stream request
    let _ = stream_release(pid);

    // 3) wait for the factory's ped to appear, then get its script ref. The
    //    handle may be provisional and the entity can be committed a few
    //    frames later, so match slot+type first and fall back to scanning the
    //    pool for the archetype (reference SwapCreate fallback).
    let mut obj = None;
    let rp = Instant::now();
    let mut last_note = Instant::now();
    while rp.elapsed() < Duration::from_millis(8000) {
        if let Some(o) = resolve_ped(&mem, handle).or_else(|| resolve_ped_slot(&mem, handle)) {
            obj = Some(o);
            println!(
                "TRAMP-MODEL ped appeared handle={handle:#x} obj={o:#x} after_ms={}",
                rp.elapsed().as_millis()
            );
            break;
        }
        if let Some(o) = find_ped_by_arch(&mem, arch_ptr) {
            obj = Some(o);
            println!(
                "TRAMP-MODEL ped found by archetype obj={o:#x} handle={:#x} after_ms={}",
                read_u32_opt(&mem, o + 0x9C).unwrap_or(0),
                rp.elapsed().as_millis()
            );
            break;
        }
        if last_note.elapsed() > Duration::from_millis(1000) {
            last_note = Instant::now();
            let slot_obj = resolve_ped_slot(&mem, handle);
            println!(
                "TRAMP-MODEL waiting for ped handle={handle:#x} slot_obj={:?} after_ms={}",
                slot_obj.map(|o| format!("{o:#x}")),
                rp.elapsed().as_millis()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let obj = obj.ok_or_else(|| {
        io::Error::other(format!(
            "new ped handle {handle:#x} (slot {}) never appeared in the ped pool and no ped with archetype {arch_ptr:#x} was found",
            handle & 0x1FFFF
        ))
    })?;
    let Some((rlo, rhi)) = spawn_ref_of(pid, &mem, obj)? else {
        return Err(io::Error::other(format!(
            "no script ref for the new ped {obj:#x} (handle {handle:#x})"
        )));
    };
    let changed = (request_hash(pid, N_CHANGE_PLAYER_PED, &[0, rlo, rhi, 0, 0, 0])? as u64) & 1 != 0;
    if !changed {
        return Err(io::Error::other(format!(
            "CHANGE_PLAYER_PED refused the new ped {handle:#x} (ref {rlo:#x}/{rhi:#x}); you are still in the old body"
        )));
    }
    let _ = request_hash(pid, N_CLEAR_PED_TASKS_IMMEDIATELY, &[rlo, rhi]);

    // 4) verify on the live player ref
    let mut after_ped = before_ped;
    let mut after_model = before_model;
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(4000) {
        std::thread::sleep(Duration::from_millis(120));
        let Some((lo, hi)) = player_ped_ref(pid)? else { continue };
        let Some(m) = ped_model(pid, lo, hi) else { continue };
        after_ped = (lo, hi);
        after_model = m;
        if m == model_hash {
            return Ok(ModelChange {
                before_ped,
                after_ped,
                before_model,
                after_model,
                queued_ms: t0.elapsed().as_millis(),
                loaded_ms,
            });
        }
    }
    Err(io::Error::other(format!(
        "body did not change after a successful CHANGE_PLAYER_PED: model {before_model:#018x} -> {after_model:#018x} (wanted {model_hash:#018x}), ped {:#x}/{:#x} -> {:#x}/{:#x}",
        before_ped.0, before_ped.1, after_ped.0, after_ped.1
    )))
}

/// gtavicall "tramp model" helper.
pub fn cmd_set_player_model(pid: u32, model_hash: u64) -> io::Result<()> {
    println!("TRAMP-MODEL start model={model_hash:#018x} pid={pid}");
    let r = set_player_model(pid, model_hash)?;
    println!(
        "TRAMP-MODEL ped {:#x}/{:#x} -> {:#x}/{:#x} model={:#018x} -> {:#018x} loaded_ms={} queued_ms={} changed={}",
        r.before_ped.0,
        r.before_ped.1,
        r.after_ped.0,
        r.after_ped.1,
        r.before_model,
        r.after_model,
        r.loaded_ms,
        r.queued_ms,
        r.after_model == model_hash
    );
    println!(
        "TRAMP-MODEL OK model={model_hash:#018x} observed={:#018x} matches={}",
        r.after_model,
        r.after_model == model_hash
    );
    Ok(())
}

// ===========================================================================
// Live single-byte patching (VI-Patch entries that change exactly one byte).
//
// The reference menus write the byte from inside the game process and flush the
// instruction cache (FlushInstructionCache). Here the write comes from the host
// through /proc/pid/mem: on x86-64 (Kyty runs the PS5 code natively) a single
// aligned byte store is atomic with respect to other cores and the caches are
// coherent, so no explicit icache flush is needed and the game is NOT stopped.
// Safety rules enforced before the write:
//   * the address must be in a writable mapping of the live process;
//   * the current byte must equal expected_old (a stale expectation refuses);
//   * the byte is read back after the write and must equal new_byte.
// Evidence and the address mapping for the catalogue are in PATCHES.md.
// ===========================================================================

/// Read one byte of guest memory (read-only, no hook needed).
pub fn read_guest_byte(pid: u32, guest_addr: u64) -> io::Result<u8> {
    let mem = Memory::attach(pid)?;
    let mut b = [0u8; 1];
    mem.read_at(guest_addr, &mut b)?;
    Ok(b[0])
}

fn writable_mapping(pid: u32, guest_addr: u64) -> io::Result<(u64, u64)> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps"))?;
    match mapping_of(&maps, guest_addr) {
        Some((lo, hi, perms)) if perms.contains('w') => Ok((lo, hi)),
        Some((lo, hi, perms)) => Err(io::Error::other(format!(
            "{guest_addr:#x} is in {lo:#x}-{hi:#x} {perms}, not writable"
        ))),
        None => Err(io::Error::other(format!("{guest_addr:#x} is not mapped"))),
    }
}

/// Write ONE byte of live game memory after proving the address is writable and
/// the current byte is what the caller expects. Returns the byte read back.
pub fn patch_byte(pid: u32, guest_addr: u64, expected_old: u8, new_byte: u8) -> io::Result<u8> {
    let (_lo, _hi) = writable_mapping(pid, guest_addr)?;
    let mem = Memory::attach(pid)?;
    let mut cur = [0u8; 1];
    mem.read_at(guest_addr, &mut cur)?;
    if cur[0] != expected_old {
        return Err(io::Error::other(format!(
            "refusing: byte at {guest_addr:#x} is {:#04x}, expected {:#04x} (stale state)",
            cur[0], expected_old
        )));
    }
    // one aligned single-byte store; no partial instruction can be observed on x86
    mem.write_at(guest_addr, &[new_byte])?;
    let mut back = [0u8; 1];
    mem.read_at(guest_addr, &mut back)?;
    if back[0] != new_byte {
        return Err(io::Error::other(format!(
            "write verification failed at {guest_addr:#x}: read back {:#04x}, wanted {:#04x}",
            back[0], new_byte
        )));
    }
    Ok(back[0])
}

/// Revert a live patch: same guarded path, expected value is the patched byte.
pub fn patch_byte_revert(pid: u32, guest_addr: u64, expected_patched: u8, original_byte: u8) -> io::Result<u8> {
    patch_byte(pid, guest_addr, expected_patched, original_byte)
}
