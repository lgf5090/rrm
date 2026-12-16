//! `RRM_STATS=1` 的轻量观测：原子计数与调速窗口记录（默认关闭，只多一次分支）。
//! 仅用于基准/回归验证，不影响正常输出；结束时由 `main` 打到 stderr。

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

pub const OPEN_FULL: usize = 0;
pub const OPEN_REL: usize = 1;
pub const LIST_CALLS: usize = 2;
pub const SET_DISP: usize = 3;
pub const FALLBACK_PATH: usize = 4;
pub const NOT_FOUND: usize = 5;
pub const DELETE_PENDING: usize = 6;
pub const HANDOFF: usize = 7;
const COUNTER_COUNT: usize = 8;

static COUNTERS: [AtomicU64; COUNTER_COUNT] = [
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
    AtomicU64::new(0),
];

struct PaceWindow {
    t_ms: u128,
    allowed: usize,
    active: usize,
    rate: f64,
    cpu_ms_per_op: f64,
}

static WINDOWS: Mutex<Vec<PaceWindow>> = Mutex::new(Vec::new());

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("RRM_STATS").is_ok_and(|v| {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true")
        })
    })
}

pub fn bump(index: usize) {
    if enabled() {
        COUNTERS[index].fetch_add(1, Ordering::Relaxed);
    }
}

pub fn record_pace_window(
    t_ms: u128,
    allowed: usize,
    active: usize,
    rate: f64,
    cpu_ms_per_op: f64,
) {
    if !enabled() {
        return;
    }
    if let Ok(mut windows) = WINDOWS.lock()
        && windows.len() < 64
    {
        windows.push(PaceWindow {
            t_ms,
            allowed,
            active,
            rate,
            cpu_ms_per_op,
        });
    }
}

pub fn dump() {
    if !enabled() {
        return;
    }
    let values: Vec<u64> = COUNTERS.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    eprintln!(
        "rrm stats: open_full={} open_rel={} list_calls={} set_disp={} fallback_path={} notfound={} delete_pending={} handoff={}",
        values[OPEN_FULL],
        values[OPEN_REL],
        values[LIST_CALLS],
        values[SET_DISP],
        values[FALLBACK_PATH],
        values[NOT_FOUND],
        values[DELETE_PENDING],
        values[HANDOFF],
    );
    if let Ok(windows) = WINDOWS.lock() {
        for w in windows.iter() {
            eprintln!(
                "rrm stats: pace t_ms={} allowed={} active={} rate={:.1} cpu_ms_per_op={:.3}",
                w.t_ms, w.allowed, w.active, w.rate, w.cpu_ms_per_op
            );
        }
    }
}
