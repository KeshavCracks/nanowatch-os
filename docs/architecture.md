# NanoWatch OS — Architecture

## Goals

- A real, memory-first wearable OS in Rust, not a desktop mockup.
- 64 KB RAM design budget, no global heap.
- A wrist control surface for a coding agent running on a PC.
- Fully reproducible in an emulator; no hardware required.

## Layers

    +------------------------------------------+
    | UI        240x240 1-bit, 5x7 font        |
    | tasks     heartbeat / sensor / ui /     |
    |           agent / link                  |
    | kernel    static table, IPC, SysTick    |
    | link      frame codec, HMAC-SHA256-128  |
    | HAL       UARTE0 EasyDMA, GPIO,         |
    |           semihosting                   |
    +------------------------------------------+

## Kernel

- Static task table: five tasks (`heartbeat` 250 ms, `sensor` 500 ms, `ui` 500 ms,
  `agent` 500 ms, `link` 20 ms), each with a period and a next deadline.
- One-shot SysTick: the scheduler arms the timer for the next deadline, not a
  fixed tick. When it fires, the handler advances virtual time and disables the
  counter until the scheduler re-arms it.
- Tickless idle: with no ready task, the kernel executes WFI and sleeps until
  the armed deadline.
- IPC: a fixed-size single-producer/single-consumer ring (8 slots) carries
  heart-rate samples from the sensor task to the UI task.
- The `link` task drains received bytes (UARTE DMA ring), parses frames, and scans
  the two approval buttons every 20 ms. All state is static/stack; no heap.

## Memory

| Region | Budget | P4 actual |
|---|---|---|
| Flash (vector + text + rodata) | 16 KB | 16240 B |
| Static RAM (.data + .bss) | 8 KB | 704 B |
| Framebuffer | 7200 B | 7200 B (stack) |
| Task table | 5 x ~20 B | ~100 B |

The framebuffer is a 240x240 1-bit canvas: 30 bytes per row, 7200 bytes total.
There is no RGB565 backbuffer and no heap. Static RAM is dominated by the UARTE
RX DMA ring (512 B) and TX buffer (160 B), plus the protocol frame buffer.
Flash is close to the 16 KB ceiling (144 B headroom at P4), enforced by
`tools/size.py`.

## Display pipeline

1. The canvas sets or clears a single bit per pixel.
2. Text is drawn from a built-in 5x7 bitmap font, scaled by integer factors and
   word-wrapped inside the agent card.
3. Each state change (boot, idle, pending approval, approved, done/rejected/failed)
   renders a frame, hex-encodes it and streams it over ARM semihosting.
4. Renode captures the stream into `console.log`; `tools/e2e.py` decodes the
   `---FRAME---` blocks and checks their size and the screen markers.
5. The P2 hero GIF was composited from firmware frames by a host script; the
   watch UI itself is produced only by the firmware.

## Agent link (P3/P4 implemented)

- Wire format: fixed binary frames with magic/version/type/sequence/length, an
  HMAC-SHA256 tag truncated to 128 bits, and strict monotonic sequence numbers.
  Full spec: [docs/protocol.md](protocol.md).
- Transport (emulation): nRF52840 `UARTE0` (EasyDMA) connected to Renode's
  `CreateUartPtyTerminal`; the PC bridge opens the PTY. The same frames can be
  carried by BLE GATT or WebSocket on real hardware — only the transport changes.
- Shared codec: `firmware/proto` (Rust `no_std`, reused by the firmware) and
  `bridge/nanowatch_proto.py` (Python reference). Both are tested against the
  same known-answer vector so they cannot drift.
- Messages: `hello`, `status`, `prompt`, `stream_delta`, `tool_request`,
  `approve`, `reject` (decision byte), `result`, `ack`.
- The watch never runs the model. `bridge/nanowatch_bridge.py` owns tool execution:
  `WRITE <file>` writes inside its sandbox workdir; `EXEC <cmd>` is opt-in with
  `--allow-shell`. Nothing executes until an authenticated `APPROVE` frame arrives
  from the wrist.
- Wrist input: `SW1` (P0.11) approves, `SW2` (P0.12) rejects while a request is
  pending. In Renode these are `Miscellaneous.Button` peripherals; `tools/e2e.py`
  injects presses through the Renode monitor socket after the PENDING frame appears.
- Approvals are explicit and request-scoped (`req_id`): stale approvals and
  replayed frames are ignored.

## Security

- Implemented: per-frame HMAC-SHA256-128, strict replay/ordering protection,
  constant-time tag comparison, sandboxed file writes, explicit reject path.
- Demo limitation: the 16-byte key (`nanowatch-demo!!`) is compiled into the
  firmware for emulation; a production build needs pairing (short numeric code/QR)
  and key storage in a secure element (ATECC608A / nRF CryptoCell).
- Future: signed OTA with A/B banks and rollback.

## Power

- Tickless WFI idle; peripherals gated when unused (future).
- 1-bit display and dirty-rectangle updates (P4 re-renders on state change; dirty
  rectangles are future work).
- Future: measure/estimate average current per state and publish a table.

## Emulation and CI

- Renode 1.17.1 runs the nRF52840 platform with UARTE DMA, GPIO buttons and a
  semihosting console. `tools/e2e.py` launches everything, approves one write,
  rejects another, and asserts files, console markers and captured frames.
- CI builds the firmware, runs the Rust protocol tests, enforces flash/RAM
  budgets (`tools/size.py`), runs bridge unit tests, and runs the Renode e2e test.
- The workflow is kept as `docs/ci-workflow.yml`; copy it to
  `.github/workflows/ci.yml` and push with a token that has the `workflow` scope
  to enable it.
