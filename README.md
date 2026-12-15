# NanoWatch OS

A memory-first smartwatch OS written in Rust (no_std) that turns your wrist into a physical control surface for a coding agent (opencode / Claude Code) running on your PC.

![NanoWatch UI](p2-watch-demo.gif)

> Status: Phase 4 complete — the watch links to a PC bridge over an authenticated frame protocol, shows the agent's tool request on its firmware-rendered 240x240 display, and approves or rejects it with a wrist tap. Verified end-to-end in Renode.

## Why this is not another watchface demo

- The UI is rendered by the firmware: a 240x240 1-bit framebuffer with a built-in 5x7 font, not a desktop mockup.
- The scheduler is real: 5 static tasks, a one-shot SysTick, tickless WFI idle, and an IPC ring buffer.
- The agent flow is real: the bridge sends a tool request, the watch authenticates it (HMAC-SHA256-128 + strict sequence numbers), the user taps SW1/SW2, and only an approved request executes on the PC.
- The whole thing is reproducible in Colab with Renode. No hardware, no OS install, no cloud.

## Architecture

![architecture](docs/hero.png)

    +---------------------------+     UARTE0 115200 (emulated)      +---------------------------+
    |  watch UI (240x240 1-bit) | <==============================> |  PC bridge daemon         |
    |  heartbeat/sensor/ui/     |   NW frames: HMAC-SHA256-128     |  bridge/nanowatch_bridge.py|
    |  agent/link tasks         |   strict monotonic sequence      |  approve -> run tool      |
    +---------------------------+                                  +-------------+-------------+
                                                                                 |
                                                                   +-------------v-------------+
                                                                   |  sandbox workdir / tools  |
                                                                   +---------------------------+

More detail: [docs/architecture.md](docs/architecture.md) and [docs/protocol.md](docs/protocol.md)

## Metrics (P4)

| Metric | Value |
|---|---|
| Flash | 16240 B (budget 16384 B, 144 B headroom) |
| Static RAM | 704 B (budget 8192 B) |
| Framebuffer | 7200 B (1-bit, stack) |
| Tasks | 5 static |
| Scheduler | one-shot SysTick, 64 MHz |
| Idle | WFI between deadlines |
| Link | UARTE0 EasyDMA, 115200 8N1 |
| Auth | HMAC-SHA256 truncated to 128 bits, strict seq |
| Frames captured (e2e) | 7 x 7200 B (BOOT, IDLE, PENDING, APPROVED, DONE, PENDING, REJECTED) |
| Emulator | Renode 1.17.1, nRF52840 |

## Boot + approval log (from `console.log`)

    [kernel] NanoWatch microkernel v0.4
    [kernel] display: 240x240 1-bit, firmware renderer
    [kernel] scheduler: 5 static tasks, tickless idle
    [kernel] link: uarte0 115200, hmac-sha256-128, strict seq
    [ui] frame screen=BOOT hr=63
    ...
    [link] rx hello name=pc-bridge caps=0x0003 seq=1
    [link] secure channel established: hmac-sha256-128, strict seq
    [ui] frame screen=IDLE hr=63
    ...
    [link] rx tool_request #1 tool=1 'WRITE approved.txt'
    [ui] frame screen=PENDING hr=63
    ...
    [link] tx 6 seq=2 bytes=31
    [input] wrist tap: APPROVE req #1 -> tx
    [ui] frame screen=APPROVED hr=63
    ...
    [link] rx result #1 ok=true 'WROTE 1 FILE'
    [ui] frame screen=DONE hr=65
    ...
    [link] rx tool_request #2 tool=1 'WRITE rejected.txt'
    [ui] frame screen=PENDING hr=75
    ...
    [link] tx 6 seq=10 bytes=31
    [input] wrist tap: REJECT req #2 -> tx
    [ui] frame screen=REJECTED hr=76

Firmware-rendered approval screen (decoded from `console.log`):

![P4 approve screen](p4-watch-approve.png)

## Reproduce

    # 1. Rust + Cortex-M target
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    source "$HOME/.cargo/env"
    rustup target add thumbv7em-none-eabihf

    # 2. Renode portable build (tested with 1.17.1)
    #    https://github.com/renode/renode/releases
    #    export RENODE=/path/to/renode/renode

    # 3. Protocol tests (Rust no_std crate + Python reference)
    cargo test --manifest-path firmware/proto/Cargo.toml
    python3 -m unittest discover -s bridge -p 'test_*.py'

    # 4. Build firmware + budget check
    cd firmware
    cargo build --release
    python3 ../tools/size.py target/thumbv7em-none-eabihf/release/nanowatch-fw

    # 5. End-to-end: Renode + bridge + approve + reject (about 15 s)
    cd ..
    python3 tools/e2e.py --renode "$RENODE" --skip-build
    # add --write-console to refresh ./console.log, --keep to inspect artifacts

The e2e script boots Renode headless with UART0 on a PTY, two virtual buttons
(`sw1` = P0.11 approve, `sw2` = P0.12 reject) and a TCP monitor socket. It waits
until the firmware renders the PENDING frame, injects a wrist tap, and asserts:
approved writes happen only after approval, rejected writes never happen, and the
watch renders DONE / REJECTED with 7 captured 240x240 1-bit frames.

### Manual bridge use (Colab / Linux)

    # Terminal 1: boot Renode with boot.resc (console.log -> /content/nanowatch/console.log)
    cd firmware
    renode --disable-gui --console -p -P 4444 ../boot.resc
    # In the Renode monitor, tap the wrist while a request is pending:
    #   gpio0.sw1 Press   /   gpio0.sw1 Release   (approve)
    #   gpio0.sw2 Press   /   gpio0.sw2 Release   (reject)

    # Terminal 2: run the PC bridge and ask the wrist to approve a file write
    python3 bridge/nanowatch_bridge.py --pty /tmp/nanowatch-uart --write notes.txt --workdir /tmp/nw-sandbox

`--exec "cmd" --allow-shell` requests approval to run a shell command instead.
The bridge also accepts `--key <32 hex chars>`; the demo key compiled into the
firmware is `nanowatch-demo!!` (emulator/demo only, not production provisioning).

## Layout

    firmware/                  no_std Rust kernel crate
      src/main.rs              scheduler, IPC, app/link state machine, buttons
      src/ui.rs                watch screens
      src/font.rs              1-bit canvas, 5x7 font, semihosting frame dump
      src/uart.rs              nRF52840 UARTE0 EasyDMA TX/RX driver
      proto/                   no_std link protocol crate (SHA-256/HMAC, frames, tests)
      memory.x                 nRF52840 flash/RAM map
    bridge/
      nanowatch_proto.py       Python reference protocol implementation
      nanowatch_bridge.py      PC bridge daemon + Renode monitor client
      test_proto.py            shared-vector + codec tests
      test_bridge.py           session/replay/approve/reject tests (no emulator needed)
    tools/e2e.py               Renode e2e runner (approve + reject scenarios)
    tools/size.py              flash/RAM budget check
    boot.resc                  Renode script (nRF52840 + UART PTY + buttons + semihosting)
    console.log                captured P4 e2e boot + frame stream
    docs/architecture.md       design notes
    docs/protocol.md           wire format + approval flow
    docs/ci-workflow.yml       CI template (copy to .github/workflows/ci.yml with a workflow-scoped token)

## Roadmap

| Phase | Goal |
|---|---|
| P0 done | Toolchain, Renode, booting kernel, size baseline |
| P1 done | Static tasks, one-shot SysTick, WFI idle, IPC |
| P2 done | Firmware-rendered 240x240 UI, headless frames |
| P3 done | Authenticated agent link + PC bridge |
| P4 done | Tap-to-approve agent actions end to end |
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
