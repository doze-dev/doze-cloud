//! Calendar arithmetic and the wire timestamp formats, without a date crate. The current time comes from `doze_runtime::Clock`;
//! these functions only turn seconds into text and back.

/// Days since 1970-01-01 for a proleptic Gregorian date (Hinnant's algorithm).
#[must_use]
pub const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
#[must_use]
pub const fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Parse `YYYYMMDDTHHMMSSZ` (the `X-Amz-Date` form) to unix seconds.
#[must_use]
pub fn parse_amz_date(s: &str) -> Option<i64> {
    if s.len() != 16 || s.get(8..9)? != "T" || s.get(15..16)? != "Z" {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (
        num(0..4)?,
        num(4..6)?,
        num(6..8)?,
        num(9..11)?,
        num(11..13)?,
        num(13..15)?,
    );
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// Parse an RFC 3339 / ISO 8601 timestamp (`2026-12-31T23:59:59Z`, `...59.250+02:00`) to unix seconds, dropping any fraction.
// fuzz:parser fuzz_rfc3339
#[must_use]
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once(['T', 't', ' '])?;
    let mut d = date.splitn(3, '-');
    let (y, mo, dd) = (
        d.next()?.parse::<i64>().ok()?,
        d.next()?.parse::<i64>().ok()?,
        d.next()?.parse::<i64>().ok()?,
    );
    let split = rest.find(['Z', 'z', '+', '-'])?;
    let (clock, offset) = (rest.get(..split)?, rest.get(split..)?);
    let clock = clock.split_once('.').map_or(clock, |(whole, _)| whole);
    let mut t = clock.splitn(3, ':');
    let (h, mi, se) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
        t.next().map_or(Some(0), |x| x.parse::<i64>().ok())?,
    );
    // RFC 3339 years have four digits; a longer one would overflow the seconds below.
    if !(0..=9999).contains(&y)
        || !(1..=12).contains(&mo)
        || !(1..=31).contains(&dd)
        || h > 23
        || mi > 59
        || se > 60
    {
        return None;
    }
    let shift = match offset.as_bytes().first()? {
        b'Z' | b'z' if offset.len() == 1 => 0,
        sign @ (b'+' | b'-') => {
            let (oh, om) = offset.get(1..)?.split_once(':')?;
            let (oh, om) = (oh.parse::<i64>().ok()?, om.parse::<i64>().ok()?);
            if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
                return None;
            }
            let secs = oh * 3600 + om * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    Some(days_from_civil(y, mo, dd) * 86_400 + h * 3600 + mi * 60 + se - shift)
}

/// Format unix seconds as `YYYYMMDDTHHMMSSZ`.
#[must_use]
pub fn format_amz_date(secs: i64) -> String {
    let (y, mo, d, h, mi, s) = split(secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// Format unix seconds as `YYYY-MM-DDTHH:MM:SS.000Z` (query/restXml timestamps).
#[must_use]
pub fn format_iso8601(secs: i64) -> String {
    let (y, mo, d, h, mi, s) = split(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.000Z")
}

/// Format unix seconds as `YYYY-MM-DDTHH:MM:SSZ`, with no fraction (an EventBridge event's `time`, a schedule's time).
#[must_use]
pub fn format_iso8601_secs(secs: i64) -> String {
    let (y, mo, d, h, mi, s) = split(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Format milliseconds since the epoch as `YYYY-MM-DDTHH:MM:SS.mmmZ` (a log line's time, an SES or SNS event's).
#[must_use]
pub fn format_iso8601_ms(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = split(ms.div_euclid(1000));
    let milli = ms.rem_euclid(1000);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}Z")
}

/// Format milliseconds since the epoch as `YYYY-MM-DDTHH:MM:SS.mmm+0000`: the numeric offset CloudWatch writes in an alarm's
/// history data and state reason data.
#[must_use]
pub fn format_iso8601_ms_offset(ms: i64) -> String {
    let (y, mo, d, h, mi, s) = split(ms.div_euclid(1000));
    let milli = ms.rem_euclid(1000);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{milli:03}+0000")
}

/// Format as an HTTP-date, e.g. `Sun, 06 Nov 1994 08:49:37 GMT`.
#[must_use]
pub fn format_http_date(secs: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (y, mo, d, h, mi, s) = split(secs);
    let wd = DAYS
        .get(usize::try_from(secs.div_euclid(86_400).rem_euclid(7)).unwrap_or(0))
        .copied()
        .unwrap_or("Thu");
    let month = MONTHS
        .get(usize::try_from(mo - 1).unwrap_or(0))
        .copied()
        .unwrap_or("Jan");
    format!("{wd}, {d:02} {month} {y:04} {h:02}:{mi:02}:{s:02} GMT")
}

fn split(secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    (y, mo, d, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The wall clock, in milliseconds since 1970 (0 before 1970). For what is stamped with the time of day and is not under a
/// service's clock (`doze_runtime::Clock`, which a test can stop): held resources, the console's records, the CLI's reports.
#[must_use]
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The wall clock, in whole seconds since 1970 (a signature's date, a file's name).
#[must_use]
pub fn now_secs() -> i64 {
    now_ms() / 1000
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn amz_date_round_trip() {
        let t = parse_amz_date("20130524T000000Z").unwrap();
        assert_eq!(t, 1_369_353_600);
        assert_eq!(format_amz_date(t), "20130524T000000Z");
        assert_eq!(format_iso8601(t), "2013-05-24T00:00:00.000Z");
        assert_eq!(
            format_http_date(784_111_777),
            "Sun, 06 Nov 1994 08:49:37 GMT"
        );
        assert!(parse_amz_date("2013-05-24").is_none());
        assert!(parse_amz_date("20131324T000000Z").is_none());
    }

    #[test]
    fn each_iso_form_writes_its_fraction_and_zone() {
        let ms = 1_369_353_600_123;
        assert_eq!(format_iso8601_secs(ms / 1000), "2013-05-24T00:00:00Z");
        assert_eq!(format_iso8601_ms(ms), "2013-05-24T00:00:00.123Z");
        assert_eq!(format_iso8601_ms_offset(ms), "2013-05-24T00:00:00.123+0000");
        // Before 1970 the millisecond still counts forward from its second.
        assert_eq!(format_iso8601_ms(-1), "1969-12-31T23:59:59.999Z");
    }

    #[test]
    fn rfc3339_in_its_forms() {
        let zulu = parse_rfc3339("2026-12-31T23:59:59Z").unwrap();
        assert_eq!(format_iso8601(zulu), "2026-12-31T23:59:59.000Z");
        // A fraction is dropped, and an offset moves the instant.
        assert_eq!(parse_rfc3339("2026-12-31T23:59:59.999Z"), Some(zulu));
        assert_eq!(parse_rfc3339("2027-01-01T01:59:59+02:00"), Some(zulu));
        assert_eq!(parse_rfc3339("2026-12-31T18:59:59-05:00"), Some(zulu));
        for bad in [
            "",
            "2026-12-31",
            "2026-13-01T00:00:00Z",
            "2026-12-31T25:00:00Z",
            "2026-12-31T00:00:00",
            "2026-12-31T00:00:00+0200",
            // Found by fuzz_rfc3339: a 19-digit year overflowed.
            "2081888777777777726-12-+031T23:59:59.500+02:00",
            "2026-12-31T00:00:00+99999999999999999:00",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn leap_years() {
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }
}
