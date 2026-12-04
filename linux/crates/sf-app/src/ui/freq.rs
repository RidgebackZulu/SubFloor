//! Typing and showing frequencies.

/// Parses what someone types into the frequency display: `14.074`, `14074k`, `14,074,000`,
/// `7.1M`, `1.2G`, or `+5k` / `-500` to move from `current`. A bare number below 3000 is MHz, below
/// 3 000 000 is kHz, otherwise Hz.
pub fn parse(text: &str, current: f64) -> Option<f64> {
    let t: String = text.trim().to_lowercase().chars().filter(|c| !matches!(c, ' ' | ',' | '_')).collect();
    let t = t.trim_end_matches("hz");
    if t.is_empty() {
        return None;
    }
    let (relative, sign, body) = match t.as_bytes()[0] {
        b'+' => (true, 1.0, &t[1..]),
        b'-' => (true, -1.0, &t[1..]),
        _ => (false, 1.0, t),
    };
    let (num, mult) = match body.chars().last()? {
        'g' => (&body[..body.len() - 1], Some(1e9)),
        'm' => (&body[..body.len() - 1], Some(1e6)),
        'k' => (&body[..body.len() - 1], Some(1e3)),
        _ => (body, None),
    };
    let v: f64 = num.parse().ok()?;
    if !v.is_finite() || v < 0.0 {
        return None;
    }
    let hz = match mult {
        Some(m) => v * m,
        None if relative => v,
        None if v < 3_000.0 => v * 1e6,
        None if v < 3e6 => v * 1e3,
        None => v,
    };
    let out = if relative { current + sign * hz } else { hz };
    (out > 0.0 && out < 10e9).then_some(out.round())
}

/// A frequency for an axis label, with as many decimals as the tick spacing needs.
pub fn axis_label(hz: f64, tick_hz: f64) -> String {
    if hz.abs() >= 1e6 {
        let decimals = if tick_hz >= 1e6 {
            0
        } else if tick_hz >= 1e5 {
            1
        } else if tick_hz >= 1e4 {
            2
        } else if tick_hz >= 1e3 {
            3
        } else if tick_hz >= 100.0 {
            4
        } else {
            5
        };
        format!("{:.*}", decimals, hz / 1e6)
    } else {
        let decimals = if tick_hz >= 1e3 {
            0
        } else if tick_hz >= 100.0 {
            1
        } else {
            2
        };
        format!("{:.*}k", decimals, hz / 1e3)
    }
}

/// A readable span or offset: `2.000 MHz`, `48.8 kHz`, `30.5 Hz`.
pub fn span(hz: f64) -> String {
    let a = hz.abs();
    if a >= 1e6 {
        format!("{:.3} MHz", hz / 1e6)
    } else if a >= 1e3 {
        format!("{:.1} kHz", hz / 1e3)
    } else {
        format!("{:.1} Hz", hz)
    }
}

/// A frequency as short as it can be exactly: `14.15 MHz`, `5.3515 MHz`, `530 kHz`, `148.5 kHz`.
pub fn short(hz: f64) -> String {
    let (v, unit) = if hz >= 1e6 { (hz / 1e6, "MHz") } else { (hz / 1e3, "kHz") };
    let mut t = format!("{v:.6}");
    while t.ends_with('0') {
        t.pop();
    }
    if t.ends_with('.') {
        t.pop();
    }
    format!("{t} {unit}")
}

/// A range in one unit: `13.57–13.87 MHz`.
pub fn range(lo: f64, hi: f64) -> String {
    let (a, b) = (short(lo), short(hi));
    match (a.rsplit_once(' '), b.rsplit_once(' ')) {
        (Some((av, au)), Some((_, bu))) if au == bu => format!("{av}–{b}"),
        _ => format!("{a}–{b}"),
    }
}

/// A nice tick spacing (1, 2 or 5 × 10ⁿ Hz) giving about `target` ticks over `span_hz`.
pub fn tick(span_hz: f64, target: f64) -> f64 {
    let raw = span_hz / target.max(1.0);
    let mag = 10f64.powf(raw.log10().floor());
    let n = raw / mag;
    mag * if n < 1.5 {
        1.0
    } else if n < 3.5 {
        2.0
    } else if n < 7.5 {
        5.0
    } else {
        10.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_frequencies() {
        assert_eq!(short(14_150_000.0), "14.15 MHz");
        assert_eq!(short(5_351_500.0), "5.3515 MHz");
        assert_eq!(short(530_000.0), "530 kHz");
        assert_eq!(short(148_500.0), "148.5 kHz");
        assert_eq!(range(13_570_000.0, 13_870_000.0), "13.57–13.87 MHz");
        assert_eq!(range(530_000.0, 1_700_000.0), "530 kHz–1.7 MHz");
    }

    #[test]
    fn parses_the_usual_ways() {
        assert_eq!(parse("14.074", 0.0), Some(14_074_000.0));
        assert_eq!(parse("14074k", 0.0), Some(14_074_000.0));
        assert_eq!(parse("14,074,000", 0.0), Some(14_074_000.0));
        assert_eq!(parse("7074", 0.0), Some(7_074_000.0));
        assert_eq!(parse("1.2G", 0.0), Some(1_200_000_000.0));
        assert_eq!(parse("+5k", 14e6), Some(14_005_000.0));
        assert_eq!(parse("-500", 14e6), Some(13_999_500.0));
        assert_eq!(parse("abc", 0.0), None);
    }

    #[test]
    fn ticks_are_round() {
        assert_eq!(tick(2e6, 10.0), 200_000.0);
        assert_eq!(tick(48_000.0, 8.0), 5_000.0);
    }
}
