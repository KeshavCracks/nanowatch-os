#![no_std]
#![no_main]

use cortex_m_rt::entry;
use cortex_m_semihosting::hprintln;
use panic_halt as _;

#[entry]
fn main() -> ! {
    hprintln!("[nanowatch] boot ok");
    hprintln!("[nanowatch] core: Cortex-M4F simulated");
    hprintln!("[nanowatch] phase: P0 hello-world");
    loop {
        cortex_m::asm::wfi();
    }
}
