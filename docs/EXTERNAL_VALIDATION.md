# External validation (from modmenu-study, round 12)

Public project: github.com/tmghd272/KytyPS5-Native-BC-250-LeonidaMenu (emulator FORK, C++).

## Their hook is OUR hook

* Their loader installs a 13-byte stub at console `0x707c1fb` = RVA **0x6C7C1FB** = our guest `0x906C7C1FB`,
  calling RVA `0x1050` - the same site Vice250's trampoline uses. Independent confirmation the site is correct.
* They can only do it because they ARE the emulator: guest memory is host memory, so they use
  `AllocateRuntimeMemory` + `ProtectGuestMemory` + memcpy. They add no script context we do not already get
  by running at that call site.

## What we do NOT need from them

* The Leonida menu ELF is not in their repo and has no license (a public mirror ships it without a LICENSE file).
  Do not bundle it. SKIP the loader.
* Their `gameMenu.cpp` is host-side ImGui (GPLv2) - ideas only, no code.

## Ideas worth adopting (ranked)

1. **Vehicle spawn state machine** (bizkut/OpenLeonidaLoader `hook_vehicle.inc:245-378`): REQUEST_MODEL, then
   `GAME_VEHICLE_CREATE_REQUEST` RVA `0x71dd370` (160-byte request / 96-byte result, status 5 = created,
   status 1 = retry), poll the vehicle pool for the model, release. We already spawn via
   StreamRequest + SpawnVehicleByHash64 (verified 4/4 models), so this is a fallback only.
2. **Live single-byte patch toggles**: one atomic byte write, current value verified, `atomic_ref<u8>` CAS,
   icache flush, rollback on failure. Our attempt to revert a MULTI-byte patch live crashed the game, but a
   single byte with CAS + flush is a different risk profile - worth prototyping on one byte-sized patch.
3. **Performance overlay UX**: FPS / 1%-low / hitch computed from guest flips + emulator counters.

## Consequences for Vice250

* Populate a SPAWN category from the verified spawn path (254 vehicle models in research/gta6-menu-base/src/Vehicles.h).
* Model/wardrobe change becomes plausible with the same in-tick streaming (SET_PLAYER_MODEL after REQUEST_MODEL).
* Live patch toggles: prototype on a 1-byte patch with CAS + icache flush before enabling in the menu.