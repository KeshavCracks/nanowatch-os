#![no_std]
#![no_main]

mod font;
mod ui;
mod uart;

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::peripheral::syst::SystClkSource;
use cortex_m::peripheral::SYST;
use cortex_m_rt::{entry, exception};
use cortex_m_semihosting::hprintln;
use nanowatch_proto::{self as proto, Message};
use panic_halt as _;

use ui::Screen;

const CYCLES_PER_MS: u32 = 64_000;
const MAX_DELTA_MS: u32 = 260;
const CHAN_CAP: usize = 8;

/// Demo pre-shared key. A production build would provision this in a secure element.
const LINK_KEY: proto::Key = *b"nanowatch-demo!!";

const REQ_TEXT_MAX: usize = 48;
const STATUS_TEXT_MAX: usize = 40;
const HR_SAMPLE_PERIOD_MS: u32 = 500;
const LINK_POLL_MS: u32 = 20;
const HELLO_RETRY_MS: u32 = 500;
const STATUS_PERIOD_MS: u32 = 1_000;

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
    Link,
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

fn copy_text(dst: &mut [u8], len: &mut usize, s: &str) {
    *len = 0;
    for ch in s.chars() {
        let cl = ch.len_utf8();
        if *len + cl > dst.len() {
            break;
        }
        let mut tmp = [0u8; 4];
        let enc = ch.encode_utf8(&mut tmp).as_bytes();
        dst[*len..*len + cl].copy_from_slice(enc);
        *len += cl;
    }
}

struct App {
    uart: uart::Uart,
    tx_seq: u32,
    rx_seq_last: u32,
    frame: [u8; proto::MAX_FRAME],
    frame_len: usize,
    connected: bool,
    screen: Screen,
    hr: u8,
    battery: u8,
    req_id: u32,
    pending_req: bool,
    text: [u8; REQ_TEXT_MAX],
    text_len: usize,
    status_text: [u8; STATUS_TEXT_MAX],
    status_len: usize,
    buttons_prev: u8,
    next_hello_ms: u32,
    next_status_ms: u32,
    frames: u32,
}

impl App {
    fn new() -> Self {
        let uart = uart::Uart::init();
        // P0.11 / P0.12 as plain inputs (SW1 = approve, SW2 = reject).
        unsafe {
            write_volatile(0x5000_072C as *mut u32, 0); // PIN_CNF[11]
            write_volatile(0x5000_0730 as *mut u32, 0); // PIN_CNF[12]
        }
        Self {
            uart,
            tx_seq: 0,
            rx_seq_last: 0,
            frame: [0; proto::MAX_FRAME],
            frame_len: 0,
            connected: false,
            screen: Screen::Boot,
            hr: 63,
            battery: 87,
            req_id: 0,
            pending_req: false,
            text: [0; REQ_TEXT_MAX],
            text_len: 0,
            status_text: [0; STATUS_TEXT_MAX],
            status_len: 0,
            buttons_prev: 0,
            next_hello_ms: 20,
            next_status_ms: 0,
            frames: 0,
        }
    }

    fn text_str(&self) -> &str {
        core::str::from_utf8(&self.text[..self.text_len]).unwrap_or("")
    }

    fn status_text_str(&self) -> &str {
        core::str::from_utf8(&self.status_text[..self.status_len]).unwrap_or("")
    }

    fn state_code(&self) -> u8 {
        match self.screen {
            Screen::Boot => 0,
            Screen::Idle => 0,
            Screen::Pending => 1,
            Screen::Approved => 2,
            Screen::Rejected => 3,
            Screen::Done => 4,
            Screen::Failed => 5,
        }
    }

    fn render(&mut self, now: u32) {
        self.frames += 1;
        let body = match self.screen {
            Screen::Boot => "",
            Screen::Idle => self.status_text_str(),
            _ => self.text_str(),
        };
        ui::render(self.screen, now, self.hr, body);
    }

    fn send(&mut self, msg: &Message) {
        self.tx_seq = self.tx_seq.wrapping_add(1);
        if self.tx_seq == 0 {
            self.tx_seq = 1;
        }
        let mut frame = [0u8; proto::MAX_FRAME];
        match proto::write_frame(&LINK_KEY, self.tx_seq, msg, &mut frame) {
            Ok(n) => {
                self.uart.write(&frame[..n]);
                hprintln!("[link] tx {} seq={} bytes={}", msg.kind(), self.tx_seq, n);
            }
            Err(_) => hprintln!("[link] tx encode error"),
        }
    }

    fn send_status(&mut self) {
        let state = self.state_code();
        let text = match self.screen {
            Screen::Pending => "APPROVAL NEEDED",
            Screen::Approved => "EXECUTING",
            Screen::Rejected => "REJECTED",
            Screen::Done => "COMPLETED",
            Screen::Failed => "FAILED",
            _ => "READY",
        };
        let msg = Message::Status {
            battery: self.battery,
            hr: self.hr,
            state,
            text,
        };
        self.send(&msg);
    }

    // ----- receive path -------------------------------------------------

    fn poll_link(&mut self, now: u32) {
        while let Some(b) = self.uart.read_byte() {
            self.feed_byte(b, now);
        }
    }

    fn feed_byte(&mut self, b: u8, now: u32) {
        if self.frame_len == 0 {
            if b == proto::MAGIC[0] {
                self.frame[0] = b;
                self.frame_len = 1;
            }
            return;
        }
        if self.frame_len == 1 {
            if b == proto::MAGIC[1] {
                self.frame[1] = b;
                self.frame_len = 2;
            } else if b != proto::MAGIC[0] {
                self.frame_len = 0;
            }
            return;
        }
        if self.frame_len >= proto::MAX_FRAME {
            self.frame_len = 0;
            return;
        }
        self.frame[self.frame_len] = b;
        self.frame_len += 1;
        if self.frame_len < proto::HEADER_LEN {
            return;
        }
        match proto::frame_len_from_header(&self.frame[..proto::HEADER_LEN]) {
            Ok(total) => {
                if self.frame_len == total {
                    let len = self.frame_len;
                    self.frame_len = 0;
                    let mut copy = [0u8; proto::MAX_FRAME];
                    copy[..len].copy_from_slice(&self.frame[..len]);
                    self.handle_frame(&copy[..len], now);
                } else if self.frame_len > total {
                    self.frame_len = 0;
                }
            }
            Err(_) => {
                hprintln!("[link] bad header, resync");
                self.frame_len = 0;
                if b == proto::MAGIC[0] {
                    self.frame[0] = b;
                    self.frame_len = 1;
                }
            }
        }
    }

    fn handle_frame(&mut self, frame: &[u8], now: u32) {
        let (seq, msg) = match proto::parse_frame(&LINK_KEY, frame) {
            Ok(v) => v,
            Err(_) => {
                hprintln!("[link] rx rejected: bad hmac or payload");
                return;
            }
        };
        let expected = if self.rx_seq_last == 0 {
            seq.max(1)
        } else {
            self.rx_seq_last.wrapping_add(1)
        };
        if seq == 0 || seq != expected {
            hprintln!(
                "[link] rx rejected: seq={} expected={} (replay/out-of-order)",
                seq,
                expected
            );
            return;
        }
        self.rx_seq_last = seq;

        match msg {
            Message::Hello { ver, caps, name } => {
                if ver != proto::VERSION {
                    hprintln!("[link] hello rejected: version {}", ver);
                    return;
                }
                hprintln!("[link] rx hello name={} caps=0x{:04x} seq={}", name, caps, seq);
                if !self.connected {
                    self.connected = true;
                    self.screen = Screen::Idle;
                    copy_text(&mut self.status_text, &mut self.status_len, "LINKED, AGENT READY");
                    hprintln!("[link] secure channel established: hmac-sha256-128, strict seq");
                    self.send_status();
                    self.render(now);
                }
            }
            Message::Status { battery, hr, state, text } => {
                self.battery = battery;
                self.hr = hr;
                hprintln!("[link] rx status battery={} hr={} state={} '{}'", battery, hr, state, text);
            }
            Message::Prompt { text } => {
                hprintln!("[link] rx prompt '{}'", text);
                copy_text(&mut self.status_text, &mut self.status_len, text);
                if self.screen == Screen::Idle {
                    self.render(now);
                }
            }
            Message::StreamDelta { text } => {
                hprintln!("[link] rx delta '{}'", text);
            }
            Message::ToolRequest { req_id, tool, text } => {
                self.req_id = req_id;
                self.pending_req = true;
                copy_text(&mut self.text, &mut self.text_len, text);
                self.screen = Screen::Pending;
                hprintln!("[link] rx tool_request #{} tool={} '{}'", req_id, tool, text);
                self.render(now);
            }
            Message::Result { req_id, ok, text } => {
                hprintln!("[link] rx result #{} ok={} '{}'", req_id, ok, text);
                if req_id != self.req_id {
                    hprintln!("[link] result for unknown request ignored");
                    return;
                }
                if self.screen == Screen::Rejected {
                    return;
                }
                copy_text(&mut self.text, &mut self.text_len, text);
                self.screen = if ok { Screen::Done } else { Screen::Failed };
                self.pending_req = false;
                self.render(now);
            }
            Message::Approve { req_id, decision } => {
                hprintln!("[link] rx approve #{} decision={} (ignored on watch)", req_id, decision);
            }
            Message::Ack { ack_seq } => {
                hprintln!("[link] rx ack {}", ack_seq);
            }
        }
    }

    // ----- wrist input --------------------------------------------------

    fn decide(&mut self, decision: u8, now: u32) {
        self.pending_req = false;
        let req_id = self.req_id;
        let msg = Message::Approve { req_id, decision };
        self.send(&msg);
        if decision == proto::decision::APPROVE {
            self.screen = Screen::Approved;
            hprintln!("[input] wrist tap: APPROVE req #{} -> tx", req_id);
        } else {
            self.screen = Screen::Rejected;
            hprintln!("[input] wrist tap: REJECT req #{} -> tx", req_id);
        }
        self.render(now);
    }

    fn poll_buttons(&mut self, now: u32) {
        let in_reg = unsafe { read_volatile(0x5000_0510 as *const u32) }; // GPIO0 IN
        let pressed = (((in_reg >> 11) & 1) | (((in_reg >> 12) & 1) << 1)) as u8;
        let edges = pressed & !self.buttons_prev;
        self.buttons_prev = pressed;
        if edges == 0 {
            return;
        }
        if self.screen == Screen::Pending && self.pending_req {
            if edges & 0x1 != 0 {
                self.decide(proto::decision::APPROVE, now);
            } else if edges & 0x2 != 0 {
                self.decide(proto::decision::REJECT, now);
            }
        } else {
            hprintln!("[input] button edges={} ignored in {}", edges, self.screen.label());
        }
    }

    fn tick_link(&mut self, now: u32) {
        self.poll_link(now);
        self.poll_buttons(now);
        if !self.connected && now >= self.next_hello_ms {
            let hello = Message::Hello {
                ver: proto::VERSION,
                caps: proto::caps::DISPLAY_1BIT | proto::caps::APPROVAL_BUTTONS,
                name: "nanowatch",
            };
            self.send(&hello);
            self.next_hello_ms = now + HELLO_RETRY_MS;
        }
    }
}

fn run_task(task: &mut Task, now: u32, chan: &mut Channel, app: &mut App) {
    match task.kind {
        Kind::Heartbeat => hprintln!("[heartbeat] tick {} ms", now),
        Kind::Sensor => {
            let hr = 62 + (now / HR_SAMPLE_PERIOD_MS) % 18;
            if chan.send(Msg { value: hr as u8 }) {
                hprintln!("[sensor] hr={} -> ipc", hr);
            } else {
                hprintln!("[sensor] ipc full");
            }
        }
        Kind::Ui => match chan.recv() {
            Some(m) => {
                app.hr = m.value;
                hprintln!("[ui] rx hr={}", m.value);
            }
            None => hprintln!("[ui] idle"),
        },
        Kind::Agent => {
            if app.connected && now >= app.next_status_ms {
                app.send_status();
                app.next_status_ms = now + STATUS_PERIOD_MS;
            }
        }
        Kind::Link => app.tick_link(now),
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

    let mut app = App::new();

    hprintln!("[kernel] NanoWatch microkernel v0.4");
    hprintln!("[kernel] display: 240x240 1-bit, firmware renderer");
    hprintln!("[kernel] scheduler: 5 static tasks, tickless idle");
    hprintln!("[kernel] link: uarte0 115200, hmac-sha256-128, strict seq");
    app.render(0);

    let mut tasks = [
        Task::new("heartbeat", Kind::Heartbeat, 250, 250),
        Task::new("sensor", Kind::Sensor, HR_SAMPLE_PERIOD_MS, HR_SAMPLE_PERIOD_MS),
        Task::new("ui", Kind::Ui, HR_SAMPLE_PERIOD_MS, HR_SAMPLE_PERIOD_MS),
        Task::new("agent", Kind::Agent, 500, 500),
        Task::new("link", Kind::Link, LINK_POLL_MS, LINK_POLL_MS),
    ];
    let mut chan = Channel::new();

    loop {
        let now = now_ms();
        for t in tasks.iter_mut() {
            if now >= t.next_ms {
                t.next_ms += t.period_ms;
                t.runs += 1;
                SWITCHES.fetch_add(1, Ordering::SeqCst);
                run_task(t, now, &mut chan, &mut app);
            }
        }
        let next = tasks.iter().map(|t| t.next_ms).min().unwrap_or(now + LINK_POLL_MS);
        let delta = next.saturating_sub(now_ms()).max(1);
        IDLE_SLEEPS.fetch_add(1, Ordering::SeqCst);
        arm_next(&mut syst, delta);
        asm::wfi();
    }
}
