#![no_std]
#![no_main]

use core::fmt::Write;
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::peripheral::syst::SystClkSource;
use cortex_m::peripheral::SYST;
use cortex_m_rt::{entry, exception};
use cortex_m_semihosting::{hio, hprintln};
use panic_halt as _;

const CYCLES_PER_MS: u32 = 64_000;
const MAX_DELTA_MS: u32 = 260;
const RUN_MS: u32 = 3_000;
const CHAN_CAP: usize = 8;
const W: usize = 240;
const H: usize = 240;
const FB_BYTES: usize = W * H / 8;

static NOW_MS: AtomicU32 = AtomicU32::new(0);
static ARMED_MS: AtomicU32 = AtomicU32::new(0);
static SWITCHES: AtomicU32 = AtomicU32::new(0);
static IDLE_SLEEPS: AtomicU32 = AtomicU32::new(0);
static WAKEUPS: AtomicU32 = AtomicU32::new(0);

#[exception]
fn SysTick() {
    let mut syst = unsafe { cortex_m::Peripherals::steal().SYST };
    syst.disable_counter();
    syst.clear_current();
    let delta = ARMED_MS.swap(0, Ordering::SeqCst);
    NOW_MS.fetch_add(delta, Ordering::SeqCst);
    WAKEUPS.fetch_add(1, Ordering::SeqCst);
}

fn arm_next(syst: &mut SYST, delta_ms: u32) {
    let delta = delta_ms.clamp(1, MAX_DELTA_MS);
    ARMED_MS.store(delta, Ordering::SeqCst);
    syst.set_reload(delta * CYCLES_PER_MS - 1);
    syst.clear_current();
    syst.enable_counter();
    syst.enable_interrupt();
}

fn now_ms() -> u32 {
    NOW_MS.load(Ordering::SeqCst)
}

#[derive(Clone, Copy)]
struct Msg {
    value: u8,
}

struct Channel {
    buf: [Option<Msg>; CHAN_CAP],
    head: usize,
    tail: usize,
    sent: u32,
}

impl Channel {
    const fn new() -> Self {
        Self { buf: [None; CHAN_CAP], head: 0, tail: 0, sent: 0 }
    }
    fn send(&mut self, m: Msg) -> bool {
        if (self.head + 1) % CHAN_CAP == self.tail {
            return false;
        }
        self.buf[self.head] = Some(m);
        self.head = (self.head + 1) % CHAN_CAP;
        self.sent += 1;
        true
    }
    fn recv(&mut self) -> Option<Msg> {
        if self.head == self.tail {
            return None;
        }
        let m = self.buf[self.tail].take();
        self.tail = (self.tail + 1) % CHAN_CAP;
        m
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Heartbeat,
    Sensor,
    Ui,
    Agent,
}

struct Task {
    name: &'static str,
    kind: Kind,
    period_ms: u32,
    next_ms: u32,
    runs: u32,
}

impl Task {
    const fn new(name: &'static str, kind: Kind, period_ms: u32, first_ms: u32) -> Self {
        Self { name, kind, period_ms, next_ms: first_ms, runs: 0 }
    }
}

fn glyph(c: char) -> [u8; 5] {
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
        '!' => [0x00, 0x00, 0x5F, 0x00, 0x00],
        '/' => [0x20, 0x10, 0x08, 0x04, 0x02],
        '+' => [0x08, 0x08, 0x3E, 0x08, 0x08],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

struct Canvas {
    buf: [u8; FB_BYTES],
}

impl Canvas {
    fn new() -> Self {
        Self { buf: [0; FB_BYTES] }
    }
    fn px(&mut self, x: i32, y: i32, on: bool) {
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
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, on: bool) {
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
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, on: bool) {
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
    fn text(&mut self, x: i32, y: i32, s: &str, scale: i32, on: bool) {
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
    fn text_width(s: &str, scale: i32) -> i32 {
        s.chars().count() as i32 * 6 * scale - scale
    }
    fn text_center(&mut self, y: i32, s: &str, scale: i32, on: bool) {
        let x = (W as i32 - Self::text_width(s, scale)) / 2;
        self.text(x, y, s, scale, on);
    }
    fn dump(&self) {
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

fn render_and_dump(state: u8, time: &str, hr: &str) {
    let mut c = Canvas::new();
    c.text(70, 36, "P1", 1, true);
    c.text(142, 36, hr, 1, true);
    c.text_center(56, time, 4, true);
    c.text_center(92, "MON 14 DEC", 2, true);
    c.rect(50, 132, 140, 60, true);
    c.text(62, 138, "AGENT", 2, true);
    c.fill(176, 142, 5, 5, true);
    match state {
        0 => {
            c.text(58, 156, "APPROVE?", 2, true);
            c.text(58, 176, "TOOL CALL 1", 1, true);
            c.rect(140, 172, 42, 16, true);
            c.text(152, 176, "OK", 1, true);
        }
        1 => {
            c.text(58, 156, "APPROVED", 2, true);
            c.text(58, 176, "RUNNING...", 1, true);
        }
        _ => {
            c.text(58, 156, "DONE", 2, true);
            c.text(58, 176, "3 FILES CHANGED", 1, true);
        }
    }
    c.dump();
}

fn run_task(task: &mut Task, now: u32, chan: &mut Channel) {
    match task.kind {
        Kind::Heartbeat => hprintln!("[heartbeat] tick {} ms", now),
        Kind::Sensor => {
            let hr = 62 + (now / 500) % 18;
            if chan.send(Msg { value: hr as u8 }) {
                hprintln!("[sensor] hr={} -> ipc", hr);
            } else {
                hprintln!("[sensor] ipc full");
            }
        }
        Kind::Ui => match chan.recv() {
            Some(m) => hprintln!("[ui] rx hr={}", m.value),
            None => hprintln!("[ui] idle"),
        },
        Kind::Agent => match task.runs {
            1 => {
                hprintln!("[agent] request: approve tool call #1");
                render_and_dump(0, "10:09", "HR 63");
            }
            3 => {
                hprintln!("[agent] approved from wrist -> executing");
                render_and_dump(1, "10:09", "HR 64");
            }
            5 => {
                hprintln!("[agent] done: 3 files changed");
                render_and_dump(2, "10:10", "HR 65");
            }
            _ => {}
        },
    }
    let _ = task.name;
}

#[entry]
fn main() -> ! {
    let cp = cortex_m::Peripherals::take().unwrap();
    let mut syst = cp.SYST;
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(CYCLES_PER_MS - 1);
    syst.clear_current();

    hprintln!("[kernel] NanoWatch microkernel v0.2");
    hprintln!("[kernel] display: 240x240 1-bit, firmware renderer");
    hprintln!("[kernel] scheduler: 4 static tasks, tickless idle");

    let mut tasks = [
        Task::new("heartbeat", Kind::Heartbeat, 250, 250),
        Task::new("sensor", Kind::Sensor, 500, 500),
        Task::new("ui", Kind::Ui, 500, 500),
        Task::new("agent", Kind::Agent, 500, 500),
    ];
    let mut chan = Channel::new();

    while now_ms() < RUN_MS {
        let now = now_ms();
        for t in tasks.iter_mut() {
            if now >= t.next_ms {
                t.next_ms += t.period_ms;
                t.runs += 1;
                SWITCHES.fetch_add(1, Ordering::SeqCst);
                run_task(t, now, &mut chan);
            }
        }
        if now_ms() >= RUN_MS {
            break;
        }
        let next = tasks.iter().map(|t| t.next_ms).min().unwrap_or(RUN_MS);
        let delta = next.saturating_sub(now_ms()).max(1);
        IDLE_SLEEPS.fetch_add(1, Ordering::SeqCst);
        arm_next(&mut syst, delta);
        asm::wfi();
    }

    hprintln!("[kernel] ===== P2 summary =====");
    hprintln!("[kernel] virtual time     : {} ms", now_ms());
    hprintln!("[kernel] task switches    : {}", SWITCHES.load(Ordering::SeqCst));
    hprintln!("[kernel] idle sleeps      : {}", IDLE_SLEEPS.load(Ordering::SeqCst));
    hprintln!("[kernel] timer wakeups    : {}", WAKEUPS.load(Ordering::SeqCst));
    hprintln!("[kernel] ipc messages     : {}", chan.sent);
    hprintln!("[kernel] frames rendered  : 3");
    hprintln!("[kernel] =====================");

    loop {
        asm::wfi();
    }
}
