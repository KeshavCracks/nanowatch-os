#!/usr/bin/env python3
"""NanoWatch PC bridge daemon (P3/P4).

Owns the link to the watch over a byte-stream transport (Renode PTY in emulation),
authenticates every frame with HMAC-SHA256-128 + strict sequence numbers, sends
TOOL_REQUESTs to the wrist, and executes the action only after an APPROVE tap.

Stdlib only. See docs/protocol.md for the wire format.
"""
from __future__ import annotations

import argparse
import collections
import errno
import os
import re
import select
import shutil
import socket
import subprocess
import sys
import time
from pathlib import Path

try:  # Unix only; the PTY transport is used on Linux/Colab. Tests can import this on Windows.
    import termios
    import tty
except ImportError:  # pragma: no cover
    termios = None
    tty = None

sys.path.insert(0, str(Path(__file__).resolve().parent))
import nanowatch_proto as proto  # noqa: E402

TOOL_WRITE_FILE = 1
TOOL_SHELL = 2
MAX_RESULT_TEXT = 60


def log_line(msg: str) -> None:
    print(msg, flush=True)


class PtyTransport:
    """Raw PTY byte stream exposed by Renode's CreateUartPtyTerminal."""

    def __init__(self, path: str, wait_s: float = 30.0):
        deadline = time.monotonic() + wait_s
        while not os.path.exists(path):
            if time.monotonic() > deadline:
                raise TimeoutError(f"PTY {path} did not appear within {wait_s}s")
            time.sleep(0.05)
        self.path = path
        self.fd = os.open(path, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        if tty is not None:
            try:
                tty.setraw(self.fd)
            except termios.error:
                pass

    def read(self, timeout: float = 0.05) -> bytes:
        try:
            ready, _, _ = select.select([self.fd], [], [], timeout)
        except (OSError, ValueError):
            return b""
        if not ready:
            return b""
        try:
            data = os.read(self.fd, 4096)
        except OSError as e:
            if e.errno in (errno.EAGAIN, errno.EWOULDBLOCK, errno.EIO):
                return b""
            raise
        return data

    def write(self, data: bytes) -> None:
        view = memoryview(data)
        sent = 0
        while sent < len(data):
            try:
                n = os.write(self.fd, view[sent:])
                sent += n
            except BlockingIOError:
                time.sleep(0.001)

    def close(self) -> None:
        try:
            os.close(self.fd)
        except OSError:
            pass


def _strip_telnet(data: bytes) -> bytes:
    """Remove telnet IAC negotiation bytes that Renode's monitor port emits."""
    out = bytearray()
    i = 0
    while i < len(data):
        b = data[i]
        if b != 0xFF:
            out.append(b)
            i += 1
            continue
        if i + 1 >= len(data):
            break
        cmd = data[i + 1]
        if cmd == 0xFF:
            out.append(0xFF)
            i += 2
        elif cmd in (0xFA,):  # subnegotiation until IAC SE
            j = data.find(b"\xff\xf0", i + 2)
            i = len(data) if j < 0 else j + 2
        elif cmd in (0xFB, 0xFC, 0xFD, 0xFE):
            i += 3
        else:
            i += 2
    return bytes(out)


class MonitorClient:
    """Minimal Renode monitor client over TCP (used to inject virtual wrist taps)."""

    def __init__(self, host: str, port: int, timeout: float = 5.0):
        self.sock = socket.create_connection((host, port), timeout=timeout)
        self.sock.settimeout(0.2)
        self.buf = b""
        self.timeout = timeout
        self._read_until_prompt(timeout)

    # Renode's monitor prompt changes with the current machine: "(monitor) " before a machine
    # exists, then "(nanowatch) " etc. Match any "(name) " prompt at the end of the buffer.
    _PROMPT_RE = re.compile(rb"\([A-Za-z0-9_.-]+\) $")

    def _read_until_prompt(self, timeout: float) -> str:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            matches = list(self._PROMPT_RE.finditer(self.buf))
            if matches:
                m = matches[-1]
                out = self.buf[: m.start()]
                self.buf = self.buf[m.end() :]
                return _strip_telnet(out).decode("utf-8", "replace")
            try:
                chunk = self.sock.recv(4096)
            except socket.timeout:
                continue
            if not chunk:
                break
            self.buf += chunk
        raise TimeoutError("Renode monitor did not return a prompt")

    def cmd(self, command: str, timeout: float = 5.0) -> str:
        self.sock.sendall(command.encode("utf-8") + b"\r\n")
        return self._read_until_prompt(timeout)

    def press_button(self, name: str, hold_s: float = 0.12) -> None:
        self.cmd(f"gpio0.{name} Press")
        time.sleep(hold_s)
        self.cmd(f"gpio0.{name} Release")

    def quit(self) -> None:
        try:
            self.sock.sendall(b"quit\r\n")
        except OSError:
            pass

    def close(self) -> None:
        try:
            self.sock.close()
        except OSError:
            pass


class LinkSession:
    """Authenticated, replay-protected message session over a byte-stream transport."""

    def __init__(self, transport, key: bytes = proto.DEFAULT_KEY, logger=log_line):
        if len(key) != proto.KEY_LEN:
            raise ValueError(f"key must be {proto.KEY_LEN} bytes")
        self.transport = transport
        self.key = key
        self.log = logger
        self.parser = proto.FrameParser()
        self.tx_seq = 0
        self.rx_last = 0
        self.connected = False
        self.events = collections.deque()

    def send(self, msg_type: int, **fields) -> int:
        self.tx_seq += 1
        frame = proto.encode_message(self.key, self.tx_seq, msg_type, **fields)
        self.transport.write(frame)
        return self.tx_seq

    def send_message(self, msg_type: int, payload: bytes) -> int:
        self.tx_seq += 1
        self.transport.write(proto.encode_frame(self.key, self.tx_seq, msg_type, payload))
        return self.tx_seq

    def poll(self, timeout: float = 0.05):
        data = self.transport.read(timeout)
        if not data:
            return []
        new_events = []
        for raw in self.parser.feed(data):
            try:
                seq, msg = proto.parse_frame(self.key, raw)
            except proto.ProtocolError as e:
                self.log(f"[bridge] rx rejected: {e}")
                continue
            if seq == 0:
                self.log("[bridge] rx rejected: seq=0")
                continue
            if self.rx_last != 0 and seq != self.rx_last + 1:
                self.log(f"[bridge] rx rejected: seq={seq} expected={self.rx_last + 1} (replay/out-of-order)")
                continue
            # First valid frame syncs the receive counter (the watch may have sent HELLOs before we attached).
            self.rx_last = seq
            fields = msg.decode()
            self.events.append((msg.type, fields))
            new_events.append((msg.type, fields))
            self.log(f"[bridge] rx {msg.name} seq={seq} {fields}")
        return new_events

    def drain(self, timeout: float = 0.0) -> None:
        if timeout > 0:
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                self.poll(0.02)
        else:
            while True:
                evs = self.poll(0.0)
                if not evs:
                    # keep anything already queued for handlers but drop stale duplicates
                    break

    def wait_for(self, msg_type: int, predicate=None, timeout: float = 5.0, on_tick=None):
        deadline = time.monotonic() + timeout
        while True:
            while self.events:
                typ, fields = self.events.popleft()
                if typ == msg_type and (predicate is None or predicate(fields)):
                    return fields
                self._handle_background(typ, fields)
            if on_tick is not None:
                on_tick(self)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return None
            self.poll(min(0.05, remaining))

    def _handle_background(self, typ: int, fields: dict) -> None:
        if typ == proto.HELLO:
            self.connected = True
        elif typ == proto.STATUS:
            self.log(
                f"[bridge] watch status: battery={fields['battery']}% hr={fields['hr']} "
                f"state={fields['state']} '{fields['text']}'"
            )


def handshake(session: LinkSession, timeout: float = 20.0, logger=log_line) -> None:
    deadline = time.monotonic() + timeout
    next_hello = 0.0
    while time.monotonic() < deadline:
        now = time.monotonic()
        if not session.connected and now >= next_hello:
            session.send(
                proto.HELLO,
                ver=proto.VERSION,
                caps=proto.CAP_DISPLAY_1BIT | proto.CAP_APPROVAL_BUTTONS,
                name="pc-bridge",
            )
            logger(f"[bridge] tx HELLO seq={session.tx_seq} (attempt)")
            next_hello = now + 0.4
        for typ, fields in session.poll(0.05):
            if typ == proto.HELLO:
                was = session.connected
                session.connected = True
                if not was:
                    logger(
                        f"[bridge] watch authenticated: HELLO name={fields['name']} "
                        f"caps=0x{fields['caps']:04x} (hmac-sha256-128, strict seq)"
                    )
            elif typ == proto.STATUS:
                was = session.connected
                session.connected = True
                if not was:
                    logger("[bridge] watch authenticated (first frame STATUS) (hmac-sha256-128, strict seq)")
                logger(
                    f"[bridge] watch status: battery={fields['battery']}% hr={fields['hr']} "
                    f"state={fields['state']} '{fields['text']}'"
                )
        if session.connected:
            return
    raise TimeoutError("watch did not authenticate within timeout")


class Bridge:
    """Sends tool requests to the wrist and executes them only after approval."""

    def __init__(self, session: LinkSession, workdir: str | Path = ".", allow_shell: bool = False, logger=log_line):
        self.session = session
        self.workdir = Path(workdir).resolve()
        self.workdir.mkdir(parents=True, exist_ok=True)
        self.allow_shell = allow_shell
        self.log = logger
        self.next_req_id = 1

    def _safe_target(self, filename: str) -> Path:
        name = filename.strip()
        if not name or "/" in name or "\\" in name or name in (".", "..") or ":" in name:
            raise ValueError(f"unsafe filename: {filename!r}")
        target = (self.workdir / name).resolve()
        if target.parent != self.workdir:
            raise ValueError(f"path escapes sandbox: {filename!r}")
        return target

    def _execute_write(self, text: str):
        # text = "WRITE <filename>"
        parts = text.split(None, 1)
        if len(parts) != 2 or parts[0].upper() != "WRITE":
            return False, "BAD TOOL TEXT"
        try:
            target = self._safe_target(parts[1])
            payload = f"written by NanoWatch after wrist approval at {time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime())}\n"
            target.write_text(payload, encoding="utf-8")
            return True, "WROTE 1 FILE"
        except OSError as e:
            return False, f"WRITE FAILED: {e.strerror or 'IO ERROR'}"[:MAX_RESULT_TEXT]
        except ValueError:
            return False, "UNSAFE PATH"

    def _execute_shell(self, text: str):
        if not self.allow_shell:
            return False, "SHELL TOOL DISABLED"
        parts = text.split(None, 1)
        if len(parts) != 2 or parts[0].upper() != "EXEC":
            return False, "BAD TOOL TEXT"
        try:
            proc = subprocess.run(
                parts[1],
                shell=True,
                cwd=self.workdir,
                capture_output=True,
                text=True,
                timeout=30,
            )
            output = (proc.stdout or proc.stderr or "").strip().replace("\n", " ")
            ok = proc.returncode == 0
            tail = output[-36:] if output else ("OK" if ok else "NO OUTPUT")
            return ok, f"EXIT {proc.returncode}: {tail}"[:MAX_RESULT_TEXT]
        except subprocess.TimeoutExpired:
            return False, "COMMAND TIMEOUT"
        except OSError:
            return False, "EXEC FAILED"

    def request_action(
        self,
        tool: int,
        text: str,
        req_id: int | None = None,
        timeout: float = 30.0,
        on_tick=None,
    ):
        """Send TOOL_REQUEST and block until the wrist approves or rejects it.

        Returns (approved: bool, result_ok: bool, result_text: str).
        `on_tick(session)` is called while waiting (the e2e harness uses it to emulate a wrist tap).
        """
        if req_id is None:
            req_id = self.next_req_id
            self.next_req_id += 1
        self.session.send(proto.TOOL_REQUEST, req_id=req_id, tool=tool, text=text)
        self.log(f"[bridge] tx TOOL_REQUEST #{req_id} '{text}' -- waiting for wrist decision")
        decision = None
        deadline = time.monotonic() + timeout
        while decision is None:
            while self.session.events:
                typ, fields = self.session.events.popleft()
                if typ == proto.APPROVE:
                    if fields.get("req_id") == req_id:
                        decision = fields["decision"]
                        break
                    self.log(f"[bridge] ignoring APPROVE for stale request #{fields.get('req_id')}")
                else:
                    self.session._handle_background(typ, fields)
            if decision is not None:
                break
            if on_tick is not None:
                on_tick(self.session)
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                self.log(f"[bridge] timeout waiting for wrist decision on #{req_id}")
                self.session.send(proto.RESULT, req_id=req_id, ok=False, text="APPROVAL TIMEOUT")
                return False, False, "APPROVAL TIMEOUT"
            self.session.poll(min(0.05, remaining))

        if decision == proto.DECISION_REJECT:
            self.log(f"[bridge] wrist REJECTED req #{req_id} -> not executing")
            self.session.send(proto.RESULT, req_id=req_id, ok=False, text="REJECTED BY USER")
            return False, False, "REJECTED BY USER"

        self.log(f"[bridge] wrist APPROVED req #{req_id} -> executing '{text}'")
        if tool == TOOL_WRITE_FILE:
            ok, res = self._execute_write(text)
        elif tool == TOOL_SHELL:
            ok, res = self._execute_shell(text)
        else:
            ok, res = False, "UNKNOWN TOOL"
        res = res[:MAX_RESULT_TEXT]
        self.session.send(proto.RESULT, req_id=req_id, ok=ok, text=res)
        self.log(f"[bridge] tx RESULT #{req_id} ok={ok} '{res}'")
        return True, ok, res


def parse_key(value: str | None) -> bytes:
    if not value:
        return proto.DEFAULT_KEY
    raw = bytes.fromhex(value)
    if len(raw) != proto.KEY_LEN:
        raise SystemExit(f"--key must be {proto.KEY_LEN} bytes of hex ({proto.KEY_LEN * 2} hex chars)")
    return raw


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="NanoWatch PC bridge daemon")
    ap.add_argument("--pty", required=True, help="PTY path exposed by Renode (CreateUartPtyTerminal)")
    ap.add_argument("--key", help="16-byte hex pre-shared key (default: demo key)")
    ap.add_argument("--workdir", default=".", help="sandbox directory for approved file writes/commands")
    ap.add_argument("--write", metavar="FILE", help="ask the wrist to approve writing FILE (tool=WRITE)")
    ap.add_argument("--exec", dest="shell_cmd", metavar="CMD", help="ask the wrist to approve running CMD (requires --allow-shell)")
    ap.add_argument("--allow-shell", action="store_true", help="allow TOOL_SHELL EXEC requests")
    ap.add_argument("--timeout", type=float, default=30.0, help="seconds to wait for the wrist decision")
    args = ap.parse_args(argv)

    key = parse_key(args.key)
    transport = PtyTransport(args.pty)
    session = LinkSession(transport, key=key)
    bridge = Bridge(session, workdir=args.workdir, allow_shell=args.allow_shell)
    rc = 0
    try:
        handshake(session)
        if args.write:
            approved, ok, res = bridge.request_action(TOOL_WRITE_FILE, f"WRITE {args.write}", timeout=args.timeout)
            print(f"[bridge] done approved={approved} ok={ok} result={res}", flush=True)
            rc = 0 if (approved and ok) else 1
        elif args.shell_cmd:
            approved, ok, res = bridge.request_action(TOOL_SHELL, f"EXEC {args.shell_cmd}", timeout=args.timeout)
            print(f"[bridge] done approved={approved} ok={ok} result={res}", flush=True)
            rc = 0 if (approved and ok) else 1
        else:
            print("[bridge] connected; relaying watch status (Ctrl+C to stop)", flush=True)
            while True:
                for typ, fields in session.poll(0.2):
                    session._handle_background(typ, fields)
    except KeyboardInterrupt:
        pass
    except TimeoutError as e:
        print(f"[bridge] error: {e}", flush=True)
        rc = 2
    finally:
        transport.close()
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
