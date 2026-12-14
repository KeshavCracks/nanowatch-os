#![no_std]
#![no_main]

use core::sync::atomic::{AtomicU32, Ordering};

use cortex_m::asm;
use cortex_m::peripheral::syst::SystClkSource;
use cortex_m::peripheral::SYST;
use cortex_m_rt::{entry, exception};
use cortex_m_semihosting::hprintln;
use panic_halt as _;

const CYCLES_PER_MS: u32 = 64_000;
const MAX_DELTA_MS: u32 = 260;
const RUN_MS: u32 = 3_000;
const CHAN_CAP: usize = 8;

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
            1 => hprintln!("[agent] request: approve tool call #1"),
            3 => hprintln!("[agent] approved from wrist -> executing"),
            5 => hprintln!("[agent] done: 3 files changed"),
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

    hprintln!("[kernel] NanoWatch microkernel v0.1");
    hprintln!("[kernel] scheduler: 4 static tasks, tickless idle");
    hprintln!("[kernel] timer: SysTick @ 64 MHz, one-shot");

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

    hprintln!("[kernel] ===== P1 summary =====");
    hprintln!("[kernel] virtual time     : {} ms", now_ms());
    hprintln!("[kernel] task switches    : {}", SWITCHES.load(Ordering::SeqCst));
    hprintln!("[kernel] idle sleeps      : {}", IDLE_SLEEPS.load(Ordering::SeqCst));
    hprintln!("[kernel] timer wakeups    : {}", WAKEUPS.load(Ordering::SeqCst));
    hprintln!("[kernel] ipc messages     : {}", chan.sent);
    hprintln!("[kernel] tasks            : 4 static");
    hprintln!("[kernel] =====================");

    loop {
        asm::wfi();
    }
}
