/// Convert a validated calendar date into the start of that local day.
pub fn calendar_midnight_ms(year: i32, month: u8, day: u8) -> Option<i64> {
    // SAFETY: tm can be zero-initialized and the pointer stays valid for mktime.
    let mut date: libc::tm = unsafe { std::mem::zeroed() };
    date.tm_year = year.checked_sub(1900)?;
    date.tm_mon = i32::from(month) - 1;
    date.tm_mday = i32::from(day);
    date.tm_isdst = -1;
    // SAFETY: mktime reads and updates the initialized tm above.
    let seconds = unsafe { libc::mktime(&mut date) };
    (seconds != -1 && date.tm_mday == i32::from(day)).then(|| seconds.saturating_mul(1000))
}

pub fn local_midnight_ms(now_ms: i64) -> i64 {
    let secs = now_ms.div_euclid(1000) as libc::time_t;
    // SAFETY: `tm` is plain old data, so a zeroed value is valid; `localtime_r` and
    // `mktime` only read `secs` and write into the `tm` we pass, which outlives the calls.
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return now_ms - now_ms.rem_euclid(86_400_000);
        }
        tm.tm_hour = 0;
        tm.tm_min = 0;
        tm.tm_sec = 0;
        tm.tm_isdst = -1;
        let t = libc::mktime(&mut tm);
        if t == -1 {
            return now_ms - now_ms.rem_euclid(86_400_000);
        }
        t as i64 * 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midnight_is_within_the_last_25_hours_and_not_in_the_future() {
        let now = crate::db::now_ms();
        let m = local_midnight_ms(now);
        assert!(m <= now);
        assert!(now - m < 25 * 3_600_000);
    }

    #[test]
    fn midnight_is_stable_within_a_day() {
        let now = crate::db::now_ms();
        let m = local_midnight_ms(now);
        assert_eq!(local_midnight_ms(m + 1000), m);
    }
}
