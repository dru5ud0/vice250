# TRAMPOLINE.md - script-tick trampoline (THREADS.md Option B)

Date: 2026-12-11 evening. Machine BC-250, KytyPS5-Native MastaG build
(BuildID 779f58c79a13a52d), game PPSA38500 01.002.001. Guest base B = 0x900000000.

STATUS: **built, statically verified and host-execution verified; NOT yet run live.**
Live install/uninstall (gdb attach) and the in-game native requests were stopped by
the lead after the game died from an unrelated GPU watchdog reset at ~18:39. The
current game process (relaunched at 18:41) has the hook **not** installed: site bytes
are the original E8 50 4E 38 F9 and the scratch range is zero (read-only checks, see
section 11). This document is the complete design, verification and one-shot test plan.

---

## 1. Why this exists

Entity-creating natives (CREATE_PED, CREATE_VEHICLE, model change) and money writes
need the game's own per-tick script context. Calling a native handler from an external
debugger faults even when the GS/TLS chain is fabricated (GS_CONTEXT_REPORT.md): the
engine dereferences per-tick structures that only the real script VM tick owns.
The only transport with that state is the game's own script dispatch, so this module
patches a native call site to run a small guest stub that fires queued requests from
inside the real script thread.

Reference: gta6-menu-base ScriptHook.cpp patches the same site on PS5. On PS5 the
trampoline calls a host function because the menu lives inside the game process; our
menu is a separate process, so the trampoline is **guest code** that polls a request
block in guest memory.

## 2. Guest layout

| What | Guest VA | RVA | Size | Notes |
|---|---|---|---|---|
| Hook site | 0x906C7C1FB | 0x6C7C1FB | 5 | E8 50 4E 38 F9 = call 0x900001050, inside NATIVE_PLAYER_PED_ID (starts RVA 0x6C7C1D0) |
| Lock helper | 0x900001050 | 0x1050 | - | RecursiveSpinLock_Lock; original call target |
| Stub | 0x908F6A800 | 0x8F6A800 | 164 (0xA4) | inside verified zero padding |
| Request block | 0x908F6AA00 | 0x8F6AA00 | 0x158 | inside verified zero padding |
| Checked scratch span | 0x908F6A800 .. 0x908F6AB58 | | 0x358 | must be zero (or our own stale stub) before install |
| Image mapping | 0x900000000 .. 0x908F6C000 | | | rwxp (verified live in two separate game processes) |

Why these addresses:
* 0x8F6A800 lies inside the live-verified zero run 0x908F6A5FA .. 0x908F6BF00
  (6406 bytes read all-zero at 18:30) and inside the rwxp guest image mapping.
* It is 0x100 bytes above 0x908F6A700, which the existing GS invoker (native.rs) uses
  as 32 bytes of fake holder scratch and saves/restores around each call. No overlap.
* It is far from 0x908F6BE00, the address gta6-menu-base uses on PS5.
* The installer re-checks the whole 0x358-byte span is zero before writing; it refuses
  if it is not. It accepts the exact bytes of its own stub from a previous unclean
  uninstall (and then re-writes them); anything foreign is refused.
* The stub ends at 0x908F6A8A4 and the block starts at 0x908F6AA00, so the stub cannot
  run into the block even if it grows to 256 bytes.

## 3. Request block layout (little endian, 8-byte aligned)

| Off | Field | Type | Meaning |
|---|---|---|---|
| 0x00 | go | u64 | 1 = request pending. Requester writes it last with one aligned 8-byte store; stub clears it before calling the handler. |
| 0x08 | status | u64 | stub writes 1 after the reply is copied. Requester sets 0 before setting go. |
| 0x10 | handler | u64 | full guest VA of the native handler to call |
| 0x18 | ctxptr | u64 | BLOCK + 0x30 (CallContext) |
| 0x20 | ret0 | u64 | reply slot 0, copied by the stub from raw0 |
| 0x28 | ret1 | u64 | reply slot 1, copied by the stub from raw1 |
| 0x30 | ctx.args | u64 | BLOCK + 0x58 |
| 0x38 | ctx.ret | u64 | BLOCK + 0x48 |
| 0x40 | ctx.argc | u32 | number of u64 argument slots |
| 0x44 | ctx.pad | u32 | 0 |
| 0x48 | raw0 | u64 | handler return slot 0 (written by the native wrapper) |
| 0x50 | raw1 | u64 | handler return slot 1 |
| 0x58 | args[0..32] | u64 x32 | argument slots; request() zeroes the whole window before filling |

The CallContext is exactly the ABI that already works through the debugger path:
{ args: u64*, ret: u64*, argc: u32, pad: u32 }; entity refs take two slots, floats are
f32 bits, Vector3 is two slots ({x,y} packed then {z,0}).

Publication order: requester writes status=0, handler/ctx/reply/ctx-header, zeroed
args, then one aligned 8-byte go=1. The stub clears go, calls the handler, copies
raw0/raw1 to ret0/ret1, then stores status=1 (single aligned 8-byte store). On x86
stores are ordered, so a requester that observes status=1 also observes the reply.
Requests are serialised by a process-wide mutex.

## 4. Guest stub - design

Entry: the patched E8 call transfers control to the stub; the return address on the
stack is site+5, exactly as for the original call.

Prologue: pushfq; push rax, rcx, rdx, rbx, rbp, rsi, rdi; push r8, r9, r10, r11, r12.
That is 13 pushes = 104 bytes. At the original call site rsp % 16 == 0 (the wrapper
frame is aligned), so the patched call leaves the stub entry at rsp % 16 == 8; after
104 bytes rsp % 16 == 0, and the handler sees the SysV entry alignment rsp % 16 == 8.
r13/r14/r15 are callee-saved and preserved by the handler, exactly as for the original
lock call. xmm0-15 are caller-saved in SysV and the original lock call already clobbers
them, so they are not saved (keeping the stub at 164 bytes).

Request path:
1. load qword [BLOCK+0x00] (go); if zero jump to the epilogue (cold path);
2. clear go (so a re-entrant call of PLAYER_PED_ID from inside the handler takes the
   cold path and cannot recurse);
3. rax = [BLOCK+0x10] (handler VA), rdi = BLOCK+0x30 (CallContext), call rax;
4. copy [BLOCK+0x48]/[BLOCK+0x50] to [BLOCK+0x20]/[BLOCK+0x28];
5. store qword [BLOCK+0x08] = 1;
6. epilogue: pop r12, r11, r10, r9, r8, rdi, rsi, rbp, rbx, rdx, rcx, rax; popfq;
   sub rsp, 8; call 0x900001050 (the original target); lea rsp,[rsp+8]; ret.

The final call is byte-identical in effect to the patched instruction: same target,
same ABI alignment, return to site+5. sub/lea around it re-align the stack for the
lock call; lea is used after it so the flags the lock function leaves are preserved.
The epilogue is reached by fall-through and by the cold-path jz.

Cost when no request is pending: 13 push/pop pairs plus the original lock call. The
hook is transparent to the wrapper (all registers and flags it can observe are
restored).

## 5. Stub bytes (164 = 0xA4, under the 256-byte limit)

~~~
9c505152535556574150415141524153415448b800aaf60809000000488b004885c00f845b00000031c048ba00aaf6080900000048890248b810aaf60809000000488b0048bf30aaf60809000000ffd048b948aaf60809000000488b01488b510848b920aaf608090000004889014889510848b808aaf6080900000048c70001000000415c415b415a415941585f5e5d5b5a59589d4883ec08e8b26709f7488d642408c3
~~~

objdump -D -b binary -m i386:x86-64 -M intel --adjust-vma=0x908F6A800 /tmp/tramp_stub.bin:

~~~
   908f6a800:	9c                   	pushf
   908f6a801:	50                   	push   rax
   908f6a802:	51                   	push   rcx
   908f6a803:	52                   	push   rdx
   908f6a804:	53                   	push   rbx
   908f6a805:	55                   	push   rbp
   908f6a806:	56                   	push   rsi
   908f6a807:	57                   	push   rdi
   908f6a808:	41 50                	push   r8
   908f6a80a:	41 51                	push   r9
   908f6a80c:	41 52                	push   r10
   908f6a80e:	41 53                	push   r11
   908f6a810:	41 54                	push   r12
   908f6a812:	48 b8 00 aa f6 08 09 	movabs rax,0x908f6aa00
   908f6a819:	00 00 00 
   908f6a81c:	48 8b 00             	mov    rax,QWORD PTR [rax]
   908f6a81f:	48 85 c0             	test   rax,rax
   908f6a822:	0f 84 5b 00 00 00    	je     0x908f6a883
   908f6a828:	31 c0                	xor    eax,eax
   908f6a82a: 48 ba 00 aa f6 08 09 	movabs rdx,0x908f6aa00
   908f6a831: 00 00 00 
   908f6a834:	48 89 02             	mov    QWORD PTR [rdx],rax
   908f6a837: 48 b8 10 aa f6 08 09 	movabs rax,0x908f6aa10
   908f6a83e: 00 00 00 
   908f6a841: 48 8b 00             	mov    rax,QWORD PTR [rax]
   908f6a844: 48 bf 30 aa f6 08 09 	movabs rdi,0x908f6aa30
   908f6a84b: 00 00 00 
   908f6a84e: ff d0                	call   rax
   908f6a850: 48 b9 48 aa f6 08 09 	movabs rcx,0x908f6aa48
   908f6a857: 00 00 00 
   908f6a85a: 48 8b 01             	mov    rax,QWORD PTR [rcx]
   908f6a85d: 48 8b 51 08          	mov    rdx,QWORD PTR [rcx+0x8]
   908f6a861: 48 b9 20 aa f6 08 09 	movabs rcx,0x908f6aa20
   908f6a868: 00 00 00 
   908f6a86b: 48 89 01             	mov    QWORD PTR [rcx],rax
   908f6a86e: 48 89 51 08          	mov    QWORD PTR [rcx+0x8],rdx
   908f6a872: 48 b8 08 aa f6 08 09 	movabs rax,0x908f6aa08
   908f6a879: 00 00 00 
   908f6a87c: 48 c7 00 01 00 00 00 	mov    QWORD PTR [rax],0x1
   908f6a883: 41 5c                	pop    r12
   908f6a885: 41 5b                	pop    r11
   908f6a887: 41 5a                	pop    r10
   908f6a889: 41 59                	pop    r9
   908f6a88b: 41 58                	pop    r8
   908f6a88d: 5f                   	pop    rdi
   908f6a88e: 5e                   	pop    rsi
   908f6a88f: 5d                   	pop    rbp
   908f6a890: 5b                   	pop    rbx
   908f6a891: 5a                   	pop    rdx
   908f6a892: 59                   	pop    rcx
   908f6a893: 58                   	pop    rax
   908f6a894: 9d                   	popf
   908f6a895: 48 83 ec 08          	sub    rsp,0x8
   908f6a899: e8 b2 67 09 f7       	call   0x900001050
   908f6a89e: 48 8d 64 24 08       	lea    rsp,[rsp+0x8]
   908f6a8a3: c3                   	ret
~~~

## 6. rel32 math (verified by static_check and by decoding the produced bytes)

| Fix-up | Value | Check |
|---|---|---|
| stub call -> lock | rel32 = -150378574 (bytes e8 b2 67 09 f7) | 0x908F6A899 + 5 + (-150378574) = 0x900001050 PASS |
| jz -> epilogue | rel32 = 91 (bytes 0f 84 5b 00 00 00) | 0x908F6A822 + 6 + 91 = 0x908F6A883 PASS |
| site patch | rel32 = 36627968 = 0x022AE600 | 0x906C7C1FB + 5 + 36627968 = 0x908F6A800 PASS |

The patched site becomes: E8 00 E6 2A 02 (site bytes before: E8 50 4E 38 F9,
target before: 0x900001050, target after: 0x908F6A800; site+5 = 0x906C7C200).

## 7. Installer / uninstaller

Both are generated gdb batch scripts (native.rs-style) run as:
timeout 60 gdb -nx -iex "set debuginfod enabled off" -p PID -batch -x SCRIPT

The gdb attach stops every thread, which is what makes the 4-byte rel32 write at
SITE+1 atomic with respect to instruction fetches. No mprotect is needed: the image
mapping is rwxp.

install(pid):
1. parse /proc/PID/maps; require SITE and STUB and BLOCK+0x157 in the rwxp guest image
   mapping that starts at 0x900000000 (refuse otherwise);
2. read SITE 5 bytes; require E8; decode target; require target == 0x900001050
   (refuse if a third party owns the site; if it already points at the stub the install
   is idempotent and only verified);
3. read the 0x358-byte scratch span; require all zero, or exactly our stub bytes
   followed by zeros (reclaim after an unclean uninstall; refuse if a live thread PC is
   inside the stub range in that rare case);
4. write the stub, zero the request block, read both back and verify;
5. write struct.pack("<i", 0x022AE600) at SITE+1, read back SITE and verify E8 and
   target == 0x908F6A800;
6. print evidence markers; then the Rust side re-checks via /proc/PID/mem (no gdb) that
   the site points at the stub.
Total work in the stopped window is a few reads/writes: no thread enumeration, no
symbol loading, so the pause is as short as a gdb attach allows.

uninstall(pid):
1. read SITE 5 bytes; if target == 0x900001050 print already-uninstalled and do nothing;
2. if target == 0x908F6A800 restore the original 4 bytes after E8, read back and verify
   the full 5 bytes are E8 50 4E 38 F9; otherwise refuse to touch a foreign patch;
3. detach; the Rust side re-checks via /proc/PID/mem that the site is original.
The inert stub bytes are deliberately left in the zero padding: no thread enumeration
and no extra writes in the stopped window, and the next install reclaims them. This is
a pause-length vs pristine-scratch tradeoff, chosen for the GPU-watchdog risk.

Refusal guarantees (all enforced in the gdb script before any write):
* site not mapped / not in the rwxp image, or not a call: refuse;
* site calls anything other than the original lock or our stub: refuse;
* scratch span not zero and not our own stale stub: refuse;
* block crossing the end of the image: refuse.

## 8. Request API (src/trampoline.rs)

* request(pid, handler_rva, args) -> io::Result<u128> (default 2 s timeout);
  request_timeout(...) for a custom timeout; request_hash(pid, hash, args) resolves
  through native.rs's hash -> handler table; Trampoline::attach(pid) wraps all of it.
* The handler VA is checked to be inside the guest image; more than 32 slots is refused.
* The API first reads the site via /proc/PID/mem and refuses to issue a request unless
  the site actually points at the stub.
* The whole 32-slot argument window is zeroed before each request: several wrappers in
  this build read a fixed number of slots regardless of argc (CREATE_PED reads slots
  0..12), so stale slots must never be visible to a handler.
* The 128-bit result is (ret1 << 64) | ret0.
* Timeout: clear go, then watch status for up to 100 ms. The error message includes
  late_completion=true/false. If true, the request did execute late and a retry must
  not assume anything about the previous one; if false the request never ran and a
  retry is safe. This is the only ambiguous state in the protocol and it is reported.
* No gdb and no game stop on the request path; one round trip happens on the next
  PLAYER_PED_ID native call, i.e. inside the game's real script tick.

## 9. CLI (gtavicall)

~~~
gtavicall tramp selftest              # offline: stub size/fixups/hex/objdump data + gdb-script Python lint
gtavicall tramp scripts [dir]         # write the two gdb scripts for inspection (default /tmp)
gtavicall tramp dumpstub [path]       # write the 164 stub bytes (default /tmp/tramp_stub.bin); no game needed
gtavicall tramp check                 # READ-ONLY preflight of a live game, no gdb, no writes
gtavicall tramp status                # READ-ONLY site/scratch/go/done state, no gdb
gtavicall tramp install               # gdb attach; verifies, writes stub, patches site
gtavicall tramp uninstall             # gdb attach; restores the original 5 bytes
gtavicall tramp call <hash> [u64...]  # one request (no gdb; args decimal or 0x hex)
gtavicall tramp ent <hash> [extra...] # PLAYER_PED_ID first, then hash with the 2-slot
                                      # ped ref prepended (entity natives)
~~~

## 10. Offline verification already performed

1. Stub assembles to 164 bytes and disassembles exactly as intended (section 5).
2. static_check: stub_len=164; jz target 0x908f6a883 == done; stub call target
   0x900001050 == lock; site patch rel32 36627968 -> 0x908f6a800 == stub; span 0x358;
   block+0x158 <= image end 0x908f6c000; layout non-overlap checks.
3. gdb-script lint: the Python bodies of both generated scripts compile under
   python3 (113 lines install / 80 lines uninstall), so no syntax error can surface
   only at attach time.
4. tools/tramp_hosttest.py maps pages at the real guest VAs in a throwaway Python
   process (never the game), places a lock-helper mimic at 0x900001050 and a Python
   callback as handler, then executes the exact stub bytes through ctypes:
   - cold path (go=0): lock called once, handler not called, go and status untouched;
   - hot path (go=1): handler called once with the ctx pointer, go cleared, status=1,
     ret0/ret1 copied from raw0/raw1, lock called once;
   - re-entrant path (handler calls the stub again): outer handler called once, lock
     called twice, no recursion, status=1.
   Result: HOST TEST PASSED (cold path, hot path, re-entrant cold path).
5. Read-only live checks (no gdb attach, no writes) on the current process PID 361765
   at 18:46-18:48:
   site=e8504e38f9, target=0x900001050, scratch span all zero,
   mapping=0x900000000-0x908f6c000 rwxp, preflight state=ready, ready=true.
   The same hook-site bytes and zero scratch were verified on the previous process
   (PID 330377) at 18:30.

## 11. Live test plan (for the lead; NOT executed by the trampoline agent)

Prerequisites: game in gameplay (not loading/paused), pgrep -x kyty_emulator returns
one pid, no other mod owns the site, and the lead has decided the moment. Two gdb
attaches happen in total (install, uninstall); requests use only /proc/<pid>/mem.

### Phase A - harmless validation (do this first; ~2 short pauses)

Step 0 (read-only, safe anytime):
    cd vice250
    ./target/release/gtavicall tramp check
Expected:
    TRAMP-PREFLIGHT state=ready site=e8504e38f9 target=0x900001050 mapping=0x900000000-0x908f6c000 rwxp ...
    TRAMP-PREFLIGHT scratch_zero=true scratch_reclaimable=false site_patch_rel32=36627968 ready=true

Step 1 (gdb attach #1):
    ./target/release/gtavicall tramp install
Expected markers:
    TRAMP-SITE-BEFORE e8504e38f9
    TRAMP-SITE-TARGET-BEFORE 0x900001050
    TRAMP-SITE-AFTER e800e62a02
    TRAMP-REL32 36627968
    TRAMP-OK-INSTALL stub=0x908f6a800 block=0x908f6aa00 len=164
    TRAMP-STATUS site=e800e62a02 target=0x908f6a800 installed=true stub_present=true span_zero=false go=0 done=0
Then check the game is alive and moving (pgrep + screen) before proceeding.

Step 2 (no gdb):
    ./target/release/gtavicall tramp call 0x3D4E6E6637D30DF7
Expected: TRAMP-RET ... handler_rva=0x6b14800 argc=0 lo=0x<0..23> hi=0x0 u128=... elapsed_ms=<low>
(clock hour is an int; 0..23 is the pass condition.)

    ./target/release/gtavicall tramp ent 0xE2DA35F466854298 0 0 0
Expected: TRAMP-PED lo=0x... hi=0x... then TRAMP-RET ... handler_rva=0x6aecea0 argc=5
lo=0x0 or 0x1 (IS_PED_IN_ANY_VEHICLE(ped,0,0,0); 0 on foot, 1 in a vehicle).

Step 3 (gdb attach #2):
    ./target/release/gtavicall tramp uninstall
Expected:
    TRAMP-SITE-BEFORE e800e62a02
    TRAMP-SITE-TARGET-BEFORE 0x908f6a800
    TRAMP-SITE-AFTER e8504e38f9
    TRAMP-SCRATCH-KEPT inert stub bytes left in the zero padding
    TRAMP-OK-UNINSTALL
    TRAMP-STATUS site=e8504e38f9 target=0x900001050 installed=false stub_present=true span_zero=false go=0 done=0
(stub_present=true / span_zero=false after uninstall is expected: the inert stub bytes
 are left in the padding on purpose; the next install reclaims them.)

Abort rules: any TRAMP-REFUSE line means nothing was written - stop and report it.
Any request error with late_completion=true means the handler may have run: do not
repeat it, uninstall, and report. If the game disappears, restore the save and relaunch
(recipe in the crash record below); do not retry blindly.

### Phase B - CREATE_PED one-shot (only after Phase A passes and the user consents)

This is the actual unlock test. It is a WRITE test: if the engine rejects the call the
game can crash, so take a save backup first and do it in free roam.

    # 1. player position from the menu CLI (read-only)
    ./target/release/gta6menu info
    # 2. compute the argument slots (replace x,y,z from info; model = Lucia 0x6B13B6B43F959856)
    python3 - <<'PY'
    import struct
    x, y, z, heading, model = -100.0, 100.0, 30.0, 0.0, 0x6B13B6B43F959856
    xy = struct.unpack('<Q', struct.pack('<ff', x, y))[0]
    zb = struct.unpack('<I', struct.pack('<f', z))[0]
    hb = struct.unpack('<I', struct.pack('<f', heading))[0]
    print('%#x %#x %#x %#x' % (model, xy, zb, hb))
    PY
    # 3. install (same as Phase A step 1)
    ./target/release/gtavicall tramp install
    # 4. sanity first: clock (same as Phase A step 2)
    ./target/release/gtavicall tramp call 0x3D4E6E6637D30DF7
    # 5. one CREATE_PED request: model, pos x/y, pos z, heading, then zeros to slot 12
    ./target/release/gtavicall tramp call 0xC3A8018F37C83A00 <model> <xy> <zb> <hb> 0 0 0 0 0 0 0 0 0
    # 6. uninstall immediately
    ./target/release/gtavicall tramp uninstall

Expected for step 5: TRAMP-RET handler_rva=0x6c3a540 argc=13 lo=<ped ref low>
hi=<ped ref high>, elapsed_ms low, and the ped appears at the given position. The
wrapper reads slots 0..12 (hash, Vector3 2 slots, heading, then flags/params), so pass
13 slots as above; the request API zero-fills the rest of the window.

## 12. Risks / limits

* A handler that faults crashes the game. Phase A only calls read-only natives; Phase B
  is the first write test.
* gdb attach pauses the whole emulator. The 18:39 crash was an amdgpu watchdog reset
  (GPU job made no progress for >3.2 s; exit 70), the known failure mode when the
  emulator is paused with GPU work in flight. Install and uninstall are therefore kept
  to the minimum possible stopped-window work (no thread enumeration in the normal
  path). Do them while the game is idle-ish and watch the screen; if it dies, restore
  the save and relaunch. This risk exists for ANY gdb attach, including every native
  call the existing menu makes.
* Requests are served on the next PLAYER_PED_ID native call. If no script calls it for
  longer than the timeout (loading screen, etc.) the request errors with
  late_completion=false and is safe to retry.
* Hook call frequency (thus request latency) has NOT been measured live.
* The stub/in-block addresses are absolute; they are valid for Kyty's fixed guest image
  base 0x900000000 for this build. The installer re-verifies the mapping every time.
* Everything requiring a live game is explicitly NOT tested: install/uninstall on the
  real process, stub execution in the real script tick, request latency, the two
  harmless natives, and CREATE_PED.

## 13. GO / NO-GO

* Offline deliverable: **GO**. Code builds, static checks pass, generated gdb scripts
  compile, and the exact stub bytes pass a host execution test of cold/hot/re-entrant
  paths.
* Phase A (harmless live validation): **READY, NOT RUN** (live testing stopped by the
  lead). Recommended: one controlled window, 2 short gdb attaches + 3 requests, then
  uninstall and compare site bytes.
* Phase B: RUN LIVE in round 11-12 - CREATE_PED executed; vehicle spawn verified 4/4 models via StreamRequest + SpawnVehicleByHash64 (see SPAWN.md).
  step with user consent and a fresh save backup.

## 14. Files, build, side effects

Files:
* src/trampoline.rs - new module (stub builder + static checks + preflight + gdb
  installer/uninstaller + request API + helpers).
* src/bin/gtavicall.rs - added the **tramp** subcommand family. Pre-change backup:
  /tmp/gtavicall.rs.bak-pre-tramp on BC-250.
* tools/tramp_hosttest.py - offline host execution test for the stub bytes.
* TRAMPOLINE.md - this document.

Build (only gtavicall changed):
    cd vice250
    cargo build --release --bin gtavicall

Side effects on the box during this work (full disclosure):
* 18:30: read-only survey of game PID 330377; one 8-byte zero write to
  0x908F6A800 (already zero) to confirm /proc/pid/mem write permission.
* 18:39-18:40: PID 330377 died with amdgpu reset, exit 70, while no trampoline code was
  installed or executed (no gdb attach by this agent). The relaunch truncated the game
  log; the signature was saved to gta6-lab/crash-gpureset-20261211-1839.txt.
* ~18:44: per the crash-recovery instruction, save-before-layer-1627.tgz was restored
  into _SaveData. NOTE: the lead had already relaunched the game at 18:41:24, so this
  restore ran while the new game was loading. Flagged to the lead (the game reached
  gameplay normally).
* Current process (PID 361765, launched by the lead): hook NOT installed, site
  e8504e38f9, scratch zero, game in gameplay and phone_menu running. No automation was
  left in /tmp that could install anything; the only artifacts are inert data files
  (/tmp/tramp_stub.bin, /tmp/gta6menu-tramp-*.gdb scripts written for inspection and
  /tmp/gta6menu-tramp-lint-*.py) which are never scheduled or executed automatically.
