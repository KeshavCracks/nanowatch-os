//! NanoWatch link protocol (P3).
//!
//! Wire frame (little-endian integers):
//!
//! ```text
//! offset  size  field
//! 0       2     magic "NW" (0x4e, 0x57)
//! 2       1     version (1)
//! 3       1     message type
//! 4       4     sequence number (monotonic per sender, starts at 1)
//! 8       2     payload length (0..=MAX_PAYLOAD)
//! 10      n     payload (fixed binary layout per message type)
//! 10+n    16    HMAC-SHA256(key, frame[0..10+n]) truncated to 16 bytes
//! ```
//!
//! Payload layouts:
//!
//! ```text
//! HELLO         ver:u8 caps:u16 name:str
//! STATUS        battery:u8 hr:u8 state:u8 text:str
//! PROMPT        text:str
//! STREAM_DELTA  text:str
//! TOOL_REQUEST  req_id:u32 tool:u8 text:str
//! APPROVE       req_id:u32 decision:u8   (1 = approve, 2 = reject)
//! RESULT        req_id:u32 ok:u8 text:str
//! ACK           ack_seq:u32
//! ```
//!
//! `str` is `len:u8` followed by `len` UTF-8 bytes.

#![no_std]

#[cfg(test)]
extern crate alloc;

pub mod sha256;

use sha256::hmac_sha256;

pub const MAGIC: [u8; 2] = *b"NW";
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 10;
pub const TAG_LEN: usize = 16;
pub const MAX_PAYLOAD: usize = 96;
pub const MAX_FRAME: usize = HEADER_LEN + MAX_PAYLOAD + TAG_LEN;
pub const KEY_LEN: usize = 16;
pub type Key = [u8; KEY_LEN];

/// Message type tags on the wire.
pub mod kind {
    pub const HELLO: u8 = 1;
    pub const STATUS: u8 = 2;
    pub const PROMPT: u8 = 3;
    pub const STREAM_DELTA: u8 = 4;
    pub const TOOL_REQUEST: u8 = 5;
    pub const APPROVE: u8 = 6;
    pub const RESULT: u8 = 7;
    pub const ACK: u8 = 8;
}

pub mod decision {
    pub const APPROVE: u8 = 1;
    pub const REJECT: u8 = 2;
}

/// Capability bits advertised in HELLO.
pub mod caps {
    pub const DISPLAY_1BIT: u16 = 1 << 0;
    pub const APPROVAL_BUTTONS: u16 = 1 << 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtoError {
    BadMagic,
    BadVersion,
    TooShort,
    BadTag,
    BadPayload,
    BufferTooSmall,
    UnsupportedType,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message<'a> {
    Hello { ver: u8, caps: u16, name: &'a str },
    Status { battery: u8, hr: u8, state: u8, text: &'a str },
    Prompt { text: &'a str },
    StreamDelta { text: &'a str },
    ToolRequest { req_id: u32, tool: u8, text: &'a str },
    Approve { req_id: u32, decision: u8 },
    Result { req_id: u32, ok: bool, text: &'a str },
    Ack { ack_seq: u32 },
}

fn put_str<'a>(out: &'a mut [u8], pos: &mut usize, s: &str) -> Result<(), ProtoError> {
    let bytes = s.as_bytes();
    if bytes.len() > 255 || *pos + 1 + bytes.len() > out.len() {
        return Err(ProtoError::BadPayload);
    }
    out[*pos] = bytes.len() as u8;
    *pos += 1;
    out[*pos..*pos + bytes.len()].copy_from_slice(bytes);
    *pos += bytes.len();
    Ok(())
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn u8(&mut self) -> Result<u8, ProtoError> {
        if self.pos >= self.buf.len() {
            return Err(ProtoError::BadPayload);
        }
        let v = self.buf[self.pos];
        self.pos += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, ProtoError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, ProtoError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtoError> {
        if self.pos + n > self.buf.len() {
            return Err(ProtoError::BadPayload);
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn str(&mut self) -> Result<&'a str, ProtoError> {
        let n = self.u8()? as usize;
        let b = self.take(n)?;
        core::str::from_utf8(b).map_err(|_| ProtoError::BadPayload)
    }
    fn end(&self) -> Result<(), ProtoError> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(ProtoError::BadPayload)
        }
    }
}

impl<'a> Message<'a> {
    pub fn kind(&self) -> u8 {
        match self {
            Message::Hello { .. } => kind::HELLO,
            Message::Status { .. } => kind::STATUS,
            Message::Prompt { .. } => kind::PROMPT,
            Message::StreamDelta { .. } => kind::STREAM_DELTA,
            Message::ToolRequest { .. } => kind::TOOL_REQUEST,
            Message::Approve { .. } => kind::APPROVE,
            Message::Result { .. } => kind::RESULT,
            Message::Ack { .. } => kind::ACK,
        }
    }

    /// Encode the payload (without frame header/tag) into `out`.
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, ProtoError> {
        let mut pos = 0usize;
        match *self {
            Message::Hello { ver, caps, name } => {
                if out.len() < 4 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0] = ver;
                out[1..3].copy_from_slice(&caps.to_le_bytes());
                pos = 3;
                put_str(out, &mut pos, name)?;
            }
            Message::Status { battery, hr, state, text } => {
                if out.len() < 4 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0] = battery;
                out[1] = hr;
                out[2] = state;
                pos = 3;
                put_str(out, &mut pos, text)?;
            }
            Message::Prompt { text } | Message::StreamDelta { text } => {
                put_str(out, &mut pos, text)?;
            }
            Message::ToolRequest { req_id, tool, text } => {
                if out.len() < 5 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0..4].copy_from_slice(&req_id.to_le_bytes());
                out[4] = tool;
                pos = 5;
                put_str(out, &mut pos, text)?;
            }
            Message::Approve { req_id, decision } => {
                if out.len() < 5 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0..4].copy_from_slice(&req_id.to_le_bytes());
                out[4] = decision;
                pos = 5;
            }
            Message::Result { req_id, ok, text } => {
                if out.len() < 6 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0..4].copy_from_slice(&req_id.to_le_bytes());
                out[4] = ok as u8;
                pos = 5;
                put_str(out, &mut pos, text)?;
            }
            Message::Ack { ack_seq } => {
                if out.len() < 4 {
                    return Err(ProtoError::BufferTooSmall);
                }
                out[0..4].copy_from_slice(&ack_seq.to_le_bytes());
                pos = 4;
            }
        }
        if pos > MAX_PAYLOAD {
            return Err(ProtoError::BadPayload);
        }
        Ok(pos)
    }

    /// Decode a payload of the given message type.
    pub fn decode(msg_type: u8, payload: &'a [u8]) -> Result<Message<'a>, ProtoError> {
        if payload.len() > MAX_PAYLOAD {
            return Err(ProtoError::BadPayload);
        }
        let mut r = Reader::new(payload);
        let msg = match msg_type {
            kind::HELLO => {
                let ver = r.u8()?;
                let caps = r.u16()?;
                let name = r.str()?;
                Message::Hello { ver, caps, name }
            }
            kind::STATUS => {
                let battery = r.u8()?;
                let hr = r.u8()?;
                let state = r.u8()?;
                let text = r.str()?;
                Message::Status { battery, hr, state, text }
            }
            kind::PROMPT => Message::Prompt { text: r.str()? },
            kind::STREAM_DELTA => Message::StreamDelta { text: r.str()? },
            kind::TOOL_REQUEST => {
                let req_id = r.u32()?;
                let tool = r.u8()?;
                let text = r.str()?;
                Message::ToolRequest { req_id, tool, text }
            }
            kind::APPROVE => {
                let req_id = r.u32()?;
                let decision = r.u8()?;
                if decision != decision::APPROVE && decision != decision::REJECT {
                    return Err(ProtoError::BadPayload);
                }
                Message::Approve { req_id, decision }
            }
            kind::RESULT => {
                let req_id = r.u32()?;
                let ok = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(ProtoError::BadPayload),
                };
                let text = r.str()?;
                Message::Result { req_id, ok, text }
            }
            kind::ACK => Message::Ack { ack_seq: r.u32()? },
            _ => return Err(ProtoError::UnsupportedType),
        };
        r.end()?;
        Ok(msg)
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Encode a complete authenticated frame into `out`.
pub fn write_frame(key: &Key, seq: u32, msg: &Message, out: &mut [u8]) -> Result<usize, ProtoError> {
    let mut payload = [0u8; MAX_PAYLOAD];
    let plen = msg.encode(&mut payload)?;
    let total = HEADER_LEN + plen + TAG_LEN;
    if out.len() < total {
        return Err(ProtoError::BufferTooSmall);
    }
    out[0] = MAGIC[0];
    out[1] = MAGIC[1];
    out[2] = VERSION;
    out[3] = msg.kind();
    out[4..8].copy_from_slice(&seq.to_le_bytes());
    out[8..10].copy_from_slice(&(plen as u16).to_le_bytes());
    out[10..10 + plen].copy_from_slice(&payload[..plen]);
    let tag = hmac_sha256(key, &out[..HEADER_LEN + plen]);
    out[HEADER_LEN + plen..total].copy_from_slice(&tag[..TAG_LEN]);
    Ok(total)
}

/// Verify and decode a complete frame. Returns `(seq, message)`.
pub fn parse_frame<'a>(key: &Key, frame: &'a [u8]) -> Result<(u32, Message<'a>), ProtoError> {
    if frame.len() < HEADER_LEN + TAG_LEN {
        return Err(ProtoError::TooShort);
    }
    if frame[0] != MAGIC[0] || frame[1] != MAGIC[1] {
        return Err(ProtoError::BadMagic);
    }
    if frame[2] != VERSION {
        return Err(ProtoError::BadVersion);
    }
    let msg_type = frame[3];
    let seq = u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
    let plen = u16::from_le_bytes([frame[8], frame[9]]) as usize;
    if plen > MAX_PAYLOAD {
        return Err(ProtoError::BadPayload);
    }
    let total = HEADER_LEN + plen + TAG_LEN;
    if frame.len() < total {
        return Err(ProtoError::TooShort);
    }
    let tag = hmac_sha256(key, &frame[..HEADER_LEN + plen]);
    if !ct_eq(&tag[..TAG_LEN], &frame[HEADER_LEN + plen..total]) {
        return Err(ProtoError::BadTag);
    }
    let msg = Message::decode(msg_type, &frame[HEADER_LEN..HEADER_LEN + plen])?;
    Ok((seq, msg))
}

/// Length of the frame announced by a header, or an error if the header is not usable yet.
pub fn frame_len_from_header(header: &[u8]) -> Result<usize, ProtoError> {
    if header.len() < HEADER_LEN {
        return Err(ProtoError::TooShort);
    }
    if header[0] != MAGIC[0] || header[1] != MAGIC[1] {
        return Err(ProtoError::BadMagic);
    }
    if header[2] != VERSION {
        return Err(ProtoError::BadVersion);
    }
    let plen = u16::from_le_bytes([header[8], header[9]]) as usize;
    if plen > MAX_PAYLOAD {
        return Err(ProtoError::BadPayload);
    }
    Ok(HEADER_LEN + plen + TAG_LEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = *b"nanowatch-demo!!";

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut s = alloc::string::String::new();
        for b in bytes {
            let _ = write!(&mut s, "{:02x}", b);
        }
        s
    }

    #[test]
    fn roundtrip_all_messages() {
        let msgs = [
            Message::Hello { ver: 1, caps: 3, name: "nanowatch" },
            Message::Status { battery: 87, hr: 64, state: 1, text: "READY" },
            Message::Prompt { text: "fix the failing test" },
            Message::StreamDelta { text: "running cargo test..." },
            Message::ToolRequest { req_id: 1, tool: 1, text: "WRITE notes.txt" },
            Message::Approve { req_id: 1, decision: 1 },
            Message::Result { req_id: 1, ok: true, text: "WROTE 1 FILE" },
            Message::Ack { ack_seq: 42 },
        ];
        for (i, m) in msgs.iter().enumerate() {
            let mut buf = [0u8; MAX_FRAME];
            let n = write_frame(&KEY, (i + 1) as u32, m, &mut buf).unwrap();
            let (seq, decoded) = parse_frame(&KEY, &buf[..n]).unwrap();
            assert_eq!(seq, (i + 1) as u32);
            assert_eq!(&decoded, m);
            assert_eq!(frame_len_from_header(&buf[..HEADER_LEN]).unwrap(), n);
        }
    }

    #[test]
    fn rejects_tamper_wrong_key_and_truncation() {
        let m = Message::Approve { req_id: 7, decision: 1 };
        let mut buf = [0u8; MAX_FRAME];
        let n = write_frame(&KEY, 1, &m, &mut buf).unwrap();

        let mut tampered = buf;
        tampered[10] ^= 0x01;
        assert_eq!(parse_frame(&KEY, &tampered[..n]), Err(ProtoError::BadTag));

        let wrong: Key = *b"wrong-key-000000";
        assert_eq!(parse_frame(&wrong, &buf[..n]), Err(ProtoError::BadTag));

        assert_eq!(parse_frame(&KEY, &buf[..n - 1]), Err(ProtoError::TooShort));
        assert_eq!(parse_frame(&KEY, &buf[..5]), Err(ProtoError::TooShort));
    }

    #[test]
    fn rejects_malformed_payloads() {
        assert_eq!(Message::decode(kind::APPROVE, &[1, 0, 0, 0, 9]), Err(ProtoError::BadPayload));
        assert_eq!(Message::decode(kind::ACK, &[1, 2, 3]), Err(ProtoError::BadPayload));
        assert_eq!(Message::decode(99, &[]), Err(ProtoError::UnsupportedType));
        // string longer than remaining payload
        assert_eq!(Message::decode(kind::PROMPT, &[5, b'a', b'b']), Err(ProtoError::BadPayload));
        // non-UTF-8 string
        assert_eq!(Message::decode(kind::PROMPT, &[1, 0xff]), Err(ProtoError::BadPayload));
        // trailing garbage
        assert_eq!(Message::decode(kind::ACK, &[0, 0, 0, 0, 0]), Err(ProtoError::BadPayload));
    }

    #[test]
    fn rejects_oversized_fields() {
        let big = [b'a'; 120];
        let text = core::str::from_utf8(&big).unwrap();
        let m = Message::Prompt { text };
        let mut out = [0u8; MAX_PAYLOAD];
        assert_eq!(m.encode(&mut out), Err(ProtoError::BadPayload));

        let mut frame = [0u8; MAX_FRAME];
        assert_eq!(write_frame(&KEY, 1, &m, &mut frame), Err(ProtoError::BadPayload));
    }

    #[test]
    fn known_answer_vector() {
        // Shared with bridge/test_proto.py; keep the two implementations byte-compatible.
        let m = Message::ToolRequest { req_id: 1, tool: 1, text: "WRITE notes.txt" };
        let mut buf = [0u8; MAX_FRAME];
        let n = write_frame(&KEY, 1, &m, &mut buf).unwrap();
        let expected = "4e57010501000000150001000000010f5752495445206e6f7465732e747874";
        assert!(hex(&buf[..22]) == expected, "header/payload mismatch: {}", hex(&buf[..22]));
        assert_eq!(hex(&buf[..n]), include_str!("../test_vectors/tool_request.hex").trim());
    }
}
