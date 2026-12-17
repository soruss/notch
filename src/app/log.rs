//! `~/.notch-island/island.log`: every session change and what the island showed.

use notch_island::paths;
use std::ffi::{c_char, c_int, c_long};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

/// Starts a fresh log once the old one has grown large.
pub fn rotate_if_needed() {
    let path = paths::log();
    if std::fs::metadata(&path).is_ok_and(|file| file.len() > 512 * 1024) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn write(message: &str) {
    let line = format!("{} {message}\n", timestamp());
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(paths::log()) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// `struct tm` from <time.h>.
#[repr(C)]
struct Calendar {
    second: c_int,
    minute: c_int,
    hour: c_int,
    day: c_int,
    month: c_int,
    year: c_int,
    weekday: c_int,
    day_of_year: c_int,
    is_dst: c_int,
    utc_offset: c_long,
    zone: *const c_char,
}

extern "C" {
    fn localtime_r(time: *const i64, result: *mut Calendar) -> *mut Calendar;
}

/// The local time, as `2026-12-05 02:23:07.123`.
fn timestamp() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = now.as_secs() as i64;
    let mut calendar = std::mem::MaybeUninit::<Calendar>::zeroed();
    let calendar = unsafe {
        localtime_r(&seconds, calendar.as_mut_ptr());
        calendar.assume_init()
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        calendar.year + 1900,
        calendar.month + 1,
        calendar.day,
        calendar.hour,
        calendar.minute,
        calendar.second,
        now.subsec_millis()
    )
}
