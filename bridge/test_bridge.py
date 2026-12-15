"""Unit tests for the bridge session logic (no Renode or hardware needed)."""
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import nanowatch_bridge as bridge_mod  # noqa: E402
import nanowatch_proto as proto  # noqa: E402


class FakeTransport:
    def __init__(self):
        self.rx = bytearray()
        self.tx = bytearray()
        self.closed = False

    def read(self, timeout=0.05):
        data = bytes(self.rx)
        self.rx.clear()
        return data

    def write(self, data):
        self.tx.extend(data)

    def close(self):
        self.closed = True


class WatchSim:
    """Minimal watch-side frame sender for tests."""

    def __init__(self, transport, key=proto.DEFAULT_KEY, seq=0):
        self.transport = transport
        self.key = key
        self.seq = seq

    def send(self, msg_type, **fields):
        self.seq += 1
        frame = proto.encode_message(self.key, self.seq, msg_type, **fields)
        self.transport.rx.extend(frame)
        return frame


def drain_frames(data):
    parser = proto.FrameParser()
    out = []
    for raw in parser.feed(bytes(data)):
        _, msg = proto.parse_frame(proto.DEFAULT_KEY, raw)
        out.append((msg.type, msg.decode()))
    return out


class SessionTests(unittest.TestCase):
    def test_first_frame_sync_then_strict_monotonic_sequence(self):
        tr = FakeTransport()
        watch = WatchSim(tr)
        # Watch already emitted HELLOs 1..4 before the bridge attached; bridge first sees seq 5.
        watch.seq = 4
        watch.send(proto.HELLO, ver=1, caps=3, name="nanowatch")
        watch.send(proto.STATUS, battery=80, hr=64, state=0, text="READY")

        session = bridge_mod.LinkSession(tr, logger=lambda m: None)
        evs = session.poll(0.0)
        self.assertEqual([t for t, _ in evs], [proto.HELLO, proto.STATUS])
        self.assertEqual(session.rx_last, 6)

        # Replay of seq 6 must be rejected and not delivered.
        tr.rx.extend(proto.encode_message(proto.DEFAULT_KEY, 6, proto.STATUS, battery=80, hr=64, state=0, text="REPLAY"))
        evs = session.poll(0.0)
        self.assertEqual(evs, [])

        # Skipped sequence number must be rejected.
        tr.rx.extend(proto.encode_message(proto.DEFAULT_KEY, 8, proto.STATUS, battery=80, hr=64, state=0, text="GAP"))
        self.assertEqual(session.poll(0.0), [])

        # Correct next seq 7 is accepted.
        tr.rx.extend(proto.encode_message(proto.DEFAULT_KEY, 7, proto.ACK, ack_seq=6))
        evs = session.poll(0.0)
        self.assertEqual([t for t, _ in evs], [proto.ACK])

    def test_tampered_and_wrong_key_frames_dropped(self):
        tr = FakeTransport()
        session = bridge_mod.LinkSession(tr, logger=lambda m: None)
        good = proto.encode_message(proto.DEFAULT_KEY, 1, proto.ACK, ack_seq=1)
        tampered = bytearray(good)
        tampered[10] ^= 0x40
        tr.rx.extend(bytes(tampered))
        self.assertEqual(session.poll(0.0), [])
        self.assertEqual(session.rx_last, 0)

        tr.rx.extend(proto.encode_message(b"wrong-key-000000", 1, proto.ACK, ack_seq=1))
        self.assertEqual(session.poll(0.0), [])

        tr.rx.extend(good)
        evs = session.poll(0.0)
        self.assertEqual(len(evs), 1)
        self.assertEqual(evs[0][0], proto.ACK)


class BridgeFlowTests(unittest.TestCase):
    def make_bridge(self, tmpdir):
        tr = FakeTransport()
        watch = WatchSim(tr)
        watch.send(proto.HELLO, ver=1, caps=3, name="nanowatch")
        session = bridge_mod.LinkSession(tr, logger=lambda m: None)
        bridge_mod.handshake(session, timeout=2.0, logger=lambda m: None)
        bridge = bridge_mod.Bridge(session, workdir=tmpdir, logger=lambda m: None)
        return tr, watch, session, bridge

    def tap_on_request(self, tr, watch, decision):
        state = {"sent": False}

        def on_tick(_session):
            if state["sent"]:
                return
            sent = drain_frames(tr.tx)
            reqs = [f for t, f in sent if t == proto.TOOL_REQUEST]
            if reqs:
                watch.send(proto.APPROVE, req_id=reqs[-1]["req_id"], decision=decision)
                state["sent"] = True

        return on_tick, state

    def test_approve_executes_write_and_sends_result(self):
        with tempfile.TemporaryDirectory() as tmp:
            tr, watch, session, bridge = self.make_bridge(tmp)
            on_tick, state = self.tap_on_request(tr, watch, proto.DECISION_APPROVE)
            approved, ok, res = bridge.request_action(
                bridge_mod.TOOL_WRITE_FILE, "WRITE approved.txt", timeout=2.0, on_tick=on_tick
            )
            self.assertTrue(state["sent"])
            self.assertTrue(approved)
            self.assertTrue(ok)
            self.assertEqual(res, "WROTE 1 FILE")
            self.assertIn("NanoWatch", (pathlib.Path(tmp) / "approved.txt").read_text())
            frames = drain_frames(tr.tx)
            types = [(t, f) for t, f in frames]
            self.assertEqual(types[0][0], proto.HELLO)
            self.assertEqual(types[1][0], proto.TOOL_REQUEST)
            self.assertEqual(types[2][0], proto.RESULT)
            self.assertEqual(types[2][1], {"req_id": 1, "ok": True, "text": "WROTE 1 FILE"})

    def test_reject_does_not_execute_and_sends_result(self):
        with tempfile.TemporaryDirectory() as tmp:
            tr, watch, session, bridge = self.make_bridge(tmp)
            on_tick, state = self.tap_on_request(tr, watch, proto.DECISION_REJECT)
            approved, ok, res = bridge.request_action(
                bridge_mod.TOOL_WRITE_FILE, "WRITE rejected.txt", timeout=2.0, on_tick=on_tick
            )
            self.assertTrue(state["sent"])
            self.assertFalse(approved)
            self.assertFalse(ok)
            self.assertEqual(res, "REJECTED BY USER")
            self.assertFalse((pathlib.Path(tmp) / "rejected.txt").exists())
            frames = drain_frames(tr.tx)
            results = [f for t, f in frames if t == proto.RESULT]
            self.assertEqual(results[-1], {"req_id": 1, "ok": False, "text": "REJECTED BY USER"})

    def test_timeout_sends_failed_result(self):
        with tempfile.TemporaryDirectory() as tmp:
            tr, watch, session, bridge = self.make_bridge(tmp)
            approved, ok, res = bridge.request_action(
                bridge_mod.TOOL_WRITE_FILE, "WRITE never.txt", timeout=0.15
            )
            self.assertFalse(approved)
            self.assertFalse(ok)
            self.assertEqual(res, "APPROVAL TIMEOUT")
            self.assertFalse((pathlib.Path(tmp) / "never.txt").exists())
            frames = drain_frames(tr.tx)
            results = [f for t, f in frames if t == proto.RESULT]
            self.assertEqual(results[-1]["ok"], False)

    def test_unsafe_paths_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            tr, watch, session, bridge = self.make_bridge(tmp)
            on_tick, _ = self.tap_on_request(tr, watch, proto.DECISION_APPROVE)
            approved, ok, res = bridge.request_action(
                bridge_mod.TOOL_WRITE_FILE, "WRITE ../escape.txt", timeout=2.0, on_tick=on_tick
            )
            self.assertTrue(approved)
            self.assertFalse(ok)
            self.assertEqual(res, "UNSAFE PATH")
            self.assertFalse((pathlib.Path(tmp).parent / "escape.txt").exists())

    def test_shell_tool_disabled_by_default(self):
        with tempfile.TemporaryDirectory() as tmp:
            tr, watch, session, bridge = self.make_bridge(tmp)
            on_tick, _ = self.tap_on_request(tr, watch, proto.DECISION_APPROVE)
            approved, ok, res = bridge.request_action(
                bridge_mod.TOOL_SHELL, "EXEC echo hi", timeout=2.0, on_tick=on_tick
            )
            self.assertTrue(approved)
            self.assertFalse(ok)
            self.assertEqual(res, "SHELL TOOL DISABLED")


if __name__ == "__main__":
    unittest.main()
