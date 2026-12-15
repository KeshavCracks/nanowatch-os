//! Minimal nRF52840 UARTE0 driver (EasyDMA TX + continuous RX ring) for the agent link.
//!
//! Emulated by Renode's UART.NRF52840_UART with easyDMA: true (the default in its
//! nrf52840.repl). On real silicon this is the normal UARTE0 at 0x40002000, 115200 8N1.

use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};

const UARTE0: usize = 0x4000_2000;

const TASKS_STARTRX: usize = 0x000;
const TASKS_STOPRX: usize = 0x004;
const TASKS_STARTTX: usize = 0x008;

const EVENTS_ENDTX: usize = 0x120;

const ENABLE: usize = 0x500;
const PSEL_TXD: usize = 0x50C;
const PSEL_RXD: usize = 0x514;
const BAUDRATE: usize = 0x524;
const RXD_PTR: usize = 0x534;
const RXD_MAXCNT: usize = 0x538;
const RXD_AMOUNT: usize = 0x53C;
const TXD_PTR: usize = 0x544;
const TXD_MAXCNT: usize = 0x548;
const CONFIG: usize = 0x56C;

const RX_CAP: usize = 512;
const TX_CAP: usize = 160;

static mut RX_BUF: [u8; RX_CAP] = [0; RX_CAP];
static mut TX_BUF: [u8; TX_CAP] = [0; TX_CAP];

pub struct Uart {
    rx_read: usize,
}

unsafe fn w(off: usize, v: u32) {
    write_volatile((UARTE0 + off) as *mut u32, v);
}

unsafe fn r(off: usize) -> u32 {
    read_volatile((UARTE0 + off) as *const u32)
}

impl Uart {
    pub fn init() -> Self {
        let mut u = Self { rx_read: 0 };
        unsafe {
            // nRF52840 DK pinout: TXD = P0.06, RXD = P0.08.
            w(PSEL_TXD, 6);
            w(PSEL_RXD, 8);
            w(BAUDRATE, 0x01F0_0000); // 115200 baud
            w(CONFIG, 0); // no flow control, no parity
            w(ENABLE, 8); // UARTE enable value
            w(TASKS_STOPRX, 1);
            w(TASKS_STOPRX, 0);
        }
        u.rearm();
        u
    }

    fn rearm(&mut self) {
        self.rx_read = 0;
        unsafe {
            w(TASKS_STOPRX, 1);
            w(TASKS_STOPRX, 0);
            w(RXD_PTR, addr_of!(RX_BUF) as *const u8 as u32);
            w(RXD_MAXCNT, RX_CAP as u32);
            w(TASKS_STARTRX, 1);
            w(TASKS_STARTRX, 0);
        }
    }

    /// Pop one received byte from the DMA buffer, if any.
    pub fn read_byte(&mut self) -> Option<u8> {
        unsafe {
            let amount = (r(RXD_AMOUNT) as usize).min(RX_CAP);
            if self.rx_read >= amount {
                return None;
            }
            let b = RX_BUF[self.rx_read];
            self.rx_read += 1;
            if self.rx_read >= RX_CAP {
                self.rearm();
            }
            Some(b)
        }
    }

    /// Blocking transmit of one frame using EasyDMA.
    pub fn write(&mut self, data: &[u8]) {
        let n = data.len().min(TX_CAP);
        if n == 0 {
            return;
        }
        unsafe {
            let tx = addr_of_mut!(TX_BUF) as *mut u8;
            for i in 0..n {
                *tx.add(i) = data[i];
            }
            // NOTE: Renode's NRF52840_UART treats event registers as plain flags cleared by
            // writing 0 (the real nRF52 clears by writing 1). Writing 0 works on the model;
            // a silicon build should use the nRF task/event clear convention instead.
            w(EVENTS_ENDTX, 0);
            w(TXD_PTR, addr_of!(TX_BUF) as *const u8 as u32);
            w(TXD_MAXCNT, n as u32);
            w(TASKS_STARTTX, 1);
            w(TASKS_STARTTX, 0);
            let mut spins: u32 = 8_000_000;
            while (r(EVENTS_ENDTX) & 1) == 0 && spins != 0 {
                spins -= 1;
            }
            w(EVENTS_ENDTX, 0);
        }
    }
}
