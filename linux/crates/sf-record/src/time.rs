//! UTC calendar times from Unix seconds, without a time library.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utc {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
    /// 0 is Sunday.
    pub weekday: u32,
}

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn utc(unix: f64) -> Utc {
    let secs = unix.floor() as i64;
    let millis = ((unix - secs as f64) * 1000.0) as u32;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    // Days to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + if month <= 2 { 1 } else { 0 }) as i32;
    Utc { year, month, day, hour: rem / 3600, minute: rem / 60 % 60, second: rem % 60, millis, weekday: (days + 4).rem_euclid(7) as u32 }
}

/// Days since 1970 of a civil date (the inverse of the above).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl Utc {
    /// `2026-12-04T20:15:00.123Z`
    pub fn iso(&self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millis
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        let t = utc(0.0);
        assert_eq!((t.year, t.month, t.day, t.weekday), (1970, 1, 1, 4));
        // 2026-12-04 20:15:30 UTC, a Friday.
        let s = days_from_civil(2026, 12, 4) as f64 * 86_400.0 + 20.0 * 3600.0 + 15.0 * 60.0 + 30.25;
        let t = utc(s);
        assert_eq!((t.year, t.month, t.day, t.hour, t.minute, t.second, t.millis, t.weekday), (2026, 12, 4, 20, 15, 30, 250, 5));
        assert_eq!(t.iso(), "2026-12-04T20:15:30.250Z");
        let t = utc(days_from_civil(2024, 2, 29) as f64 * 86_400.0);
        assert_eq!((t.year, t.month, t.day), (2024, 2, 29));
    }
}
