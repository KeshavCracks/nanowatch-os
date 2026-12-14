# NanoWatch OS (working title)

A memory-first smartwatch OS written in Rust (`no_std`, static allocation,
tickless sleep) designed around a strict 64 KB RAM budget — plus an "agent
link" that turns the watch into a physical control surface for a coding agent
(opencode / Claude Code) running on a PC.

> Status: **Phase 2 complete** — the kernel renders its own 240x240 watch UI on an emulated nRF52840.

## Phase 0 results

| Metric | Value |
|---|---|
| Flash (vector table + .text + .rodata) | 1400 B (~1.37 KB) |
| Static RAM (.data + .bss) | 8 B |
| Core | ARM Cortex-M4F (nRF52840) |
| Toolchain | rustc 1.100.1, `thumbv7em-none-eabihf` |
| Emulator | Renode 1.17.1 (`platforms/cpus/nrf52840.repl`) |
| Output | ARM semihosting → `console.log` |

Boot log:

```
[nanowatch] boot ok
[nanowatch] core: Cortex-M4F simulated
[nanowatch] phase: P0 hello-world
```

## Reproduce

```bash
# 1. Rust + Cortex-M target
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
source "$HOME/.cargo/env"
rustup target add thumbv7em-none-eabihf

# 2. Renode (portable build)
#    https://github.com/renode/renode/releases  → linux-portable

# 3. Build
cd firmware
cargo build --release

# 4. Boot on the emulated nRF52840
renode --disable-gui --console -p -P -1 ../boot.resc
cat ../console.log
```

## Layout

```
firmware/        no_std Rust kernel crate
  src/main.rs    entry point + semihosting boot banner
  memory.x       nRF52840 flash/RAM map
boot.resc        Renode script (nRF52840 + semihosting console)
console.log      captured boot output
```

## Roadmap

| Phase | Goal |
|---|---|
| P0 ✅ | Toolchain, Renode, booting kernel, size baseline |
| P1 ✅ | Microkernel core: static task table, one-shot SysTick scheduler, WFI idle, IPC channel |
| P2 ✅ | Firmware-rendered 240x240 1-bit watch UI, headless frame capture |
| P3 | BLE/WebSocket agent link + PC bridge |
| P4 | Tap-to-approve agent actions (hero demo) |
| P5 | WASM app sandbox + install-from-watch |
| P6 | On-device TinyML (gesture / HR anomaly) |
| P7 | Power model, security review, benchmarks |

## Design constraints

- 64 KB RAM design budget; no global heap, `heapless` collections only.
- Dirty-rectangle rendering; no full RGB565 framebuffer.
- Tickless: sleep until the next timer/interrupt.
- Every dependency must justify its flash + RAM cost.

## Phase 1 — microkernel core (complete)

| Metric | Value |
|---|---|
| Virtual Time | 3000 ms |
| Task Switches | 26 |
| Idle Sleeps | 12 |
| Timer Wakeups | 12 |
| Ipc Messages | 5 |
| Flash | 4480 B (4.38 KB) |
| Static RAM | 32 B |

## Watch UI (P2)

![NanoWatch UI](p2-watch-demo.gif)

The kernel renders a 240x240 1-bit framebuffer with a built-in 5x7 font and streams
three frames over semihosting as the agent state changes. The GIF is composited from
those firmware-rendered frames.

| Metric | Value |
|---|---|
| Frame size | 7200 B (1-bit) |
| Frames captured | 3 |
| Flash | 7148 B |
| Static RAM | 32 B |
