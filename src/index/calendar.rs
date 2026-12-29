//! Shared local calendar rules for search filters and pinned desktop queries.
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTimeEx},
    },
};

// Shift calendar days before converting local midnights to UTC. A day at a
// daylight-saving change is not necessarily 24 hours in UTC.
pub(crate) fn midnight(mut date: SYSTEMTIME, delta: i64) -> Option<i64> {
    const DAY: i64 = 864_000_000_000;
    date.wHour = 0;
    date.wMinute = 0;
    date.wSecond = 0;
    date.wMilliseconds = 0;
    unsafe {
        let mut ft = FILETIME::default();
        if SystemTimeToFileTime(&date, &mut ft) == 0 {
            return None;
        }
        let ticks = (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime);
        let shift = ticks.checked_add(DAY.checked_mul(delta)?)?;
        ft.dwHighDateTime = (shift >> 32) as u32;
        ft.dwLowDateTime = shift as u32;
        let mut utc = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut date) == 0
            || TzSpecificLocalTimeToSystemTimeEx(std::ptr::null(), &date, &mut utc) == 0
            || SystemTimeToFileTime(&utc, &mut ft) == 0
        {
            return None;
        }
        Some(
            ((i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)) / 10_000
                - 11_644_473_600_000,
        )
    }
}
pub(crate) fn time_range(id: usize) -> Option<(i64, i64)> {
    let mut d = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut d);
    }
    let end = midnight(d, if id == 2 { 0 } else { 1 })?;
    let delta = match id {
        1 => 0,
        2 => -1,
        3 => -6,
        4 => -29,
        5 => {
            d.wDay = 1;
            0
        }
        6 => {
            d.wDay = 1;
            d.wMonth = 1;
            0
        }
        _ => return None,
    };
    Some((midnight(d, delta)?, end))
}
