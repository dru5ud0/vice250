# Architecture

Two processes and one injected library.

```
┌─────────────────────────────┐         ┌──────────────────────────────┐
│ KytyPS5-Native (game)       │         │ menu process (Rust)          │
│                             │         │                              │
│  Vulkan swapchain           │◄────────│  state + input + execution   │
│   └─ Vice250 layer          │  draws  │                              │
│  guest image                │◄────────│  script-tick trampoline      │
└─────────────────────────────┘         └──────────────┬───────────────┘
                                                       │
                                    /dev/shm/vice250-state (UI state)  
                                    /dev/shm/vice250-cmd   (commands)   
```

## Layer

`layer/` is an implicit Vulkan layer (`VK_LAYER_VICE250_overlay`). It links `ash` and `fontdue`,
hooks `vkCreateInstance`, `vkCreateDevice`, `vkCreateSwapchainKHR` and `vkQueuePresentKHR`, and draws a
900x620 opaque panel over the presented image:

* the menu is rasterised on a worker thread into a BGRA buffer (Rajdhani TTF, vector icons, ON/OFF pills),
* `vkQueuePresentKHR` waits for the swapchain image, barriers it to `TRANSFER_DST`, uploads the buffer
  with `vkCmdCopyBufferToImage` and barriers it back,
* no readback, no blend pass - the panel is written over the frame, so the game keeps its own pacing.

Cost: 0.06-0.10 ms per frame on a BC-250. The game stays at its normal 30 + 30 (FSR frame generation).

Rendering is driven by generation counters: the worker renders only when the state file's revision
changes, so an idle menu costs nothing.

## Menu process

`menu/` is a normal Rust binary (`vice250`). It owns:

* the feature registry (14 categories, ~630 items) built from the native table,
* selection, search, descriptions and the persistent config (`/dev/shm/vice250-menu.json`),
* input: DualSense over `evdev` (d-pad arrives as `ABS_HAT0X/Y`; toggle is d-pad left + R3 or a double-tap),
  keyboard over `evdev` with an X11 fallback, and a line-based command channel,
* execution: every action becomes one or more native calls.

State is published every 500 ms by writing a temp file and renaming it over `/dev/shm/vice250-state`.

## Script-tick trampoline

Calling natives from outside the game works for reads but fails for anything that allocates engine
objects: the handlers expect the script VM state that only exists inside the game's own tick.

The trampoline puts our code there:

* hook site `0x906C7C1FB` (guest), original bytes `E8 50 4E 38 F9` (`call 0x900001050`)
* a 164-byte stub is written at `0x908F6A800`, a request block at `0x908F6AA00`,
* the `rel32` of the call is rewritten to target the stub; the stub saves registers, polls the request
  block, calls the requested handler with a prepared `CallContext`, stores the 128-bit result, restores
  registers and finally performs the original call,
* installation stops all threads with `gdb` for the single 4-byte write, then detaches; no debugger is
  used afterwards - requests are pure memory writes.

Request latency is one script tick (~30 ms at 30 fps). If the game is paused the requests time out
cleanly instead of corrupting state.

## Native calls

The handler table maps 6,472 native hashes to handler RVAs. Arguments are `u64` slots: floats are `f32`
bit patterns, vectors take two slots, entity references take two slots (low/high). `CallContext` is
`{ args*, ret*, argc, pad }`.

Two features need more than a single native:

* **vehicle spawn** - archetype-map lookup (rebuilt per launch), `StreamRequest`, ready poll,
  `kLastCheatVehicle` sentinel, `SpawnVehicleByHash64`, handle resolve, ground placement and optional
  seat warp. See [`SPAWN.md`](SPAWN.md).
* **player model change** - `SET_PLAYER_MODEL` is a dead stub in this build; the working route is the ped
  factory: descriptor fill, `Ped_CreateFromDescriptor`, pool resolve, `CHANGE_PLAYER_PED`, verified with
  `GET_ENTITY_MODEL`.

## Live patches

Only patches that differ from the original in a single byte can be toggled in place: one aligned byte
store plus read-back. `patches.rs` still handles the normal next-launch path through the launcher's
enabled list.