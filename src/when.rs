//! Times people write for a schedule ("23:30", "in 2 hours", "2026-12-18 02:00"),
//! read in the computer's own time zone, and the words to show them again.

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::Timestamp;

const HOUR: u64 = 60 * 60;
const MINUTE: u64 = 60;
/// The furthest ahead a time may be: a schedule is for today or the next few days.
pub const MAX_AHEAD_SECS: u64 = 30 * 24 * HOUR;

/// Seconds since 1970 now.
pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The computer's time zone, or UTC when it can't be read.
pub fn local_zone() -> TimeZone {
    TimeZone::try_system().unwrap_or(TimeZone::UTC)
}

fn hint(text: &str) -> String {
    format!("can't read the time \"{text}\": use 23:30, 11 pm, \"in 2 hours\" or 2026-12-18 02:00")
}

/// When `text` means, as seconds since 1970. A clock time alone is the next
/// one to come (today, or tomorrow once it has passed).
pub fn parse_when(text: &str, now: u64, tz: &TimeZone) -> Result<u64, String> {
    let clean = text.trim().to_ascii_lowercase();
    let at = if clean == "now" {
        now
    } else if let Some(secs) = relative(&clean) {
        now + secs
    } else {
        let (day, clock) = split_day(&clean);
        let today = zoned(now, tz).ok_or_else(|| hint(text))?.date();
        let time = clock_time(clock).ok_or_else(|| hint(text))?;
        let date = match day {
            Day::Next => None,
            Day::Today => Some(today),
            Day::Tomorrow => Some(today.tomorrow().map_err(|_| hint(text))?),
            Day::On(date) => Some(date),
        };
        match date {
            Some(date) => unix(date.to_datetime(time), tz).ok_or_else(|| hint(text))?,
            None => {
                let first = unix(today.to_datetime(time), tz).ok_or_else(|| hint(text))?;
                if first > now {
                    first
                } else {
                    let tomorrow = today.tomorrow().map_err(|_| hint(text))?;
                    unix(tomorrow.to_datetime(time), tz).ok_or_else(|| hint(text))?
                }
            }
        }
    };
    if at + MINUTE < now {
        return Err(format!("\"{text}\" has already passed"));
    }
    if at > now + MAX_AHEAD_SECS {
        return Err(format!("\"{text}\" is more than 30 days away"));
    }
    Ok(at.max(now))
}

enum Day {
    /// No day given: the next time the clock shows it.
    Next,
    Today,
    Tomorrow,
    On(Date),
}

fn split_day(text: &str) -> (Day, &str) {
    if let Some(rest) = text.strip_prefix("today") {
        return (Day::Today, rest.trim());
    }
    if let Some(rest) = text.strip_prefix("tomorrow") {
        return (Day::Tomorrow, rest.trim());
    }
    // "2026-12-18 02:00" or "2026-12-18T02:00".
    let (first, rest) = text.split_at(text.find([' ', 't']).unwrap_or(text.len()));
    match first.parse::<Date>() {
        Ok(date) => (Day::On(date), rest.trim_start_matches([' ', 't'])),
        Err(_) => (Day::Next, text),
    }
}

/// "23:30", "2:05", "23:30:00", "11 pm", "11:30pm".
fn clock_time(text: &str) -> Option<Time> {
    let text = text.trim();
    let (digits, pm) = match (text.strip_suffix("pm"), text.strip_suffix("am")) {
        (Some(d), _) => (d.trim(), Some(true)),
        (_, Some(d)) => (d.trim(), Some(false)),
        _ => (text, None),
    };
    let mut parts = digits.split(':');
    let hour: i8 = parts.next()?.parse().ok()?;
    let minute: i8 = match parts.next() {
        Some(m) if m.len() == 2 => m.parse().ok()?,
        Some(_) => return None,
        None if pm.is_some() => 0,
        None => return None,
    };
    let second: i8 = match parts.next() {
        Some(s) => s.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let hour = match pm {
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(true) if hour < 12 => hour + 12,
        Some(false) if hour == 12 => 0,
        _ => hour,
    };
    Time::new(hour, minute, second, 0).ok()
}

/// "in 2 hours", "in 1h30m", "90 minutes", "45m" as seconds.
fn relative(text: &str) -> Option<u64> {
    let text = text.strip_prefix("in ").unwrap_or(text).trim();
    let mut total = 0u64;
    let mut rest = text;
    let mut any = false;
    while !rest.is_empty() {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits == 0 {
            return None;
        }
        let number: u64 = rest[..digits].parse().ok()?;
        let after = rest[digits..].trim_start();
        let unit_len = after
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(after.len());
        let size = match &after[..unit_len] {
            "m" | "min" | "mins" | "minute" | "minutes" => MINUTE,
            "h" | "hr" | "hrs" | "hour" | "hours" => HOUR,
            _ => return None,
        };
        total = total.checked_add(number.checked_mul(size)?)?;
        any = true;
        rest = after[unit_len..].trim_start();
        rest = rest.strip_prefix("and").unwrap_or(rest).trim_start();
    }
    any.then_some(total)
}

fn zoned(at: u64, tz: &TimeZone) -> Option<jiff::ZonedDateTime> {
    let at = Timestamp::from_second(i64::try_from(at).ok()?).ok()?;
    Some(at.to_zoned_datetime(tz.clone()))
}

fn unix(at: DateTime, tz: &TimeZone) -> Option<u64> {
    let zoned = at.to_zoned_datetime(tz.clone()).ok()?;
    u64::try_from(zoned.timestamp().as_second()).ok()
}

/// "23:30" today, "tomorrow 02:00", or "18 Dec 02:00".
pub fn when_text(at: u64, now: u64, tz: &TimeZone) -> String {
    let (Some(at), Some(now)) = (zoned(at, tz), zoned(now, tz)) else {
        return String::new();
    };
    let clock = at.strftime("%H:%M").to_string();
    if at.date() == now.date() {
        clock
    } else if now.date().tomorrow().ok() == Some(at.date()) {
        format!("tomorrow {clock}")
    } else {
        format!("{} {clock}", at.strftime("%-d %b"))
    }
}

/// `when_text` for now, in the computer's time zone.
pub fn local_text(at: u64) -> String {
    when_text(at, now_unix(), &local_zone())
}

/// "45 minutes", "2 hours", "1 h 30 min".
pub fn span_text(secs: u64) -> String {
    let minutes = secs.div_ceil(MINUTE);
    match (minutes / 60, minutes % 60) {
        (0, 1) => "1 minute".to_string(),
        (0, m) => format!("{m} minutes"),
        (1, 0) => "1 hour".to_string(),
        (h, 0) => format!("{h} hours"),
        (h, m) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-17 14:00:00 UTC.
    const NOW: u64 = 1797516000;

    fn utc() -> TimeZone {
        TimeZone::UTC
    }

    fn at(text: &str) -> Result<u64, String> {
        parse_when(text, NOW, &utc())
    }

    #[test]
    fn now_and_relative_times() {
        assert_eq!(at("now"), Ok(NOW));
        assert_eq!(at("in 30 minutes"), Ok(NOW + 30 * 60));
        assert_eq!(at("in 2 hours"), Ok(NOW + 2 * 3600));
        assert_eq!(at("1h30m"), Ok(NOW + 90 * 60));
        assert_eq!(at("in 1 hour and 15 minutes"), Ok(NOW + 75 * 60));
        assert_eq!(at("45m"), Ok(NOW + 45 * 60));
    }

    #[test]
    fn a_clock_time_is_the_next_one_to_come() {
        // Later today.
        assert_eq!(at("23:30"), Ok(NOW + 9 * 3600 + 30 * 60));
        assert_eq!(at("11:30 pm"), Ok(NOW + 9 * 3600 + 30 * 60));
        assert_eq!(at("11pm"), Ok(NOW + 9 * 3600));
        // Already past today: tomorrow.
        assert_eq!(at("02:00"), Ok(NOW + 12 * 3600));
        assert_eq!(at("2 am"), Ok(NOW + 12 * 3600));
        assert_eq!(at("12 am"), Ok(NOW + 10 * 3600));
    }

    #[test]
    fn days_can_be_named() {
        assert_eq!(at("tomorrow 09:00"), Ok(NOW + 19 * 3600));
        assert_eq!(at("today 18:00"), Ok(NOW + 4 * 3600));
        assert_eq!(at("2026-12-18 02:00"), Ok(NOW + 12 * 3600));
        assert_eq!(at("2026-12-18T02:00"), Ok(NOW + 12 * 3600));
    }

    #[test]
    fn past_far_and_unreadable_times_are_refused() {
        assert!(at("today 09:00").unwrap_err().contains("already passed"));
        assert!(at("2027-03-01 10:00").unwrap_err().contains("30 days"));
        assert!(at("soon").unwrap_err().contains("23:30"));
        assert!(at("25:00").is_err());
        assert!(at("13 pm").is_err());
        assert!(at("7:5").is_err());
    }

    #[test]
    fn times_read_in_the_local_zone() {
        let colombo = TimeZone::fixed(jiff::tz::offset(5) + jiff::SignedDuration::from_mins(30));
        // 14:00 UTC is 19:30 at UTC+5:30, so 23:30 there is 4 hours away.
        assert_eq!(parse_when("23:30", NOW, &colombo), Ok(NOW + 4 * 3600));
    }

    #[test]
    fn times_and_spans_in_words() {
        assert_eq!(when_text(NOW + 3600, NOW, &utc()), "15:00");
        assert_eq!(when_text(NOW + 12 * 3600, NOW, &utc()), "tomorrow 02:00");
        assert_eq!(when_text(NOW + 3 * 86400, NOW, &utc()), "20 Dec 14:00");
        assert_eq!(span_text(60), "1 minute");
        assert_eq!(span_text(45 * 60), "45 minutes");
        assert_eq!(span_text(2 * 3600), "2 hours");
        assert_eq!(span_text(90 * 60), "1 h 30 min");
    }
}
