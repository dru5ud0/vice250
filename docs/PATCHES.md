# PATCHES.md - live single-byte patch toggles

Status: **WORKING, live-verified 2026-12-11 20:29-20:31 on game 439151.**
Two patches can be toggled live; every other patch in the catalogue stays
next-launch only.

## 1. Where the patch catalogue lives

    ~/.config/KytyPS5-Native/patches/PPSA38500.xml          catalogue (49 patches)
    ~/.config/KytyPS5-Native/patches/PPSA38500.xml.enabled  names that are ON at launch
    launcher command line: kyty_emulator ... --game-patch PPSA38500.xml

A patch is a list of <Line Type="byte|bytes" Address="0x..." Value="hex"/> writes.
The launcher/emulator applies the enabled ones when the game starts; nothing is
written into a running process by that path.

## 2. Address mapping (PROVEN, not guessed)

    guest_address = 0x8FFC00000 + XML_Address

i.e. XML addresses are PS5 virtual addresses whose image base is 0x400000, and
Kyty maps the image at 0x900000000, so XML_Address - 0x400000 is the RVA
(equivalently 0x900000000 + RVA = 0x8FFC00000 + XML_Address).

Validation: all 12 currently-enabled patches match their XML Value bytes exactly
at those addresses in the live process (0 differing bytes over ~800 bytes), and
byte-string searches for enabled patches in the live image found them at exactly
BASE+Address.

## 3. Which patches are single-byte?

The catalogue's applied forms were compared byte-by-byte against the live
(pristine) process. Result:

* **Exactly two patches change a single byte**, and both are normally enabled at
  launch, i.e. they start in the PATCHED state:
  | Patch | guest address | pristine original | patched |
  |---|---|---|---|
  | Close Game error fix | 0x9065743B2 | 0x20 | 0x01 |
  | No depth of field | 0x9040252BB | 0x02 | 0x00 |
* Zero currently-off patches differ from pristine in exactly one byte; every
  other patch is multi-byte (2..513 bytes), so for those a live toggle would be
  a multi-byte code rewrite, which is the thing that crashed the game before.

Original bytes were recovered from the pristine gta6-lab/eboot.bin. Its
file-offset -> RVA delta is +0x485D0 (validated at both sites, and independently
against the NATIVE_PLAYER_PED_ID hook-site bytes):
* Close Game error fix: eboot.bin offset 0x65BC96A holds 0x20
  (instruction c7 43 20 20 00 00 00 vs patched c7 43 20 01 00 00 00,
  mov dword [rbx+0x20], 0x20 vs 1 - the close-game flag path).
* No depth of field: eboot.bin offset 0x406D873 holds 0x02
  (48 b8 .. 02 00 00 00 -> mov rax,0x200000002 vs patched 0x200000000).

## 4. Live toggle implementation

    crate::trampoline::patch_byte(pid, guest_addr, expected_old, new_byte) -> io::Result<u8>
    crate::trampoline::patch_byte_revert(pid, guest_addr, expected_patched, original) -> io::Result<u8>
    crate::trampoline::read_guest_byte(pid, guest_addr) -> io::Result<u8>

Safety rules before the write: the address must be in a writable mapping of the
live process, the current byte must equal expected_old (a stale expectation is
refused), the write is one aligned byte store through /proc/pid/mem, and the
byte is read back and returned. The game is NOT stopped and the trampoline hook
is not needed (no gdb, no request block involvement). No instruction-cache flush
is required: Kyty executes the PS5 x86-64 code natively, so caches are coherent
and a single aligned byte store is atomic; the reference's FlushInstructionCache
is a PS5 syscall with no host equivalent or need.

CLI (works with or without the menu running; no hook needed):

    gtavicall patch read  <guest-addr>
    gtavicall patch write <guest-addr> <expected-old-hex> <new-hex>
    gtavicall patch revert <guest-addr> <expected-patched-hex> <original-hex>

## 5. Live test evidence (2026-12-11, game 439151, menu 444834 running)

    before: 0x9065743B2 = 0x01, 0x9040252BB = 0x00, game ALIVE 30+30 fps

    Close Game error fix
      revert 0x01 -> 0x20   observed 0x20
      30 s check            GAME ALIVE, frame generation 30.0 + 30.0 per second
      write  0x20 -> 0x01   observed 0x01
      10 s check            GAME ALIVE, 30.0 + 30.0 per second
      second cycle OFF -> ON (idempotence)                GAME ALIVE
    No depth of field
      revert 0x00 -> 0x02   observed 0x02
      20 s check            GAME ALIVE, 30.0 + 30.0 per second
      write  0x02 -> 0x00   observed 0x00
      final: both bytes at their launched patched values, GAME ALIVE
No crash, no fps drop, no watchdog. Nothing was left in a patched-memory state
that differs from how the game was launched.

Side note: the lead independently wrote 0x7f/0x00 into the "No depth of field"
immediate before this test (0x7f was read from a wrong eboot offset); the site
tolerated it, which additionally shows single-byte writes there are safe, but 0x7f
is a wrong value and the correct original is 0x02 (section 3).

## 6. Menu wiring

features/patches_.rs now starts the PATCHES category with one item per live patch:

    Live: Close Game error fix
    Live: No depth of field

Each reads the current byte and flips it: patched -> original (OFF), original ->
patched (ON), anything else is refused with the observed byte in the message. The
rest of the category is the existing next-launch selection list.

## 7. Why the rest cannot be live in this build

The earlier experiment (BLOCKED.md) reverted a multi-byte patch live and the game
died instantly: other threads can be executing code whose path/state was skipped
by the patch. Single-byte patches avoid torn instruction fetch and (for these two)
only change an immediate/flag in cold-ish paths, which is why they survive. Any
patch that rewrites several bytes stays a selection-for-next-launch item; do not
try to live-toggle those.
