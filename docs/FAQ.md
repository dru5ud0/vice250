# FAQ

### Does this need a jailbroken PS5?
No. This runs on **KytyPS5-Native on Linux**. It is a Vulkan layer plus a normal program; there is no payload,
no dongle and no emulator fork.

### Which game dump do I need?
The normal **packed `.zar`**. I run `PPSA38500-app.zar` straight from an external SSD - no unpacking, and no
special dump for the BC-250.

### Does it work on other GPUs?
The layer is a standard Vulkan implicit layer, so it should. Only the BC-250 is tested; the docs describe the
settings used there. Please open an issue with your GPU and driver if you try it.

### Why do most patches need a game restart?
47 of the 49 patches are **multi-byte code injections**. Writing those into a running process kills it - I
tested it, the game dies instantly. Only the two **single-byte** patches can be flipped live. Patches are
chosen in the menu and written to the launcher's enabled list, so they apply on the next start.

### Why can't I add money?
The wallet is an inventory service that needs the game's **script lock**. Calling its give path from a native
call site returns the engine's failure id and leaves the stacks untouched; forcing the lock crashes the game.
Reads work, writes do not. Details in [LIMITATIONS.md](LIMITATIONS.md).

### Can I run it next to another mod menu?
Two overlay layers fighting over the same swapchain is a bad idea. Use one at a time.

### Which controller?
A DualSense over `evdev`, plus a keyboard, plus a line-based command channel.
Show / hide is **d-pad left + R3** or a **double-tap R3**. The d-pad arrives as `ABS_HAT0X/Y`, not `BTN_DPAD`.

### Is it safe to use?
It is a single-player, offline setup - there are no online services involved. Still: back up your saves before
turning on anything you have not tried, because a crashed game can corrupt the current session.

### How much does the overlay cost?
0.06-0.10 ms per frame on the BC-250. The game keeps its normal 30 + 30 with FSR frame generation.

### What breaks when the game updates?
The menu reads the game's native handler table and a few fixed addresses. A new game build can invalidate them.
Re-check the preflight (`gtavicall tramp check`) after an update.

### I get `trampoline not installed`
The guest image is not loaded yet (still booting) or the process is not ptraceable. Start the menu after the
game reaches gameplay, and launch the game with `helpers/libptrace_any.so` preloaded.

### Nothing happens when I press buttons
The emulator was probably started before the controller was connected, or the session is locked. The menu log
prints the input device it found.