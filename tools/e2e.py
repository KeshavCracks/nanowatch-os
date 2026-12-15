#!/usr/bin/env python3
"""End-to-end P3/P4 test: Renode watch + PC bridge + wrist taps.

Flow:
  1. build firmware (unless --skip-build)
  2. boot the nRF52840 machine in Renode with UART0 on a PTY, semihosting console
     to a file, and two virtual buttons (sw1=P0.11 approve, sw2=P0.12 reject)
  3. handshake with the PC bridge over the authenticated link
  4. request WRITE approved.txt -> wait until the watch renders PENDING -> press sw1
     -> assert the file exists and the watch renders DONE
  5. request WRITE rejected.txt -> wait for PENDING -> press sw2
     -> assert the file does NOT exist and the watch renders REJECTED

Only stdlib Python is required. Run on Linux (Colab) with Renode 1.17.x.
"""
from __future__ import annotations

import argparse
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "bridge"))
import nanowatch_bridge as bridge_mod  # noqa: E402
import nanowatch_proto as proto  # noqa: E402


def log(msg: str) -> None:
    print(msg, flush=True)


def free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def find_renode(explicit: str | None) -> Path:
    candidates = [explicit, os.environ.get("RENODE"), shutil.which("renode")]
    for c in candidates:
        if c:
            p = Path(c)
            if p.exists() and p.is_file():
                return p.resolve()
            w = shutil.which(c)
            if w:
                return Path(w).resolve()
    raise SystemExit("Renode not found; pass --renode /path/to/renode or set RENODE")


def build_firmware(fw_dir: Path) -> None:
    log("[e2e] building firmware (cargo build --release)")
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
    subprocess.run([cargo, "build", "--release"], cwd=fw_dir, check=True)


def write_boot_script(path: Path, repl: Path, pty: Path, console: Path, elf: Path) -> None:
    text = f""":name: nanowatch-p4-e2e
using sysbus
mach create "nanowatch"
machine LoadPlatformDescription @{repl}
emulation CreateUartPtyTerminal "uartterm" "{pty}"
connector Connect sysbus.uart0 uartterm
machine LoadPlatformDescriptionFromString "semihosting: CPU.SemihostingHandler @ cpu"
machine LoadPlatformDescriptionFromString "console: UART.SemihostingUart @ semihosting .InputOutputError"
sysbus.cpu.semihosting.console CreateFileBackend @{console} true
machine LoadPlatformDescriptionFromString "sw1: Miscellaneous.Button @ gpio0 11 {{ -> gpio0@11 }}"
machine LoadPlatformDescriptionFromString "sw2: Miscellaneous.Button @ gpio0 12 {{ -> gpio0@12 }}"
sysbus LoadELF @{elf}
start
"""
    path.write_text(text, encoding="utf-8")


def read_from(path: Path, offset: int) -> bytes:
    try:
        with open(path, "rb") as f:
            f.seek(offset)
            return f.read()
    except OSError:
        return b""


def wait_console(path: Path, needle: bytes, timeout: float, start: int = 0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if needle in read_from(path, start):
            return True
        time.sleep(0.05)
    return False


def decode_frames(raw: bytes):
    frames = []
    marker = b"---FRAME---\n"
    parts = raw.split(marker)
    for part in parts[1:]:
        lines = []
        for line in part.split(b"\n"):
            line = line.strip()
            if len(line) == 64 and all(c in b"0123456789abcdef" for c in line):
                lines.append(line)
            else:
                break
        if lines:
            try:
                frames.append(b"".join(bytes.fromhex(l.decode()) for l in lines))
            except ValueError:
                pass
    return frames


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="NanoWatch P3/P4 end-to-end Renode test")
    ap.add_argument("--renode", help="path to Renode executable (default: $RENODE or PATH)")
    ap.add_argument("--skip-build", action="store_true")
    ap.add_argument("--keep", action="store_true", help="keep the temp directory and log its path")
    ap.add_argument("--write-console", action="store_true", help="copy captured console.log into the repo root")
    ap.add_argument("--workdir", help="sandbox directory for approved writes (default: temp dir)")
    args = ap.parse_args(argv)

    renode = find_renode(args.renode)
    renode_dir = renode.parent
    repl = renode_dir / "platforms/cpus/nrf52840.repl"
    if not repl.exists():
        raise SystemExit(f"nRF52840 platform description not found at {repl}")

    fw_dir = ROOT / "firmware"
    if not args.skip_build:
        build_firmware(fw_dir)
    elf = fw_dir / "target/thumbv7em-none-eabihf/release/nanowatch-fw"
    if not elf.exists():
        raise SystemExit(f"firmware ELF not found: {elf}")

    tmp = Path(tempfile.mkdtemp(prefix="nanowatch-e2e-"))
    pty_path = tmp / "uart.pty"
    console_path = tmp / "console.log"
    boot_script = tmp / "boot.resc"
    renode_log = tmp / "renode.log"
    workdir = Path(args.workdir) if args.workdir else tmp / "sandbox"
    workdir.mkdir(parents=True, exist_ok=True)

    port = free_port()
    write_boot_script(boot_script, repl, pty_path, console_path, elf)

    proc = None
    monitor = None
    transport = None
    rc = 1
    try:
        log(f"[e2e] starting Renode on monitor port {port}")
        with open(renode_log, "wb") as out:
            proc = subprocess.Popen(
                [str(renode), "--disable-gui", "-p", "-P", str(port), str(boot_script)],
                stdout=out,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
            )

        # Wait for the PTY and monitor port.
        deadline = time.monotonic() + 40
        while not pty_path.exists():
            if proc.poll() is not None:
                raise RuntimeError(f"Renode exited early:\n{renode_log.read_text(errors='replace')[-2000:]}")
            if time.monotonic() > deadline:
                raise TimeoutError("PTY did not appear")
            time.sleep(0.1)
        deadline = time.monotonic() + 20
        while True:
            try:
                monitor = bridge_mod.MonitorClient("127.0.0.1", port, timeout=14)
                break
            except OSError:
                if time.monotonic() > deadline:
                    raise TimeoutError("could not connect to Renode monitor")
                time.sleep(0.2)
        # Make sure the machine is actually running before we talk to the UART.
        if not wait_console(console_path, b"[kernel] link:", 20):
            raise TimeoutError("firmware boot log not seen in console.log")

        transport = bridge_mod.PtyTransport(str(pty_path), wait_s=5)
        session = bridge_mod.LinkSession(transport, logger=lambda m: log(m))
        bridge = bridge_mod.Bridge(session, workdir=workdir)

        # Quiet the noisy per-frame rx logging a little: keep everything, it is useful evidence.
        bridge_mod.handshake(session, timeout=25)
        log("[e2e] bridge <-> watch handshake complete (HMAC + seq verified)")

        def press_after_pending(session_obj, button: str, console_offset: int, state: dict):
            if state.get("pressed"):
                return
            if b"screen=PENDING" in read_from(console_path, console_offset):
                log(f"[e2e] PENDING frame rendered; injecting wrist tap on {button} (P0.{11 if button == 'sw1' else 12})")
                monitor.press_button(button)
                state["pressed"] = True

        # Scenario A: approve
        console_offset = console_path.stat().st_size if console_path.exists() else 0
        state_a: dict = {}
        approved, ok, res = bridge.request_action(
            bridge_mod.TOOL_WRITE_FILE,
            "WRITE approved.txt",
            timeout=25,
            on_tick=lambda s: press_after_pending(s, "sw1", console_offset, state_a),
        )
        if not (approved and ok and res == "WROTE 1 FILE"):
            raise AssertionError(f"approve scenario failed: approved={approved} ok={ok} res={res!r}")
        approved_file = workdir / "approved.txt"
        if not approved_file.exists() or "NanoWatch" not in approved_file.read_text(encoding="utf-8"):
            raise AssertionError("approved.txt was not written after approval")
        if not wait_console(console_path, b"screen=DONE", 8, console_offset):
            raise AssertionError("watch never rendered DONE")
        log("[e2e] APPROVE flow OK: wrist tap -> file written -> DONE rendered")

        time.sleep(0.4)  # let the DONE screen settle before the next request

        # Scenario B: reject
        console_offset = console_path.stat().st_size if console_path.exists() else 0
        state_b: dict = {}
        approved, ok, res = bridge.request_action(
            bridge_mod.TOOL_WRITE_FILE,
            "WRITE rejected.txt",
            timeout=25,
            on_tick=lambda s: press_after_pending(s, "sw2", console_offset, state_b),
        )
        if approved or ok or res != "REJECTED BY USER":
            raise AssertionError(f"reject scenario failed: approved={approved} ok={ok} res={res!r}")
        if (workdir / "rejected.txt").exists():
            raise AssertionError("rejected.txt must not exist after rejection")
        if not wait_console(console_path, b"screen=REJECTED", 8, console_offset):
            raise AssertionError("watch never rendered REJECTED")
        log("[e2e] REJECT flow OK: wrist tap -> no file written -> REJECTED rendered")

        # Verify the captured UI frames.
        raw = console_path.read_bytes()
        frames = decode_frames(raw)
        if len(frames) < 6:
            raise AssertionError(f"expected at least 6 rendered frames, got {len(frames)}")
        if any(len(f) != 240 * 240 // 8 for f in frames):
            raise AssertionError("decoded frame has wrong size")
        screens = []
        for name in (b"screen=PENDING", b"screen=APPROVED", b"screen=DONE", b"screen=REJECTED"):
            if name not in raw:
                raise AssertionError(f"missing {name.decode()} marker in console.log")
            screens.append(name.decode())
        for marker in (b"hmac-sha256-128", b"[input] wrist tap: APPROVE", b"[input] wrist tap: REJECT"):
            if marker not in raw:
                raise AssertionError(f"missing {marker.decode()} in console.log")

        log(f"[e2e] captured {len(frames)} firmware-rendered 240x240 1-bit frames; markers: {', '.join(screens)}")

        if args.write_console:
            dest = ROOT / "console.log"
            dest.write_bytes(raw)
            log(f"[e2e] wrote {dest} ({len(raw)} bytes)")

        log("[e2e] PASS")
        rc = 0
    except Exception as e:
        log(f"[e2e] FAIL: {type(e).__name__}: {e}")
        try:
            if renode_log.exists():
                log("[e2e] --- renode.log tail ---")
                log(renode_log.read_text(errors="replace")[-3000:])
            if console_path.exists():
                log("[e2e] --- console.log tail ---")
                log(console_path.read_text(errors="replace")[-3000:])
        except Exception:
            pass
        rc = 1
    finally:
        try:
            if monitor is not None:
                monitor.quit()
        except Exception:
            pass
        try:
            if transport is not None:
                transport.close()
        except Exception:
            pass
        try:
            if monitor is not None:
                monitor.close()
        except Exception:
            pass
        if proc is not None:
            try:
                proc.wait(timeout=5)
            except Exception:
                proc.kill()
        if args.keep or rc != 0:
            log(f"[e2e] artifacts kept in {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)
    return rc


if __name__ == "__main__":
    raise SystemExit(main())
