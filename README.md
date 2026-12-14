# NanoWatch OS

A memory-first smartwatch OS written in Rust (no_std) that turns your wrist into a physical control surface for a coding agent (opencode / Claude Code) running on your PC.

![NanoWatch UI](p2-watch-demo.gif)

> Status: Phase 2 complete — the kernel renders its own 240x240 watch UI on an emulated nRF52840.

## Why this is not another watchface demo

- The UI is rendered by the firmware: a 240x240 1-bit framebuffer with a built-in 5x7 font, not a desktop mockup.
- The scheduler is real: 4 static tasks, a one-shot SysTick, tickless WFI idle, and an IPC ring buffer.
- The agent flow is real: the watch shows an approval request, the user approves on the wrist, and the agent state advances.
- The whole thing is reproducible in Colab with Renode. No hardware, no OS install, no cloud.

## Architecture

![architecture](docs/hero.png)

    +---------------------------+
    |  watch UI (240x240 1-bit) |
    |  heartbeat / sensor / ui  |
    |  agent task               |
    +-------------+-------------+
                  | CBOR over BLE / WebSocket
    +-------------v-------------+
    |  PC bridge daemon         |
    |  opencode serve / claude  |
    +-------------+-------------+
                  |
    +-------------v-------------+
    |  repo - tools - tests     |
    +---------------------------+

More detail: [docs/architecture.md](docs/architecture.md)

## Metrics (P2)

| Metric | Value |
|---|---|
| Flash | 7148 B (6.98 KB) |
| Static RAM | 32 B |
| Framebuffer | 7200 B (1-bit, stack) |
| Tasks | 4 static |
| Scheduler | one-shot SysTick, 64 MHz |
| Idle | WFI between deadlines |
| Frames captured | 3 x 7200 B |
| Emulator | Renode 1.17.1, nRF52840 |

## Boot log

    [kernel] NanoWatch microkernel v0.2
    [kernel] display: 240x240 1-bit, firmware renderer
    [kernel] scheduler: 4 static tasks, tickless idle
    ...
    [kernel] ===== P2 summary =====
    [kernel] virtual time     : 3000 ms
    [kernel] task switches    : 26
    [kernel] idle sleeps      : 12
    [kernel] timer wakeups    : 12
    [kernel] ipc messages     : 5
    [kernel] frames rendered  : 3

## Reproduce

    # 1. Rust + Cortex-M target
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    source "$HOME/.cargo/env"
    rustup target add thumbv7em-none-eabihf

    # 2. Renode portable build
    #    https://github.com/renode/renode/releases

    # 3. Build
    cd firmware
    cargo build --release

    # 4. Boot on the emulated nRF52840
    renode --disable-gui --console -p -P -1 ../boot.resc
    cat ../console.log

## Layout

    firmware/            no_std Rust kernel crate
      src/main.rs        scheduler, IPC, 1-bit renderer, frame dump
      memory.x           nRF52840 flash/RAM map
    boot.resc            Renode script (nRF52840 + semihosting)
    console.log          captured boot + frame stream
    docs/architecture.md design notes
    tools/size.py        flash/RAM budget check
    docs/ci-workflow.yml CI template (needs workflow-scoped token)

## Roadmap

| Phase | Goal |
|---|---|
| P0 done | Toolchain, Renode, booting kernel, size baseline |
| P1 done | Static tasks, one-shot SysTick, WFI idle, IPC |
| P2 done | Firmware-rendered 240x240 UI, headless frames |
| P3 | BLE/WebSocket agent link + PC bridge |
| P4 | Tap-to-approve agent actions end to end |
| P5 | WASM app sandbox + install from the watch |
| P6 | On-device TinyML (gesture / HR anomaly) |
| P7 | Power model, security review, benchmarks |

## Design constraints

- 64 KB RAM design budget; no global heap; fixed-size collections.
- 1-bit rendering, dirty rectangles, no full RGB565 framebuffer.
- Tickless idle: arm the next deadline, then WFI.
- Every dependency must justify its flash and RAM cost.

## License

MIT
