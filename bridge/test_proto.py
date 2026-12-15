"""Unit tests for the Python NanoWatch protocol reference implementation."""
import pathlib
import unittest

import nanowatch_proto as proto

ROOT = pathlib.Path(__file__).resolve().parent.parent
VECTOR = ROOT / "firmware" / "proto" / "test_vectors" / "tool_request.hex"


class ProtocolTests(unittest.TestCase):
    def test_shared_vector_matches_rust(self):
        frame = proto.encode_message(
            proto.DEFAULT_KEY, 1, proto.TOOL_REQUEST, req_id=1, tool=1, text="WRITE notes.txt"
        )
        self.assertEqual(frame.hex(), VECTOR.read_text().strip())

    def test_roundtrip_all_messages(self):
        cases = [
            (proto.HELLO, {"ver": 1, "caps": 3, "name": "nanowatch"}),
            (proto.STATUS, {"battery": 87, "hr": 64, "state": 1, "text": "READY"}),
            (proto.PROMPT, {"text": "fix the failing test"}),
            (proto.STREAM_DELTA, {"text": "running cargo test"}),
            (proto.TOOL_REQUEST, {"req_id": 1, "tool": 1, "text": "WRITE notes.txt"}),
            (proto.APPROVE, {"req_id": 1, "decision": proto.DECISION_APPROVE}),
            (proto.RESULT, {"req_id": 1, "ok": True, "text": "WROTE 1 FILE"}),
            (proto.ACK, {"ack_seq": 42}),
        ]
        for i, (typ, fields) in enumerate(cases):
            frame = proto.encode_message(proto.DEFAULT_KEY, i + 1, typ, **fields)
            seq, msg = proto.parse_frame(proto.DEFAULT_KEY, frame)
            self.assertEqual(seq, i + 1)
            self.assertEqual(msg.type, typ)
            self.assertEqual(msg.decode(), fields)

    def test_rejects_tamper_wrong_key_short(self):
        frame = proto.encode_message(
            proto.DEFAULT_KEY, 1, proto.APPROVE, req_id=7, decision=1
        )
        tampered = bytearray(frame)
        tampered[10] ^= 1
        with self.assertRaises(proto.ProtocolError):
            proto.parse_frame(proto.DEFAULT_KEY, bytes(tampered))
        with self.assertRaises(proto.ProtocolError):
            proto.parse_frame(b"wrong-key-000000", frame)
        with self.assertRaises(proto.ProtocolError):
            proto.parse_frame(proto.DEFAULT_KEY, frame[:-1])
        with self.assertRaises(proto.ProtocolError):
            proto.parse_frame(proto.DEFAULT_KEY, frame[:5])

    def test_rejects_bad_payloads(self):
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(proto.APPROVE, b"\x01\x00\x00\x00\x09")
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(proto.ACK, b"\x01\x02\x03")
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(99, b"")
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(proto.PROMPT, b"\x05ab")
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(proto.PROMPT, b"\x01\xff")
        with self.assertRaises(proto.ProtocolError):
            proto.decode_payload(proto.ACK, b"\x00\x00\x00\x00\x00")
        with self.assertRaises(proto.ProtocolError):
            proto.encode_payload(proto.APPROVE, req_id=1, decision=3)
        with self.assertRaises(proto.ProtocolError):
            proto.encode_payload(proto.PROMPT, text="a" * 100)

    def test_frame_parser_reassembles_and_resyncs(self):
        f1 = proto.encode_message(proto.DEFAULT_KEY, 1, proto.ACK, ack_seq=1)
        f2 = proto.encode_message(proto.DEFAULT_KEY, 2, proto.ACK, ack_seq=2)
        parser = proto.FrameParser()
        self.assertEqual(parser.feed(b"garbage" + f1[:5]), [])
        got = parser.feed(f1[5:] + b"\x00N" + f2)
        self.assertEqual(len(got), 2)
        self.assertEqual(proto.parse_frame(proto.DEFAULT_KEY, got[1])[0], 2)

    def test_parser_handles_magic_split_across_chunks(self):
        f = proto.encode_message(proto.DEFAULT_KEY, 1, proto.ACK, ack_seq=9)
        parser = proto.FrameParser()
        self.assertEqual(parser.feed(b"xN"), [])
        got = parser.feed(f[1:])
        self.assertEqual(len(got), 1)
        self.assertEqual(proto.parse_frame(proto.DEFAULT_KEY, got[0])[1].decode(), {"ack_seq": 9})


if __name__ == "__main__":
    unittest.main()
