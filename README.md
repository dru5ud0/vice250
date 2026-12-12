# Vice250

**A Rust in-game trainer for GTA VI (`PPSA38500`) on KytyPS5-Native.** 633 features in 14 categories, drawn
straight into the game's swapchain by a Rust Vulkan layer, driven by a Rust process that runs its calls
inside the game's own script tick.

No emulator fork. No game files. No jailbreak. Everything here is Rust - the layer and the menu are ~3 MB
of release binaries.

| | |
|---|---|
| ![menu](docs/images/menu.jpg) | ![spawn](docs/images/spawn.jpg) |
| Menu, SELF tab | A spawned Banshee, on the ground, menu open |
| ![lucia](docs/images/lucia.jpg) | ![model](docs/images/model-change.jpg) |
| In game, menu open | Player model change |
| ![spawn list](docs/images/spawn-list.jpg) | |
| SPAWN tab, 252 vehicles | |

## Features

| Category | Items | What is in it |
|---|---|---|
| SELF | 29 | god mode, health, stamina, focus, wanted level, invisibility, collision, freeze, super jump, no ragdoll, heal/refill |
| WEAPONS | 10 | infinite ammo, no reload, explosive rounds, one-shot kill, give all weapons, parachute, max ammo, remove weapons |
| VEHICLES | 14 | god mode, bulletproof tyres, engine, fuel, repair, flip, empty, speed boost, jump, warp, doors, delete |
| SPAWN | 253 | 252 vehicles, placed on the ground 4 m ahead, optional "enter new vehicle" |
| TELEPORT | 114 | verified save-point load-ins |
| WORLD | 55 | clock, time scale, traffic density, blackout, cash readers |
| WEATHER | 36 | every weather type, plus freeze |
| PATCHES | 51 | 49 catalogue patches (next launch) and 2 live single-byte toggles |
| MODELS | 10 | 8 player bodies, revert to original, model readout |
| ENTITY / CAMERA / ANIMS / CHAOS / EXTRA | 45 | pool stats, camera, 27 animations, chaos items, diagnostics |

Search works across every tab, each item has a one-line description, and the menu remembers its tab, selection and visibility between runs.

## How it works

```
  KytyPS5-Native (game)                     menu process (Rust)
  ├─ Vulkan swapchain ──► layer ──► draws the panel into the presented image
  └─ guest image      ──► trampoline ──► runs natives inside the game's script tick
```

* **Layer** (`layer/`) - an implicit Vulkan layer written with `ash` and `fontdue`. It hooks `vkQueuePresentKHR`, uploads a CPU-rendered 900x620 panel into the swapchain image and presents. No readback, no extra pass.
* **Menu** (`menu/`) - owns state, input and execution. Publishes state to `/dev/shm/vice250-state`, takes input from the DualSense, a keyboard or a command channel.
* **Trampoline** - a 164-byte guest stub hooked at `0x906C7C1FB` runs requested natives from inside the game's script tick. That is what makes entity creation (vehicle spawn) possible from outside the process.

Details: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Comparison

Side-by-side with the PS5 menus (Leonida, Americas, Vice, Basic Menu), including what they have that this does not: [`docs/COMPARISON.md`](docs/COMPARISON.md).

## Requirements

* Linux x86_64 with a Vulkan 1.3 driver
* [KytyPS5-Native](https://github.com/MastaG/KytyPS5-Native) with GTA VI running
* Rust stable, and a C compiler for the ptrace helper
* Developed and measured on an AMD BC-250 - see [`docs/BC250.md`](docs/BC250.md) for the exact kernel parameters and emulator settings

## Installation

### 1. Get the source and build

```sh
git clone https://github.com/dru5ud0/vice250
cd vice250

# allows the menu process to attach to the game (Yama ptrace_scope)
gcc -shared -fPIC -O2 -o helpers/libptrace_any.so helpers/ptrace_any.c

# builds the layer and the menu into target/release/
cargo build --release
```

Expected artifacts:

```
target/release/libvice250_layer.so   the Vulkan layer
target/release/vice250               the menu
target/release/gtavicall             CLI for native calls, spawn and patches
```

### 2. Install the layer manifest

```sh
./scripts/install-layer.sh
```

This writes `~/.local/share/vulkan/implicit_layer.d/VK_LAYER_VICE250_overlay.json` pointing at the built library.

### 3. Launch the game with the layer enabled

```sh
LD_PRELOAD="$PWD/helpers/libptrace_any.so" \
VK_LAYER_PATH="$PWD/target/release" \
VK_INSTANCE_LAYERS=VK_LAYER_VICE250_overlay \
  /path/to/your-kyty-launch.sh
```

Use the launcher you normally play with - just add the three variables in front of it. The overlay appears once the game reaches gameplay.

### 4. Start the menu

In a second terminal:

```sh
./target/release/vice250
```

It prints `attached=true` and installs the script-tick trampoline. Wait for `gameplay` in the emulator log before starting the menu; if the menu says `game not attached`, start it again.

### 5. Check it works

```sh
cat /dev/shm/vice250-state     # the UI state the layer is drawing
```

Press d-pad left + R3 (or Tab) to show or hide the menu.

## Controls

| Action | DualSense | Keyboard |
|---|---|---|
| Show / hide | d-pad left + R3, or double-tap R3 | Tab |
| Move | d-pad up / down | Up / Down |
| Change tab | d-pad left / right | Left / Right |
| Activate | Cross | Enter |
| Back | Circle | Escape |
| Search | - | `/` |

Commands can be sent to `/dev/shm/vice250-cmd`, one per line: `toggle`, `show`, `hide`, `up`, `down`, `left`, `right`, `enter`, `search <text>`, `clear`, `quit`.

## Environment variables

| Variable | Effect |
|---|---|
| `KYTY_VICE250_DEBUG=1` | layer logging |
| `KYTY_VICE250_STATE=<path>` | override the state file |
| `KYTY_VICE250_PAD=<event>` | force an input device |
| `KYTY_VICE250_NO_TRAMP=1` | run native calls through the debugger path instead of the trampoline |

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| No overlay | layer not loaded: check `VK_LAYER_PATH` and `VK_INSTANCE_LAYERS`, then look for `VICE250` in the game log |
| `game not attached` | menu started before gameplay - restart it after the emulator is in game |
| `trampoline not installed` | guest image not loaded yet, or the process is not ptraceable - check `LD_PRELOAD` of the helper |
| Actions time out | the game is paused; the script tick is stopped |
| Menu ignores the controller | the pad is not bound: the log lists the device it found |
| Everything black after a reboot | the desktop session is still locked; unlocking fixes the emulator window |

## Status

Working and verified on live hardware: overlay, 14 tabs, search, descriptions, persistent config, vehicle spawn with ground placement and seat warp, player model change, live single-byte patch toggles.

### In progress

| Item | State |
|---|---|
| Aim / free cam / noclip | needs a per-tick execution queue instead of one request per tick |
| Weapon attachments and tints | needs the inventory service (same path as money) |
| Vehicle upgrades | mod natives are not in this build's handler table |
| More teleport points | 114 today, only adding spots verified in game |
| Old-body cleanup after model change | needs the script lock |
| Money write | blocked - see `docs/LIMITATIONS.md` |
| Live toggles for multi-byte patches | blocked - see `docs/LIMITATIONS.md` |

## Credits

* [KytyPS5-Native](https://github.com/MastaG/KytyPS5-Native) - the emulator this targets
* [KytyPS5](https://github.com/KytyPS5/KytyPS5) - upstream emulator
* [Rajdhani](https://fonts.google.com/specimen/Rajdhani) by Indian Type Foundry - UI font, SIL Open Font License

## Disclaimer

No game code, assets, saves or patches are included. This is a UI and automation layer for a game you already own and run yourself. Use at your own risk.

## License

MIT - see [LICENSE](LICENSE).