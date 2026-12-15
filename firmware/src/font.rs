//! 240x240 1-bit canvas and built-in 5x7 font.

use core::fmt::Write;

use cortex_m_semihosting::hio;

pub const W: usize = 240;
pub const H: usize = 240;
pub const FB_BYTES: usize = W * H / 8;

pub fn glyph(c: char) -> [u8; 5] {
    let c = c.to_ascii_uppercase();
    match c {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7F, 0x40, 0x00],
        '2' => [0x42, 0x61, 0x51, 0x49, 0x46],
        '3' => [0x21, 0x41, 0x45, 0x4B, 0x31],
        '4' => [0x18, 0x14, 0x12, 0x7F, 0x10],
        '5' => [0x27, 0x45, 0x45, 0x45, 0x39],
        '6' => [0x3C, 0x4A, 0x49, 0x49, 0x30],
        '7' => [0x01, 0x71, 0x09, 0x05, 0x03],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x29, 0x1E],
        ':' => [0x00, 0x36, 0x36, 0x00, 0x00],
        'A' => [0x7E, 0x11, 0x11, 0x11, 0x7E],
        'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        'F' => [0x7F, 0x09, 0x09, 0x09, 0x01],
        'G' => [0x3E, 0x41, 0x49, 0x49, 0x7A],
        'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        'J' => [0x20, 0x40, 0x41, 0x3F, 0x01],
        'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        'L' => [0x7F, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7F, 0x02, 0x0C, 0x02, 0x7F],
        'N' => [0x7F, 0x04, 0x08, 0x10, 0x7F],
        'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        'P' => [0x7F, 0x09, 0x09, 0x09, 0x06],
        'Q' => [0x3E, 0x41, 0x51, 0x21, 0x5E],
        'R' => [0x7F, 0x09, 0x19, 0x29, 0x46],
        'S' => [0x46, 0x49, 0x49, 0x49, 0x31],
        'T' => [0x01, 0x01, 0x7F, 0x01, 0x01],
        'U' => [0x3F, 0x40, 0x40, 0x40, 0x3F],
        'V' => [0x1F, 0x20, 0x40, 0x20, 0x1F],
        'W' => [0x3F, 0x40, 0x38, 0x40, 0x3F],
        'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        'Y' => [0x07, 0x08, 0x70, 0x08, 0x07],
        'Z' => [0x61, 0x51, 0x49, 0x45, 0x43],
        '?' => [0x02, 0x01, 0x51, 0x09, 0x06],
        '#' => [0x14, 0x7F, 0x14, 0x7F, 0x14],
        '-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        '.' => [0x00, 0x60, 0x60, 0x00, 0x00],
        ',' => [0x00, 0x50, 0x30, 0x00, 0x00],
        '!' => [0x00, 0x00, 0x5F, 0x00, 0x00],
        '/' => [0x20, 0x10, 0x08, 0x04, 0x02],
        '+' => [0x08, 0x08, 0x3E, 0x08, 0x08],
        '=' => [0x14, 0x14, 0x14, 0x14, 0x14],
        '_' => [0x40, 0x40, 0x40, 0x40, 0x40],
        '(' => [0x00, 0x1C, 0x22, 0x41, 0x00],
        ')' => [0x00, 0x41, 0x22, 0x1C, 0x00],
        '>' => [0x41, 0x22, 0x14, 0x08, 0x00],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

/// Small stack buffer that implements `core::fmt::Write` for render strings.
pub struct TextBuf {
    buf: [u8; 48],
    len: usize,
}

impl TextBuf {
    pub fn new() -> Self {
        Self { buf: [0; 48], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl Write for TextBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if self.len >= self.buf.len() {
                return Err(core::fmt::Error);
            }
            self.buf[self.len] = b;
            self.len += 1;
        }
        Ok(())
    }
}

pub struct Canvas {
    pub buf: [u8; FB_BYTES],
}

impl Canvas {
    pub fn new() -> Self {
        Self { buf: [0; FB_BYTES] }
    }

    pub fn px(&mut self, x: i32, y: i32, on: bool) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
            return;
        }
        let idx = y as usize * W + x as usize;
        let byte = idx >> 3;
        let bit = 7 - (idx & 7);
        if on {
            self.buf[byte] |= 1 << bit;
        } else {
            self.buf[byte] &= !(1 << bit);
        }
    }

    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, on: bool) {
        let mut yy = y;
        while yy < y + h {
            let mut xx = x;
            while xx < x + w {
                self.px(xx, yy, on);
                xx += 1;
            }
            yy += 1;
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, on: bool) {
        let mut xx = x;
        while xx < x + w {
            self.px(xx, y, on);
            self.px(xx, y + h - 1, on);
            xx += 1;
        }
        let mut yy = y;
        while yy < y + h {
            self.px(x, yy, on);
            self.px(x + w - 1, yy, on);
            yy += 1;
        }
    }

    pub fn text(&mut self, x: i32, y: i32, s: &str, scale: i32, on: bool) {
        let mut cx = x;
        for ch in s.chars() {
            let g = glyph(ch);
            let mut col = 0;
            while col < 5 {
                let bits = g[col];
                let mut row = 0;
                while row < 7 {
                    if (bits >> row) & 1 == 1 {
                        self.fill(cx + col as i32 * scale, y + row as i32 * scale, scale, scale, on);
                    }
                    row += 1;
                }
                col += 1;
            }
            cx += 6 * scale;
        }
    }

    pub fn text_width(s: &str, scale: i32) -> i32 {
        s.chars().count() as i32 * 6 * scale - scale
    }

    pub fn text_center(&mut self, y: i32, s: &str, scale: i32, on: bool) {
        let x = (W as i32 - Self::text_width(s, scale)) / 2;
        self.text(x, y, s, scale, on);
    }

    /// Center text inside an arbitrary horizontal span `[x0, x0 + width)`.
    pub fn text_center_in(&mut self, x0: i32, width: i32, y: i32, s: &str, scale: i32, on: bool) {
        let x = x0 + (width - Self::text_width(s, scale)) / 2;
        self.text(x, y, s, scale, on);
    }

    /// Word-wrap `s` into lines of at most `max_chars`, drawing up to `max_lines` starting at `y`.
    pub fn wrapped(&mut self, x: i32, y: i32, s: &str, max_chars: usize, max_lines: usize, scale: i32, on: bool) {
        let bytes = s.as_bytes();
        let mut pos = 0usize;
        let mut line_no = 0usize;
        let mut line_buf = [0u8; 64];
        while pos < bytes.len() && line_no < max_lines {
            while pos < bytes.len() && bytes[pos] == b' ' {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let remaining = bytes.len() - pos;
            let mut take = if remaining > max_chars { max_chars } else { remaining };
            if remaining > max_chars {
                // try to break on a space inside the window
                let mut cut = take;
                while cut > 0 && bytes[pos + cut - 1] != b' ' {
                    cut -= 1;
                }
                if cut > 0 {
                    take = cut - 1;
                }
            }
            let n = take.min(line_buf.len());
            line_buf[..n].copy_from_slice(&bytes[pos..pos + n]);
            if let Ok(line) = core::str::from_utf8(&line_buf[..n]) {
                self.text(x, y + line_no as i32 * 10 * scale, line.trim_end(), scale, on);
            }
            line_no += 1;
            pos += take;
            while pos < bytes.len() && bytes[pos] == b' ' {
                pos += 1;
            }
        }
    }

    pub fn dump(&self) {
        let mut out = match hio::hstdout() {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = out.write_str("---FRAME---\n");
        let hex = b"0123456789abcdef";
        let mut line = [0u8; 65];
        let mut i = 0;
        while i < self.buf.len() {
            let n = if self.buf.len() - i < 32 { self.buf.len() - i } else { 32 };
            let mut o = 0;
            let mut j = 0;
            while j < n {
                let b = self.buf[i + j];
                line[o] = hex[(b >> 4) as usize];
                line[o + 1] = hex[(b & 0x0F) as usize];
                o += 2;
                j += 1;
            }
            line[o] = b'\n';
            if let Ok(s) = core::str::from_utf8(&line[..o + 1]) {
                let _ = out.write_str(s);
            }
            i += n;
        }
    }
}
