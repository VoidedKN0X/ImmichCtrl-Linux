// SPDX-License-Identifier: GPL-3.0-only
//! Test builds only (the `testhooks` feature, never in a release): where a crash happened, on stderr.
//! The app switches core dumps off, so a crash in a test left nothing to look at.

unsafe extern "C" {
    fn signal(sig: i32, handler: usize) -> usize;
    fn sigaction(sig: i32, act: *const Act, old: *mut Act) -> i32;
}

#[repr(C)]
struct Act {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}

const SEGV: i32 = 11;
const SA_SIGINFO: i32 = 4;

pub fn install() {
    let act = Act { handler: on_crash as *const () as usize, mask: [0; 16], flags: SA_SIGINFO, restorer: 0 };
    unsafe { sigaction(SEGV, &act, std::ptr::null_mut()) };
}

/// The frame pointers from the crash up, as library + offset (musl on aarch64: ucontext's mcontext at 176).
extern "C" fn on_crash(sig: i32, _info: *const u8, uc: *const u8) {
    unsafe { signal(sig, 0) };
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let at = |a: u64| {
        let mut first = std::collections::HashMap::new();
        for l in maps.lines() {
            let mut w = l.split_whitespace();
            let Some((s, e)) = w.next().and_then(|r| r.split_once('-')) else { continue };
            let (s, e) = (u64::from_str_radix(s, 16).unwrap_or(0), u64::from_str_radix(e, 16).unwrap_or(0));
            let name = w.nth(4).unwrap_or("?");
            let base = *first.entry(name).or_insert(s);
            if (s..e).contains(&a) {
                return Some(format!("{name}+{:#x}", a - base));
            }
        }
        None
    };
    let reg = |off: usize| unsafe { (uc.add(off) as *const u64).read() };
    eprintln!("CRASH address {:#x} pc {:?} lr {:?}", reg(176), at(reg(440)), at(reg(424)));
    let mut fp = reg(416);
    for _ in 0..40 {
        if fp == 0 || fp % 8 != 0 || at(fp).is_none() {
            break;
        }
        let (next, lr) = unsafe { ((fp as *const u64).read(), (fp as *const u64).add(1).read()) };
        eprintln!("CRASH from {:?}", at(lr));
        if next <= fp {
            break;
        }
        fp = next;
    }
}
