# Limitations

These are measured, not assumed.

## Money cannot be written

The wallet is an inventory service, not the ped money field. `GET_PED_MONEY` returns 0 while the wallet
holds ~100k in currency stacks.

Calling the reference menu's own cash routine (`kInvGiveItem`, handler RVA `0x1ADC2B0`) through the
trampoline returns the engine's failure id (`0x0 == 0x0`) and leaves the stacks untouched. The give path
needs the script lock, and taking that lock from inside a native call site crashes the engine
(null-write assert at `0x906E37930`). Reading the stacks works.

## Multi-byte patches are not live-togglable

47 of the 49 catalogue patches are multi-byte code injections. Writing those into a running process
crashes it - reverting a 6-byte patch live was verified to kill the game instantly. Only the two
single-byte patches have live toggles; everything else applies on the next launch.

## Teleport points

114 verified save-point load-ins, generated from the game's own save data. We do not import third-party
location lists.

## Model changes leave the old body behind

Switching to a non-story body leaves the previous ped in the world as an NPC. Deleting it needs
`Ped_DeferredDestroy` under the script lock, which has the same crash problem as above.

## The trampoline needs an install/uninstall pause

Installation stops threads with `gdb` for a single 4-byte write. On an AMD BC-250 that pause can hit the
GPU watchdog if it happens while the GPU has work in flight (it resets the title, `exit=70`). Install and
uninstall are kept to one short stop each, and the hook is removed on menu exit.

While the hook is installed the guest image is patched in memory only - it does not survive a restart.