# NanoWatch OS — Architecture

## Goals

- A real, memory-first wearable OS in Rust, not a desktop mockup.
- 64 KB RAM design budget, no global heap.
- A wrist control surface for a coding agent running on a PC.
- Fully reproducible in an emulator; no hardware required.

## Layers

    +------------------------------------------+
    | UI        240x240 1-bit, 5x7 font        |
    | tasks     heartbeat / sensor / ui / agent|
    | kernel    static table, IPC, SysTick     |
    | HAL       cortex-m, semihosting, (BLE)   |
    +------------------------------------------+

## Kernel

- Static task table: four Task records, each with a period and a next deadline.
- One-shot SysTick: the scheduler arms the timer for the next deadline, not a
  fixed tick. When it fires, the handler advances virtual time and disables the
  counter until the scheduler re-arms it.
- Tickless idle: with no ready task, the kernel executes WFI and sleeps until
  the armed deadline.
- IPC: a fixed-size single-producer/single-consumer ring (8 slots) carries
  heart-rate samples from the sensor task to the UI task.

## Memory

| Region | Budget | P2 actual |
|---|---|---|
| Flash (vector + text + rodata) | 16 KB | 7148 B |
| Static RAM (.data + .bss) | 8 KB | 32 B |
| Framebuffer | 7200 B | 7200 B (stack) |
| Task table | 4 x ~20 B | ~80 B |

The framebuffer is a 240x240 1-bit canvas: 30 bytes per row, 7200 bytes total.
There is no RGB565 backbuffer and no heap.

## Display pipeline

1. The canvas sets or clears a single bit per pixel.
2. Text is drawn from a built-in 5x7 bitmap font, scaled by integer factors.
3. Each frame is hex-encoded and streamed over ARM semihosting.
4. Renode captures the stream into console.log.
5. A host script decodes the hex back into a 1-bit image and composites the
   watch bezel and GIF.

This means the demo frames are produced by the firmware itself, not by Python.

## Agent link (P3 design)

- Transport: BLE GATT (watch to phone/PC) or WebSocket over WiFi.
- Framing: CBOR messages with a small fixed schema.
- Messages: hello, status, prompt, stream_delta, tool_request, approve, reject,
  result.
- The watch never runs the model. A PC bridge daemon owns the agent process
  (opencode serve or claude -p) and translates between the agent and the watch.
- Approvals are explicit: a tool request blocks until the wrist sends approve
  or reject, with an HMAC over the request id.

## Security

- Pairing with a short numeric code or QR scan.
- Per-message HMAC; replay protection with a monotonic counter.
- Future: secure element (ATECC608A) or nRF CryptoCell for key storage.
- Signed OTA images with A/B banks and rollback.

## Power

- Tickless WFI idle; peripherals gated when unused.
- 1-bit display and dirty-rectangle updates.
- Future: measure/estimate average current per state and publish a table.

## Emulation and CI

- Renode runs the nRF52840 platform with a semihosting console.
- CI builds the firmware and enforces flash/RAM budgets (tools/size.py).
- The frame stream makes UI regressions visible without hardware.

The CI workflow is kept as docs/ci-workflow.yml; copy it to .github/workflows/ci.yml
and push with a token that has the workflow scope to enable it.
