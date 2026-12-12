# Vice250

An in-game trainer for **GTA VI** (`PPSA38500`) running under **KytyPS5-Native**, drawn straight into the game's swapchain by an implicit Vulkan layer.

No emulator fork. No game files. A Vulkan layer in Rust draws the overlay, and a small Rust process drives the game's own native table.

| | | |
|---|---|---|
| ![menu](docs/images/menu.jpg) | ![spawn](docs/images/spawned-vehicle.jpg) | ![model](docs/images/model-change.jpg) |
| Menu, 14 categories | Spawned vehicle, seated | Player model change |

## Features

| Category | Items | Highlights |
|---|---|---|
| SELF | 29 | god mode, health, stamina, focus, wanted level, invisibility, collision, freeze, super jump, no ragdoll |
| WEAPONS | 10 | infinite ammo, no reload, explosive rounds, one-shot kill, give all weapons, parachute |
| VEHICLES | 14 | god mode, bulletproof tyres, engine, fuel, repair, flip, empty, boost, jump, warp, doors, delete |
| SPAWN | 253 | 252 vehicles, ground-placed 4 m ahead, optional "enter new vehicle" |
| TELEPORT | 114 | verified save-point load-ins |
| WORLD | 55 | clock, time scale, traffic density, blackout, cash readers |
| WEATHER | 36 | every weather type, plus freeze |
| PATCHES | 51 | 49 catalogue patches (next launch) + 2 live single-byte toggles |
| MODELS | 10 | 8 player bodies, revert to original, model readout |
| ENTITY / CAMERA / ANIMS / CHAOS | 45 | pool stats, camera, 27 animations, chaos items |

Search works across all tabs, every item has a one-line description, and the menu remembers its tab, selection and visibility.

## How it works

```
  KytyPS5-Native (game)                     menu process (Rust)
  ├─ Vulkan swapchain ──► layer ──► draws the panel into the presented image
  └─ guest image      ──► trampoline ──► runs natives inside the game's script tick
```

* **Layer** (`layer/`) - implicit Vulkan layer, `ash` + `fontdue`. Hooks `vkQueuePresentKHR`, uploads a
  CPU-rendered 900x620 panel into the swapchain image and presents. No readback, no blend pass.
* **Menu** (`menu/`) - owns state, input and execution. Publishes to `/dev/shm/vice250-state`, reads input
  from the DualSense, keyboard or a command channel.
* **Trampoline** - a 164-byte guest stub hooked at `0x906C7C1FB` runs requested natives from inside the
  game's script tick. This is what makes entity creation possible from outside the process.

See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for the details.

## Running on the BC-250

Developed on an **AMD BC-250** (RDNA2 APU) with CachyOS, the `linux-cachyos-bc250` kernel and MastaG's
KytyPS5-Native build. The exact kernel parameters, emulator environment (upscaler, frame generation,
stability flags, memory sizing) and launch-script exports are in [`docs/BC250.md`](docs/BC250.md).

Overlay cost on this hardware: **0.06-0.10 ms per frame**; the game stays at 30 + 30 (FSR3 frame generation).

## Requirements

* Linux x86_64, Vulkan 1.3 driver
* [KytyPS5-Native](https://github.com/MastaG/KytyPS5-Native) with GTA VI
* Rust stable

## Install

```sh
git clone https://github.com/dru5ud0/vice250
cd vice250
gcc -shared -fPIC -O2 -o helpers/libptrace_any.so helpers/ptrace_any.c
cargo build --release                 # builds the layer and the menu
./scripts/install-layer.sh            # installs the implicit layer manifest

# launch the game with the layer active
LD_PRELOAD="$PWD/helpers/libptrace_any.so" \
VK_LAYER_PATH="$PWD/target/release" VK_INSTANCE_LAYERS=VK_LAYER_VICE250_overlay \
  /path/to/your-kyty-launch.sh

# in another terminal
./target/release/vice250
```

Environment variables:

| Variable | Effect |
|---|---|
| `KYTY_VICE250_DEBUG=1` | layer logging |
| `KYTY_VICE250_STATE=<path>` | state file override |
| `KYTY_VICE250_PAD=<event>` | force an input device |
| `KYTY_VICE250_NO_TRAMP=1` | disable the script-tick trampoline |

## Controls

| Action | DualSense | Keyboard |
|---|---|---|
| Show / hide | d-pad left + R3, or double-tap R3 | Tab |
| Move | d-pad up / down | arrows |
| Change tab | d-pad left / right | arrows |
| Activate | X | Enter |
| Back | O | Escape |
| Search | - | `/` |

Line commands can be written to `/dev/shm/vice250-cmd`: `toggle`, `show`, `hide`, `up`, `down`, `left`,
`right`, `enter`, `search <text>`, `quit`.

## Status

Working and verified on the live game: overlay, 14 categories, search, descriptions, persistent config,
vehicle spawn with ground placement and seat warp, player model change, live single-byte patch toggles.

### In progress

| Item | Where it stands |
|---|---|
| Aim / free-cam / noclip | needs a per-tick execution queue instead of one request per tick |
| Weapon attachments and tints | needs inventory service calls (same path as money) |
| Vehicle upgrades | the mod natives are not present in this build's handler table |
| More teleport points | 114 today; only adding spots we can verify ourselves |
| Old-body cleanup after model change | needs the script lock, see `docs/LIMITATIONS.md` |
| Money write | blocked - inventory service needs the script lock |
| Multi-byte live patch toggles | blocked - writing multi-byte code into a running game crashes it |

## Limitations

The measured limits (money, live patches, teleport count, model-change leftovers, GPU watchdog during
trampoline install) are documented in [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md).

## Credits

* [KytyPS5-Native](https://github.com/MastaG/KytyPS5-Native) - the emulator this targets
* [KytyPS5](https://github.com/KytyPS5/KytyPS5) - upstream
* [Rajdhani](https://fonts.google.com/specimen/Rajdhani) by Indian Type Foundry - UI font, SIL Open Font License

## Disclaimer

No game code, assets, saves or patches are included. This is a UI and automation layer for a game you
already own and run yourself. Use at your own risk.

## License

MIT - see [LICENSE](LICENSE).