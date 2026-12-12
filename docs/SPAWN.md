# SPAWN.md - vehicle spawn through the script-tick trampoline

Status: **WORKING, live-tested 2026-12-11 19:28-19:35 on BC-250, game process 398704.**

    tramp spawn 0x4892BE1F9E76DE37  -> handle 0x014401A5, GET_ENTITY_MODEL == hash
    tramp spawn 0x4A107770FE63D53A  -> handle 0x0204011B, GET_ENTITY_MODEL == hash
    tramp spawn 0xA7F6AF9F0637077C  -> handle 0x02440268, GET_ENTITY_MODEL == hash
    tramp spawn 0x01A1AE9AB2380F78  -> handle 0x02040245, GET_ENTITY_MODEL == hash

The hook was uninstalled after the test: site e8504e38f9, installed=false, game alive.

The old route - calling the spawner from outside the game through the debugger
(gta6-rust-menu/src/features/spawn_.rs -> engine_call(0x5378380)) - cannot work:
the try/finally blocks in BLOCKED.md show the engine dereferences per-tick script
state that only the game's real script tick owns. The route that does work is the
PS5 menu's own recipe: run the engine calls from inside the script tick through the
trampoline (TRAMPOLINE.md), with the archetype value the streamer needs.

## 1. The reference sequence (research/gta6-menu-base/src/Gta6.cpp)

| Step | Reference code | RVA / address |
|---|---|---|
| model hash -> streamed value | LookupModel (Gta6.cpp:262) | archetype map g_base+0xE561800 |
| register the model for streaming | StreamRequest(...) (Gta6.cpp:296) | 0x1908520, ctx g_base+0xCC64B30 |
| wait for the model | req&0x3FFF && ReadyA(&req) && ReadyB(&req) (Gta6.cpp:809) | 0x693730 / 0x685DF0 |
| spawn | sentinel; SpawnVehicleByHash64(hash); sentinel (Gta6.cpp:861-863) | 0x5378380, kLastCheatVehicle g_base+0xA753E4C |
| release the stream request | StreamRelease(&req) (Gta6.cpp:880) | 0x6B9DA0 |

kLastCheatVehicle is the u32 the cheat spawner writes the new handle into; 0x1FFFF is
"no vehicle". The reference sets it to 0x1FFFF before the call, calls the spawner, sets
it to 0x1FFFF again, and then waits (StepCapture) for the handle to appear there.

### 1.1 Archetype value lookup

The archetype hash map at g_base+0xE561800 is a bucket array:

    map + 0x04   u32 bucket count (10007 on this build)
    map + 0x08   bucket[0], stride 0x58
      +0x04 u32 count, +0x08 u64* keys, +0x18 u32* values
      +0x24 u32 excluded count, +0x28 u32* excluded values
      +0x48 u8* secondary array, +0x50 u16 secondary count,
            entries are {u64 key, u32 value} at 16-byte stride

    bucket = map + 8 + (hash % bucket_count) * 0x58
    value  = values[first i with keys[i] == hash]          (else the secondary array)
    refused if any ((value ^ excluded[i]) & 0x3FFFFF) == 0

The value is a 32-bit archetype descriptor: bits 0..21 are the archetype slot, and
kArchArray (g_base+0xE758058) + slot * kArchStride (g_base+0xE758060) holds the
archetype pointer; kArchValid (g_base+0xE758078) is the slot valid bitmap and
ArchKind = (*(u32*)(arch+153) & 7). Measured kinds: vehicles 5, peds 6.

READ-ONLY evidence taken from the game (gtavicall tramp lookup):

    Banshee 0x4892BE1F9E76DE37 -> value 0x0B0055E2 slot 21986 kind 5 (vehicle)
    Lucia   0x6B13B6B43F959856 -> value 0x0B00122D slot 4653  kind 6 (ped)

IMPORTANT: the value is assigned per launch. The same Banshee hash looked up on
four different game processes gave 0x0B0055A5 (slot 21925, bucket_n 5),
0x0B0055DA (slot 21978) and 0x0B0055E2 (slot 21986) - even the bucket entry count
changed. So the lookup MUST run against the live map for every spawn. A cached
value (or the raw hash) is what crashed the first attempt: the streamer
dereferences the value as an archetype descriptor.

### 1.2 StreamRequest arguments

    StreamRequest_t = void (*)(uint16_t* req, uint32_t* value, void* ctx,
                               int, int, int, int, void* aux)
    StreamRequest(&req, &value, g_base+0xCC64B30, 0, 9, 1, 0, aux[16])

req is zeroed before the call and the engine fills it with the stream request id;
value starts as the archetype value (in/out); aux is 16 zero bytes. For peds the
reference uses flags 6 instead of 9 (kPedStreamFlags, Gta6.cpp:2521).

## 2. Why a bridge thunk is needed

Those engine functions are plain SysV C functions (the reference is native code
inside the game process). The trampoline handler ABI is different: the stub calls
the handler with rdi = CallContext* {args: u64*, ret: u64*, argc: u32}. Passing an
engine function straight to tramp request() therefore puts the CallContext where the
first argument belongs - the first failed attempt did exactly that.

tramp_spawn.rs writes a 53-byte guest SysV bridge into zero padding at
0x908F6B000 and uses it as every request's handler:

    args[0] = target VA, args[1..6] = rdi,rsi,rdx,rcx,r8,r9,
    args[7..8] = first/second stack argument
    stores target rax in the reply slot, preserves rbx, correct SysV stack alignment

It is offline-validated before touching the game:
python3 tools/tramp_thunk_hosttest.py maps the real address in a throwaway process
and checks that the six register arguments and the two stack arguments arrive in
order and that rax is stored, and objdump -D -b binary -m i386:x86-64 -M intel of
the same bytes is checked against the intended listing.

Scratch layout (all inside the rwxp guest image, below IMAGE_END 0x908F6C000 and
outside the trampoline installer's checked span, verified zero before use):

    0x908F6B000  bridge thunk (53 bytes)
    0x908F6B080  req u16, 0x84 pad, 0x88 value u32
    0x908F6B090  aux[16]
    0x908F6B0B0  entity Ref out (lo, hi)

The whole spawn is a handful of trampoline requests; after install there is NO
debugger attach on the spawn path, so the GPU watchdog risk is only the single
install (and the matching uninstall).

## 3. Operator recipe

    cd vice250
    ./target/release/gtavicall tramp check          # read-only preflight
    ./target/release/gtavicall tramp install        # ONE gdb attach, idempotent
    ./target/release/gtavicall tramp status         # site -> 0x908f6a800, installed=true
    ./target/release/gtavicall tramp lookup 0x4892BE1F9E76DE37
    ./target/release/gtavicall tramp spawn 0x4892BE1F9E76DE37
    # ... more spawns are fine while installed ...
    ./target/release/gtavicall tramp uninstall      # restore e8504e38f9 when done

tramp spawn does, in order: install if needed -> archetype lookup -> scratch write ->
StreamRequest -> poll ReadyA/ReadyB (6 s) -> sentinel -> SpawnVehicleByHash64(hash) ->
sentinel -> wait for the handle in kLastCheatVehicle (8 s) -> StreamRelease ->
verification. Every step prints a TRAMP-SPAWN line.

## 4. Menu integration

The menu process (phone_menu) owns the hook for its whole lifetime: native.rs installs
the trampoline once at startup, routes every menu native through it, and uninstalls on
quit / re-attaches on game restart. The spawn path is an in-process library call, NOT a
subprocess and NOT gdb:

    // features/spawn_.rs (254 model items)
    Item::new(name, move |c: &Ctx| match crate::trampoline::spawn_vehicle(c.pid, hash) {
        Ok(handle) => Ok(format!("spawned {name} handle {handle:#x}")),
        Err(e) => Err(format!("spawn {name} failed: {e}")),
    })

trampoline.rs now contains the whole sequence as
    pub fn spawn_vehicle(pid: u32, model_hash: u64) -> std::io::Result<u64>
    pub fn spawn_vehicle_verbose(...)                         // CLI, prints TRAMP-SPAWN lines
and it assumes the hook is installed (returns an io error "trampoline not installed"
otherwise). It uses trampoline::request internally, so all spawn requests and all menu
native calls share the same process-wide request mutex - important, because two
processes driving the one shared request block would race.

CLI wrapper: "gtavicall tramp spawn <hash>" installs the hook only if it is not already
installed, runs spawn_vehicle_verbose, and leaves the hook installed (pass --uninstall
to restore the site). The menu's spawn category is "SPAWN" (index 3, after VEHICLES),
built from spawn_::items() in features/mod.rs.

The old features/spawn_.rs engine_call(0x5378380) route is gone: that is the "blocked"
one from BLOCKED.md.

### 4.1 Finishing the spawn: ground placement and the seat warp

The cheat spawner drops the new vehicle at the player's 3D position, i.e. floating at
head height. spawn_vehicle finishes the spawn with two optional steps, both done with
ordinary natives through the same in-process trampoline request mutex (never gdb):

    SpawnOptions { ground: bool, warp: bool }        // default: ground=true, warp=false

* ground (default on): wait until the handle resolves in the vehicle pool (<=1.2 s),
  read the player position (reference GetPos: float at +0x70/+0x74/+0x78 plus a
  32 m grid from the int16 at +0x7C/+0x7E) and the forward basis Y (+0x50), then
      SET_ENTITY_COORDS(vehicle_ref, player_pos + forward*4.0, player_z, 1,1,1,0)
      SET_ENTITY_VELOCITY(vehicle_ref, 0,0,0)
      SET_VEHICLE_ON_GROUND_PROPERLY(vehicle_ref, 1,0,0)
      320 ms later: SET_VEHICLE_ON_GROUND_PROPERLY again
  This is the reference ScriptGround routine (engine-on/velocity/on-ground at
  +400/+1100 ms), so the car lands wheels-down ~4 m in front of the player.
* warp (default off): SET_PED_INTO_VEHICLE(ped_ref, vehicle_ref, -1) right after the
  placement. Refs come from the engine RefOf (0x8962F0), the same 128-bit refs the
  native invoker uses.

spawn_vehicle_report() returns {handle, placed, warped} so the caller can tell whether
the finish steps worked; spawn_vehicle() stays the simple u64-handle API.

In the menu the SPAWN category starts with one switch, "Spawn and enter" (built from
the paired items "Spawn and enter ON"/"Spawn and enter OFF", merged by merge_toggles),
and the result flash reads e.g.

    spawned Banshee handle 0x1040155 (placed) (entered)

with (placed)/(entered) only present when that step actually succeeded.

Catalogue notes: research/gta6-menu-base/src/Vehicles.h is a flat
"struct VehicleModel { const char* name; uint64_t hash; }" list of 254 entries with no
class/category field, so labels are the plain model names (no category prefix is
possible from that data). A read-only check of all 254 hashes against the live
archetype map found 252 registered and 2 missing: annihilator 0x1D2791CEE56C976B and
jetmax 0x71C465A140565342 (both also in the reference's 8-entry cheat list, so they may
be cheat-token-only models). Those two were pruned from features/spawn_.rs, leaving a
252-model catalogue with no dead entries.

## 5. Failure modes and safety

* Any request error with late_completion=true means the handler may have run: do not
  repeat a spawner call blindly. gtavicall prints the flag with the timeout.
* A crash signature from the old route: CREATE_PED-style guest fault with r15=0
  (mov r12,[r15+8]). A crash from the stream path would show its own pc in the
  PPSA38500.log guest fault context; record pc/registers/code bytes before relaunch.
* gdb pauses can trigger an amdgpu watchdog reset (exit 70). install/uninstall are
  the only pauses on this path. Never pause while a spawn request is pending.
* The hook survives a game restart in this emulator (shared guest image): after a crash
  check "tramp status" and run "tramp uninstall" if it still reports installed.

## 6. Live evidence

Session 2026-12-11 19:28-19:35, game pid 398704 (KytyPS5-Native MastaG bce8746,
PPSA38500 01.002.001), gameplay 30+30 fps, Vice250 menu process stopped.
All output below is real gtavicall output, one install window, hook uninstalled
afterwards (site restored to e8504e38f9, installed=false, game still alive).

### 6.1 install + transport

    $ gtavicall tramp check
    TRAMP-PREFLIGHT state=ready site=e8504e38f9 target=0x900001050 mapping=0x900000000-0x908f6c000 rwxp ... ready=true
    $ gtavicall tramp install
    TRAMP-SITE-BEFORE e8504e38f9
    TRAMP-SITE-TARGET-BEFORE 0x900001050
    TRAMP-SITE-AFTER e800e62e02
    TRAMP-REL32 36627968
    TRAMP-OK-INSTALL stub=0x908f6a800 block=0x908f6aa00 len=164
    $ gtavicall tramp call 0x3D4E6E6637D30DF7        # GET_CLOCK_HOURS
    TRAMP-RET ... lo=0x12 hi=0x0 elapsed_ms=8        # hour 18, tick transport alive

### 6.2 Banshee (full output)

    $ gtavicall tramp spawn 0x4892BE1F9E76DE37
    TRAMP-SPAWN start hash=0x4892be1f9e76de37 pid=398704
    TRAMP-SPAWN hook already installed site=e800e62e02
    TRAMP-SPAWN model value=0x0b0055e2 slot=21986 kind=5 arch=0x114cda7ad0 arch_valid=true buckets=10007 bucket_n=4
    TRAMP-SPAWN scratch kind=zero value_written=0x0b0055e2
    TRAMP-SPAWN stream_request req=0x00c7 value_out=0x0b0055e2
    TRAMP-SPAWN ready=true after_ms=245 attempts=5 readyA=0xffffff01 readyB=0x1 req=0x00c7
    TRAMP-SPAWN sentinel_pre=0x1ffff
    TRAMP-SPAWN spawner rva=0x5378380 ret=0xdeadbeef00000007 elapsed_ms=32 sentinel_post=0x1ffff
    TRAMP-SPAWN handle=0x014401a5 capture_ms=227 handle_type=2
    TRAMP-SPAWN stream_release ok req=0x00c7
    TRAMP-SPAWN entity resolved=true obj=0x1118a78f40 stored_handle=0x14401a5 arch=0x114cda7ad0
    TRAMP-SPAWN entity arch_matches_model=true expected_arch=0x114cda7ad0
    TRAMP-SPAWN ref lo=0x73cd5ca6bac1de99 hi=0x202a46b1ca3c5
    TRAMP-SPAWN model_native=0x4892be1f9e76de37 matches_requested=true
    TRAMP-SPAWN model_scanned=0x4892be1f9e76de37 matches_requested=true scan_ms=26
    TRAMP-SPAWN OK hash=0x4892be1f9e76de37 handle=0x014401a5 value=0x0b0055e2 model=streamed

    handle_type=2 is the vehicle handle type ((handle>>17)&0x1F; peds are 3).
    The spawner's own return value is the constant 0xdeadbeef00000007 - it is
    not the handle; the handle appears in kLastCheatVehicle ~130-230 ms later.

### 6.3 three more models (same window, hook kept installed)

    Buffalo   hash=0x4a107770fe63d53a value=0x0b0055d0 req=0x00b3 ready 266 ms
              handle=0x0204011b model_native/model_scanned match
    Cheetah2  hash=0xa7f6af9f0637077c value=0x0b0055bc req=0x014c ready 330 ms
              handle=0x02440268 model_native/model_scanned match
    Dominator hash=0x01a1ae9ab2380f78 value=0x0b00a277 req=0x0116 ready 201 ms
              handle=0x02040245 model_native/model_scanned match

Each was independently verified twice: GET_ENTITY_MODEL through the trampoline
(RefOf 0x8962F0 + native 0x6DEF2C9A2589560C) and by walking the whole archetype
map to find the hash whose archetype slot points at the new entity's archetype.
All four entities were present in the vehicle pool (base+slot*stride) with the
captured handle at +0x9C and the expected archetype pointer at +0x20.

### 6.4 uninstall

    $ gtavicall tramp uninstall
    TRAMP-SITE-BEFORE e800e62e02
    TRAMP-SITE-TARGET-BEFORE 0x908f6a800
    TRAMP-SITE-AFTER e8504e38f9
    TRAMP-OK-UNINSTALL
    TRAMP-STATUS site=e8504e38f9 ... installed=false ... stub_present=true span_zero=false

(stub_present=true / span_zero=false after uninstall is expected: the inert stub
bytes stay in the zero padding on purpose and the next install reclaims them.)
Game process still alive after the uninstall.

### 6.5 what did NOT work (recorded so nobody repeats it)

* First attempt (previous session, before this recipe): called StreamRequest
  through tramp request() directly, i.e. the engine function as the handler, with
  the RAW HASH in the value argument. Wrong handler ABI and wrong value -> crash.
* A bridge self-test that called the script lock helper (RVA 0x1050, object
  g_base+0xE6B6F10) from inside the native dispatch crashed the game with an
  engine fatal trap (pc=0x906E37930: mov dword ptr [0], 0x4D795EE1, caller
  eboot+0x847C640, exit 65). The reference takes that lock from its own tick,
  not from inside a native handler; the spawn path does not need it.
* The trampoline bridge itself (guest SysV thunk at 0x908F6B000) is validated by
  the working spawn calls above and by tools/tramp_thunk_hosttest.py.

### 6.5b ground placement and seat warp (live, after the library refactor)

Game 398704 (menu-owned hook), driven through /dev/shm/vice250-cmd on the menu:

    search banshee -> enter
    Banshee -> spawned Banshee handle 0x984024d (placed) [1018 ms]
    Banshee -> spawned Banshee handle 0x1c4028d (placed) [754 ms]
    read-only geometry: player (1754.74,-142.18,1.46), both cars (1754.74,-138.18,2.05)
      => exactly 4.00 m horizontally in front, car origin +0.59 m above player z

Seat warp after the 19:57 fix (PLAYER_PED_ID ref + seat -1/0 retries + kLocalPlayerVeh
check), game 424537, menu 425523:

    toggle "Enter new vehicle" ON; search banshee -> enter
    Banshee -> spawned Banshee handle 0x84015c (placed) (entered) [969 ms]
    read-only: kLocalPlayerVeh (g_base+0xDCEBCE0) = 0x1118a74640
               pool object for handle 0x84015c        = 0x1118a74640   (equal)
               player pos (1890.23,-218.56,2.41) vs car (1890.63,-218.06,2.54) dist 0.65 m
               in_vehicle ptr +0x9C = 0x00084015c
               menu status line: "· vehicle ·"
(The first warp attempt in this session, before the fix, reported "(entered)" while
kLocalPlayerVeh stayed 0: the native had accepted the call but not seated the player.
Fixed by taking the player ref from the PLAYER_PED_ID native, retrying seat -1 then 0
up to 4 times and only reporting success when kLocalPlayerVeh points at the vehicle.)

### 6.6 bug fixed during this session

The first version of scratch reclaim in tramp_spawn.rs compared the whole scratch
against zero outside the data block and forgot to exempt the thunk bytes, so the
second spawn in a process refused with "scratch holds foreign bytes". Fixed by
requiring only the gap [53, 0x80) and the tail after the data block to be zero;
gtavicall was rebuilt and spawns 2-4 above ran on the fixed binary.
