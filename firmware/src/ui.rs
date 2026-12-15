//! Firmware watch UI: 240x240 1-bit screen for the agent approval flow.

use core::fmt::Write;

use cortex_m_semihosting::hprintln;

use crate::font::{Canvas, TextBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Boot,
    Idle,
    Pending,
    Approved,
    Rejected,
    Done,
    Failed,
}

impl Screen {
    pub fn label(self) -> &'static str {
        match self {
            Screen::Boot => "BOOT",
            Screen::Idle => "IDLE",
            Screen::Pending => "PENDING",
            Screen::Approved => "APPROVED",
            Screen::Rejected => "REJECTED",
            Screen::Done => "DONE",
            Screen::Failed => "FAILED",
        }
    }
}

pub fn render(screen: Screen, now_ms: u32, hr: u8, text: &str) {
    let mut c = Canvas::new();

    c.text(30, 24, "NW OS", 1, true);
    let mut hr_s = TextBuf::new();
    let _ = write!(&mut hr_s, "HR {}", hr);
    let hr_w = Canvas::text_width(hr_s.as_str(), 1);
    c.text(210 - hr_w, 24, hr_s.as_str(), 1, true);
    // small heart-ish plus mark next to the heart rate
    c.fill(213, 25, 1, 7, true);
    c.fill(210, 28, 7, 1, true);

    let secs = now_ms / 1000;
    let mins = 9 + secs / 60;
    let sec = secs % 60;
    let mut t = TextBuf::new();
    let _ = write!(&mut t, "10:{:02}:{:02}", if mins > 59 { 59 } else { mins }, sec);
    c.text_center(40, t.as_str(), 3, true);
    c.text_center(76, "MON 14 DEC", 2, true);
    c.fill(30, 104, 180, 1, true);

    c.rect(20, 120, 200, 102, true);

    let (title, footer, linked) = match screen {
        Screen::Boot => ("NO LINK", "WAITING FOR BRIDGE", false),
        Screen::Idle => ("AGENT IDLE", "HMAC LINK OK", true),
        Screen::Pending => ("APPROVE?", "SW1=OK  SW2=NO", true),
        Screen::Approved => ("APPROVED", "EXECUTING ON PC", true),
        Screen::Rejected => ("REJECTED", "SENT TO AGENT", true),
        Screen::Done => ("DONE", "AGENT COMPLETED", true),
        Screen::Failed => ("FAILED", "SEE PC BRIDGE LOG", true),
    };
    c.text(34, 128, title, 2, true);
    if linked {
        c.fill(196, 132, 6, 6, true);
    } else {
        c.rect(196, 132, 6, 6, true);
    }

    let body = if text.is_empty() {
        match screen {
            Screen::Boot => "WAITING FOR BRIDGE",
            Screen::Idle => "LINKED, AGENT READY",
            _ => "",
        }
    } else {
        text
    };
    c.wrapped(34, 152, body, 28, 2, 1, true);
    c.text_center_in(20, 200, 199, footer, 1, true);

    hprintln!("[ui] frame screen={} hr={}", screen.label(), hr);
    c.dump();
}
