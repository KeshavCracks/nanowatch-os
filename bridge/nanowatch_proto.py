"""NanoWatch link protocol — Python reference implementation (P3).

Mirrors firmware/proto (Rust, no_std). Keep both implementations byte-compatible;
firmware/proto/test_vectors/tool_request.hex and bridge/test_proto.py enforce it.
"""
from __future__ import annotations

import hashlib
import hmac
import struct
from dataclasses import dataclass

MAGIC = b"NW"
VERSION = 1
HEADER_LEN = 10
TAG_LEN = 16
MAX_PAYLOAD = 96
MAX_FRAME = HEADER_LEN + MAX_PAYLOAD + TAG_LEN
KEY_LEN = 16

HELLO = 1
STATUS = 2
PROMPT = 3
STREAM_DELTA = 4
TOOL_REQUEST = 5
APPROVE = 6
RESULT = 7
ACK = 8

TYPE_NAMES = {
    HELLO: "HELLO",
    STATUS: "STATUS",
    PROMPT: "PROMPT",
    STREAM_DELTA: "STREAM_DELTA",
    TOOL_REQUEST: "TOOL_REQUEST",
    APPROVE: "APPROVE",
    RESULT: "RESULT",
    ACK: "ACK",
}

DECISION_APPROVE = 1
DECISION_REJECT = 2

CAP_DISPLAY_1BIT = 1 << 0
CAP_APPROVAL_BUTTONS = 1 << 1

DEFAULT_KEY = b"nanowatch-demo!!"


class ProtocolError(Exception):
    """Any framing, authentication, replay or payload error."""


@dataclass(frozen=True)
class Message:
    type: int
    payload: bytes

    @property
    def name(self) -> str:
        return TYPE_NAMES.get(self.type, f"UNKNOWN({self.type})")

    def decode(self):
        return decode_payload(self.type, self.payload)


def _put_str(s: str) -> bytes:
    b = s.encode("utf-8")
    if len(b) > 255:
        raise ProtocolError("string too long")
    return bytes([len(b)]) + b


def _get_str(buf: bytes, pos: int):
    if pos >= len(buf):
        raise ProtocolError("truncated string length")
    n = buf[pos]
    pos += 1
    if pos + n > len(buf):
        raise ProtocolError("truncated string")
    try:
        s = buf[pos : pos + n].decode("utf-8")
    except UnicodeDecodeError as e:
        raise ProtocolError("string is not UTF-8") from e
    return s, pos + n


def encode_payload(msg_type: int, **fields) -> bytes:
    if msg_type == HELLO:
        p = struct.pack("<BH", fields["ver"], fields["caps"]) + _put_str(fields["name"])
    elif msg_type == STATUS:
        p = (
            struct.pack("<BBB", fields["battery"], fields["hr"], fields["state"])
            + _put_str(fields.get("text", ""))
        )
    elif msg_type in (PROMPT, STREAM_DELTA):
        p = _put_str(fields["text"])
    elif msg_type == TOOL_REQUEST:
        p = struct.pack("<IB", fields["req_id"], fields["tool"]) + _put_str(fields["text"])
    elif msg_type == APPROVE:
        decision = fields["decision"]
        if decision not in (DECISION_APPROVE, DECISION_REJECT):
            raise ProtocolError("decision must be APPROVE or REJECT")
        p = struct.pack("<IB", fields["req_id"], decision)
    elif msg_type == RESULT:
        p = struct.pack("<IB", fields["req_id"], 1 if fields["ok"] else 0) + _put_str(
            fields["text"]
        )
    elif msg_type == ACK:
        p = struct.pack("<I", fields["ack_seq"])
    else:
        raise ProtocolError(f"unsupported message type {msg_type}")
    if len(p) > MAX_PAYLOAD:
        raise ProtocolError(f"payload too large: {len(p)} > {MAX_PAYLOAD}")
    return p


def decode_payload(msg_type: int, payload: bytes) -> dict:
    if len(payload) > MAX_PAYLOAD:
        raise ProtocolError("payload too large")
    pos = 0

    def need(n):
        nonlocal pos
        if pos + n > len(payload):
            raise ProtocolError("truncated payload")
        chunk = payload[pos : pos + n]
        pos += n
        return chunk

    if msg_type == HELLO:
        ver, caps = struct.unpack("<BH", need(3))
        name, pos = _get_str(payload, pos)
        out = {"ver": ver, "caps": caps, "name": name}
    elif msg_type == STATUS:
        battery, hr, state = struct.unpack("<BBB", need(3))
        text, pos = _get_str(payload, pos)
        out = {"battery": battery, "hr": hr, "state": state, "text": text}
    elif msg_type in (PROMPT, STREAM_DELTA):
        text, pos = _get_str(payload, pos)
        out = {"text": text}
    elif msg_type == TOOL_REQUEST:
        req_id, tool = struct.unpack("<IB", need(5))
        text, pos = _get_str(payload, pos)
        out = {"req_id": req_id, "tool": tool, "text": text}
    elif msg_type == APPROVE:
        req_id, decision = struct.unpack("<IB", need(5))
        if decision not in (DECISION_APPROVE, DECISION_REJECT):
            raise ProtocolError("bad decision value")
        out = {"req_id": req_id, "decision": decision}
    elif msg_type == RESULT:
        req_id, ok = struct.unpack("<IB", need(5))
        if ok not in (0, 1):
            raise ProtocolError("bad ok value")
        text, pos = _get_str(payload, pos)
        out = {"req_id": req_id, "ok": bool(ok), "text": text}
    elif msg_type == ACK:
        (ack_seq,) = struct.unpack("<I", need(4))
        out = {"ack_seq": ack_seq}
    else:
        raise ProtocolError(f"unsupported message type {msg_type}")
    if pos != len(payload):
        raise ProtocolError("trailing bytes in payload")
    return out


def _tag(key: bytes, data: bytes) -> bytes:
    return hmac.new(key, data, hashlib.sha256).digest()[:TAG_LEN]


def encode_frame(key: bytes, seq: int, msg_type: int, payload: bytes) -> bytes:
    if len(payload) > MAX_PAYLOAD:
        raise ProtocolError("payload too large")
    header = MAGIC + bytes([VERSION, msg_type]) + struct.pack("<IH", seq, len(payload))
    body = header + payload
    return body + _tag(key, body)


def encode_message(key: bytes, seq: int, msg_type: int, **fields) -> bytes:
    return encode_frame(key, seq, msg_type, encode_payload(msg_type, **fields))


def parse_frame(key: bytes, frame: bytes):
    if len(frame) < HEADER_LEN + TAG_LEN:
        raise ProtocolError("frame too short")
    if frame[:2] != MAGIC:
        raise ProtocolError("bad magic")
    if frame[2] != VERSION:
        raise ProtocolError("bad version")
    msg_type = frame[3]
    seq, plen = struct.unpack("<IH", frame[4:HEADER_LEN])
    if plen > MAX_PAYLOAD:
        raise ProtocolError("payload too large")
    total = HEADER_LEN + plen + TAG_LEN
    if len(frame) < total:
        raise ProtocolError("frame too short")
    body = frame[: HEADER_LEN + plen]
    if not hmac.compare_digest(_tag(key, body), frame[HEADER_LEN + plen : total]):
        raise ProtocolError("bad HMAC tag")
    payload = frame[HEADER_LEN : HEADER_LEN + plen]
    decode_payload(msg_type, payload)  # validate
    return seq, Message(msg_type, payload)


class FrameParser:
    """Incremental frame reassembler with resync on garbage."""

    def __init__(self):
        self.buf = bytearray()

    def feed(self, data: bytes):
        self.buf.extend(data)
        out = []
        while True:
            start = self.buf.find(MAGIC)
            if start < 0:
                # keep a trailing 'N' in case 'W' arrives next
                if self.buf.endswith(b"N"):
                    self.buf[:] = b"N"
                else:
                    self.buf.clear()
                break
            if start > 0:
                del self.buf[:start]
            if len(self.buf) < HEADER_LEN:
                break
            if self.buf[2] != VERSION:
                del self.buf[:1]
                continue
            plen = struct.unpack("<H", self.buf[8:10])[0]
            if plen > MAX_PAYLOAD:
                del self.buf[:1]
                continue
            total = HEADER_LEN + plen + TAG_LEN
            if len(self.buf) < total:
                break
            out.append(bytes(self.buf[:total]))
            del self.buf[:total]
        return out
