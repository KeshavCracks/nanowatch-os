# NanoWatch link protocol (P3)

The watch and the PC bridge talk over a byte stream (emulated as nRF52840 `UARTE0` at
115200 8N1 in Renode; BLE GATT / WebSocket would carry the same frames on hardware).
Frames are compact fixed binary layouts rather than CBOR: on a 16 KB flash budget the
fixed codec saves both flash and decode code, at the cost of having to bump `VERSION`
for schema changes.

## Frame format

All integers are little-endian.

| offset | size | field |
|---|---|---|
| 0 | 2 | magic `N W` (`0x4e 0x57`) |
| 2 | 1 | version (`1`) |
| 3 | 1 | message type |
| 4 | 4 | sequence number (monotonic per sender, starts at 1) |
| 8 | 2 | payload length (`0..=96`) |
| 10 | n | payload |
| 10+n | 16 | `HMAC-SHA256(key, frame[0..10+n])` truncated to 16 bytes |

Maximum frame size: `10 + 96 + 16 = 122` bytes.

A `str` field is `len:u8` followed by `len` UTF-8 bytes.

## Message types

| type | name | payload |
|---|---|---|
| 1 | `HELLO` | `ver:u8 caps:u16 name:str` |
| 2 | `STATUS` | `battery:u8 hr:u8 state:u8 text:str` |
| 3 | `PROMPT` | `text:str` |
| 4 | `STREAM_DELTA` | `text:str` |
| 5 | `TOOL_REQUEST` | `req_id:u32 tool:u8 text:str` |
| 6 | `APPROVE` | `req_id:u32 decision:u8` (`1` = approve, `2` = reject) |
| 7 | `RESULT` | `req_id:u32 ok:u8 text:str` |
| 8 | `ACK` | `ack_seq:u32` |

Capability bits in `HELLO`: `0x0001` = 240x240 1-bit display, `0x0002` = approval buttons.
State codes in `STATUS`: `0` idle, `1` pending approval, `2` approved/executing,
`3` rejected, `4` done, `5` failed.

## Session rules

- Both sides have a 16-byte pre-shared key. The demo key compiled into the firmware is
  `nanowatch-demo!!`; this is emulator/demo provisioning only, not a production secret.
- Each sender increments its sequence number by one for every frame. Replayed, reordered
  or skipped sequence numbers are rejected.
- The first validly authenticated frame received by a fresh endpoint syncs its receive
  counter to that sequence number (the watch may have broadcast `HELLO` frames before the
  bridge attached). After that the sequence must increase by exactly one.
- Frames with a bad magic, version, length, HMAC, malformed payload or sequence are
  dropped and logged.

## Handshake and approval flow

```text
watch                                            PC bridge
  | -- HELLO (retry every 500 ms until linked) -----> |
  | <-- HELLO (retry every 400 ms until linked) ----- |
  | -- STATUS (battery, hr, READY) -----------------> |
  | <-- TOOL_REQUEST #1 "WRITE approved.txt" -------- |
  |    renders APPROVE? + SW1=OK / SW2=NO             |
  |    user taps SW1 (P0.11)                          |
  | -- APPROVE #1 decision=1 -----------------------> |
  |                                                   | executes the tool
  | <-- RESULT #1 ok=true "WROTE 1 FILE" ------------ |
  |    renders DONE                                   |
  | -- RESULT #1 ok=false "REJECTED BY USER" -------> | (when SW2 is tapped: no execution)
  |    renders REJECTED                               |
```

Tool kinds: `1` = `WRITE <filename>` (bridge writes inside its `--workdir` sandbox; path
separators and `..` are rejected), `2` = `EXEC <command>` (only when the bridge is started
with `--allow-shell`). The watch never runs the model or the tool; it only approves.

## Implementations and shared vector

- Rust (`no_std`): `firmware/proto` — SHA-256/HMAC, payload codec, frame codec, unit tests.
- Python reference: `bridge/nanowatch_proto.py` — used by `bridge/nanowatch_bridge.py`.
- Shared known-answer vector: `firmware/proto/test_vectors/tool_request.hex`

```text
key     = "nanowatch-demo!!"
seq     = 1
message = TOOL_REQUEST req_id=1 tool=1 text="WRITE notes.txt"
frame   = 4e57010501000000150001000000010f5752495445206e6f7465732e747874
          533428597e4ce867c423bc0127e065ee
```

Both test suites assert this exact frame, so the Rust and Python codecs cannot drift apart
silently.
