# Comparison

How Vice250 compares with the mod menus people usually run for GTA VI on PS5, and what is still missing here.

## At a glance

| | Leonida / LeonidaX | Americas | Vice | Basic Menu | **Vice250** |
|---|---|---|---|---|---|
| Platform | PS5 (jailbreak), payload | PS5 payload | PS5 payload | PS5 payload | **KytyPS5-Native on Linux** |
| Runs inside the game process | yes | yes | yes | yes | **yes - script tick trampoline** |
| Install | inject payload | inject payload | inject payload | inject payload | **Vulkan layer + one binary, no game files** |
| Categories / items | ~10 / ~150 | 11 cats, 22 pages | 15 cats | large | **14 tabs / 633 items** |
| Vehicle spawn | yes | yes | 254 vehicles | yes | **252 vehicles, ground-placed, seat warp** |
| Player model change | yes | yes | yes | yes | **8 story/cutscene bodies + revert** |
| Money write | yes | yes | yes | yes | **no - blocked (see LIMITATIONS.md)** |
| Teleport points | many | many | many | 1100+ | **114 (verified load-ins)** |
| Patch toggles | yes | yes | yes, live | yes | **49 selectable (next launch) + 2 live** |
| Search | yes | yes | yes | yes | **yes, cross-tab** |
| Item descriptions | some | 117 | yes | some | **633/633** |
| Persistent config | yes | yes | config.json | yes | **yes** |
| Controller-first UI | yes | yes | yes | yes | **yes (DualSense, d-pad + R3)** |
| Works without jailbreak | no | no | no | no | **yes** |

## Where the PS5 menus are ahead

* **Money.** They run inside the game with the script lock, so the inventory give path works. From a native
  call site it does not (see below).
* **Teleport catalogue.** Hundreds to 1100+ hand-curated points.
* **Aim assist / free cam / noclip.** They get a per-frame callback and can drive the player every tick.
  Vice250 runs one request per script tick, which is enough for actions but not for continuous control.
* **Weapon attachments and tints, vehicle upgrades.** These go through the same inventory/service paths that
  need the script lock.

## Where Vice250 is ahead

* **No jailbreak, no payload, no emulator fork.** A Vulkan implicit layer draws into the swapchain and a
  normal process drives the game.
* **Item coverage and documentation.** 633 items, every one with a one-line description, plus 27 animations
  and 49 patches wired into the same menu.
* **Measured honesty.** Everything in `LIMITATIONS.md` was tested on hardware, including the things that do
  not work.

## Missing, and why

| Missing | Status | Reason |
|---|---|---|
| Money write | blocked | inventory give needs the script lock; taking it from a native call site crashes the engine (null-write assert) |
| Live toggle for most patches | blocked | 47 of 49 patches are multi-byte code injections; writing them into a running game crashes it |
| Aim / free cam / noclip | in progress | needs a per-tick execution queue instead of one request per tick |
| Weapon attachments / tints | in progress | same service path as money |
| Vehicle upgrades | in progress | the mod natives are not in this build's handler table |
| More teleports | in progress | only adding points we can verify ourselves; no third-party location lists |
| Old body cleanup after model change | in progress | needs `Ped_DeferredDestroy` under the script lock |

## Emulator-side menus

There is one other public menu project for Kyty: a fork of KytyPS5-Native that adds an in-emulator overlay
(C++, ImGui) and a loader for the closed-source Leonida menu ELF. That approach needs a patched emulator and
a menu binary that is not publicly licensed. Vice250 needs neither: it runs on the stock emulator and every
line of it is in this repository.