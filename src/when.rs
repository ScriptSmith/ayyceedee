//! Times given on the command line, and how long ago a session was active.

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ZonedDateTime};

/// A time given to --since, --until or --on: either a moment, or a calendar day.
#[derive(Clone, Debug, PartialEq)]
pub enum When {
    At(Timestamp),
    Day(Date),
}

/// The half-open range [start, end) of times a session must overlap to be listed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range {
    pub start: Option<Timestamp>,
    pub end: Option<Timestamp>,
}

impl Range {
    pub fn new(since: Option<&When>, until: Option<&When>, on: Option<&When>, tz: &TimeZone) -> Result<Range, String> {
        let mut range =
            Range { start: since.map(|w| w.start(tz)).transpose()?, end: until.map(|w| w.end(tz)).transpose()? };
        if let (Some(start), Some(end)) = (range.start, range.end)
            && start >= end
        {
            return Err("--since is not before --until, so no session can match".into());
        }
        if let Some(on) = on {
            let on = on.day(tz);
            let (s, e) = (on.start(tz)?, on.end(tz)?);
            range.start = Some(range.start.map_or(s, |t| t.max(s)));
            range.end = Some(range.end.map_or(e, |t| t.min(e)));
            if range.start >= range.end {
                return Err("--on leaves no time between --since and --until, so no session can match".into());
            }
        }
        Ok(range)
    }

    /// Whether a session that started at `created` and was last active at `updated` was active
    /// at some point in the range.
    pub fn overlaps(&self, created: Option<Timestamp>, updated: Timestamp) -> bool {
        let created = created.unwrap_or(updated).min(updated);
        self.start.is_none_or(|s| updated >= s) && self.end.is_none_or(|e| created < e)
    }
}

impl When {
    pub fn parse(s: &str) -> Result<When, String> {
        Self::parse_at(s, ZonedDateTime::now())
    }

    /// For --on, which takes the day of whatever it is given.
    pub fn parse_day(s: &str) -> Result<When, String> {
        Self::parse_at(s, ZonedDateTime::now()).map_err(|_| {
            format!(
                "{s:?} is not a day: use today, yesterday, a weekday such as friday, \"last friday\" or 2026-12-01, \
                 or a span or time such as 2d or 14:30 for the day it falls on"
            )
        })
    }

    /// The calendar day this falls on.
    fn day(&self, tz: &TimeZone) -> When {
        match self {
            When::At(t) => When::Day(t.to_zoned_datetime(tz.clone()).date()),
            day => day.clone(),
        }
    }

    pub fn parse_at(input: &str, now: ZonedDateTime) -> Result<When, String> {
        let s = input.trim().to_ascii_lowercase();
        let tz = now.time_zone().clone();
        let today = now.date();
        let day = |d: Result<Date, jiff::Error>| d.map(When::Day).map_err(|e| e.to_string());
        match s.as_str() {
            "" => return Err("expected a time, such as 2h, 3 days, yesterday or 2026-12-01".into()),
            "now" => return Ok(When::At(now.timestamp())),
            "today" => return Ok(When::Day(today)),
            "yesterday" => return day(today.yesterday()),
            _ => {}
        }
        let words: Vec<&str> = s.split_whitespace().collect();
        if let ["last", w] | [w] = words[..] {
            if let Some(wd) = weekday(w) {
                // The most recent such day, or the one before today with "last".
                let mut back = i64::from(wd.until(today.weekday()));
                if words.len() == 2 && back == 0 {
                    back = 7;
                }
                return day(today.checked_sub(Span::new().days(back)));
            }
            if words.len() == 2
                && let Some(span) = unit_span(w)
            {
                return sub(&now, span).map(When::At);
            }
        }
        if !s.contains(':')
            && let Ok(d) = s.parse::<Date>()
        {
            return Ok(When::Day(d));
        }
        if let Ok(t) = s.parse::<Timestamp>() {
            return Ok(When::At(t));
        }
        if let Ok(dt) = s.parse::<DateTime>() {
            return dt.to_zoned_datetime(tz).map(|z| When::At(z.timestamp())).map_err(|e| e.to_string());
        }
        if let Ok(t) = s.parse::<Time>() {
            // The most recent such time: 14:30 at 09:00 is yesterday's.
            let mut at = today.to_datetime(t).to_zoned_datetime(tz.clone()).map_err(|e| e.to_string())?;
            if at > now {
                at = today
                    .yesterday()
                    .map_err(|e| e.to_string())?
                    .to_datetime(t)
                    .to_zoned_datetime(tz)
                    .map_err(|e| e.to_string())?;
            }
            return Ok(When::At(at.timestamp()));
        }
        // A span such as 2h, 3 days, 1w2d or "90 minutes ago", counted back from now.
        let span_text = s.strip_suffix("ago").unwrap_or(&s).trim();
        let span_text = span_text.strip_prefix('-').unwrap_or(span_text);
        if let Ok(span) = span_text.parse::<Span>() {
            return sub(&now, span.abs()).map(When::At);
        }
        Err(format!(
            "{input:?} is not a time: use a span such as 30m, 2h, 3d, 1w or \"2 weeks\", a day such as \
             today, yesterday, monday or 2026-12-01, or a time such as 14:30 or \"2026-12-01 14:30\""
        ))
    }

    /// The first moment this refers to: the start of the day for a day.
    pub fn start(&self, tz: &TimeZone) -> Result<Timestamp, String> {
        match self {
            When::At(t) => Ok(*t),
            When::Day(d) => d.to_zoned_datetime(tz.clone()).map(|z| z.timestamp()).map_err(|e| e.to_string()),
        }
    }

    /// The moment after this: the start of the next day for a day, so --until friday takes in
    /// all of Friday.
    pub fn end(&self, tz: &TimeZone) -> Result<Timestamp, String> {
        match self {
            When::At(t) => Ok(*t),
            When::Day(d) => When::Day(d.tomorrow().map_err(|e| e.to_string())?).start(tz),
        }
    }
}

fn sub(now: &ZonedDateTime, span: Span) -> Result<Timestamp, String> {
    now.checked_sub(span).map(|z| z.timestamp()).map_err(|e| e.to_string())
}

/// "last week" and friends: one of the unit, back from now.
fn unit_span(word: &str) -> Option<Span> {
    Some(match word {
        "hour" => Span::new().hours(1),
        "day" => Span::new().days(1),
        "week" => Span::new().weeks(1),
        "month" => Span::new().months(1),
        "year" => Span::new().years(1),
        _ => return None,
    })
}

fn weekday(word: &str) -> Option<Weekday> {
    const DAYS: [(&str, Weekday); 7] = [
        ("monday", Weekday::Monday),
        ("tuesday", Weekday::Tuesday),
        ("wednesday", Weekday::Wednesday),
        ("thursday", Weekday::Thursday),
        ("friday", Weekday::Friday),
        ("saturday", Weekday::Saturday),
        ("sunday", Weekday::Sunday),
    ];
    DAYS.iter().find(|(name, _)| word.len() >= 3 && name.starts_with(word)).map(|&(_, wd)| wd)
}

/// How long ago a time was, in the fewest characters: now, 5m, 3h, 2d, 6w, 4mo, 2y.
pub fn ago(t: Timestamp, now: Timestamp) -> String {
    let secs = (now.as_second() - t.as_second()).max(0);
    let (n, unit) = match secs {
        0..60 => return "now".into(),
        60..3_600 => (secs / 60, "m"),
        3_600..86_400 => (secs / 3_600, "h"),
        86_400..1_209_600 => (secs / 86_400, "d"),
        1_209_600..5_259_600 => (secs / 604_800, "w"),
        5_259_600..31_557_600 => (secs / 2_629_800, "mo"),
        _ => (secs / 31_557_600, "y"),
    };
    format!("{n}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn now() -> ZonedDateTime {
        // A Wednesday.
        date(2026, 12, 16).at(15, 30, 0, 0).to_zoned_datetime(TimeZone::UTC).unwrap()
    }

    fn at(s: &str) -> When {
        When::parse_at(s, now()).unwrap()
    }

    fn ts(s: &str) -> When {
        When::At(s.parse().unwrap())
    }

    #[test]
    fn spans() {
        assert_eq!(at("2h"), ts("2026-12-16T13:30:00Z"));
        assert_eq!(at("2 hours ago"), ts("2026-12-16T13:30:00Z"));
        assert_eq!(at("-2h"), ts("2026-12-16T13:30:00Z"));
        assert_eq!(at("90m"), ts("2026-12-16T14:00:00Z"));
        assert_eq!(at("1h30m"), ts("2026-12-16T14:00:00Z"));
        assert_eq!(at("3d"), ts("2026-12-13T15:30:00Z"));
        assert_eq!(at("1w"), ts("2026-12-09T15:30:00Z"));
        assert_eq!(at("2 weeks"), ts("2026-12-02T15:30:00Z"));
        assert_eq!(at("1mo"), ts("2026-11-16T15:30:00Z"));
        assert_eq!(at("1y"), ts("2025-12-16T15:30:00Z"));
        assert_eq!(at("last week"), ts("2026-12-09T15:30:00Z"));
        assert_eq!(at("now"), ts("2026-12-16T15:30:00Z"));
    }

    #[test]
    fn days() {
        assert_eq!(at("today"), When::Day(date(2026, 12, 16)));
        assert_eq!(at("Yesterday"), When::Day(date(2026, 12, 15)));
        assert_eq!(at("monday"), When::Day(date(2026, 12, 14)));
        assert_eq!(at("mon"), When::Day(date(2026, 12, 14)));
        assert_eq!(at("wed"), When::Day(date(2026, 12, 16)));
        assert_eq!(at("last wednesday"), When::Day(date(2026, 12, 9)));
        assert_eq!(at("thursday"), When::Day(date(2026, 12, 10)));
        assert_eq!(at("2026-12-01"), When::Day(date(2026, 12, 1)));
    }

    #[test]
    fn times() {
        assert_eq!(at("14:00"), ts("2026-12-16T14:00:00Z"));
        // A time later today means yesterday's.
        assert_eq!(at("16:00"), ts("2026-12-15T16:00:00Z"));
        assert_eq!(at("2026-12-01 09:15"), ts("2026-12-01T09:15:00Z"));
        assert_eq!(at("2026-12-01T09:15:30"), ts("2026-12-01T09:15:30Z"));
        assert_eq!(at("2026-12-01T09:15:00+10:00"), ts("2026-11-30T23:15:00Z"));
        for bad in ["", "soon", "mo", "2026-13-01", "next week"] {
            assert!(When::parse_at(bad, now()).is_err(), "{bad}");
        }
    }

    #[test]
    fn ranges() {
        let tz = TimeZone::UTC;
        let r = Range::new(Some(&at("2026-12-01")), Some(&at("2026-12-03")), None, &tz).unwrap();
        assert_eq!(r.start, Some("2026-12-01T00:00:00Z".parse().unwrap()));
        assert_eq!(r.end, Some("2026-12-04T00:00:00Z".parse().unwrap()));
        let on = Range::new(Some(&at("2h")), None, Some(&at("today")), &tz).unwrap();
        assert_eq!(on.start, Some("2026-12-16T13:30:00Z".parse().unwrap()));
        assert_eq!(on.end, Some("2026-12-17T00:00:00Z".parse().unwrap()));

        // --on takes the day of a span or a time.
        let span = Range::new(None, None, Some(&at("2d")), &tz).unwrap();
        assert_eq!(span.start, Some("2026-12-14T00:00:00Z".parse().unwrap()));
        assert_eq!(span.end, Some("2026-12-15T00:00:00Z".parse().unwrap()));
        assert!(Range::new(Some(&at("today")), Some(&at("1w")), None, &tz).is_err());

        let t = |s: &str| s.parse::<Timestamp>().unwrap();
        let day = Range::new(None, None, Some(&at("2026-12-10")), &tz).unwrap();
        // Started before the day and still going during it.
        assert!(day.overlaps(Some(t("2026-12-09T10:00:00Z")), t("2026-12-10T01:00:00Z")));
        assert!(!day.overlaps(Some(t("2026-12-08T10:00:00Z")), t("2026-12-09T23:59:00Z")));
        assert!(!day.overlaps(Some(t("2026-12-11T00:00:00Z")), t("2026-12-11T02:00:00Z")));
        assert!(day.overlaps(None, t("2026-12-10T12:00:00Z")));
        assert!(Range::default().overlaps(None, t("2000-01-01T00:00:00Z")));
    }

    #[test]
    fn ago_is_short() {
        let now: Timestamp = "2026-12-16T15:30:00Z".parse().unwrap();
        let back = |secs: i64| ago(Timestamp::from_second(now.as_second() - secs).unwrap(), now);
        assert_eq!(back(5), "now");
        assert_eq!(back(-50), "now");
        assert_eq!(back(300), "5m");
        assert_eq!(back(3 * 3600), "3h");
        assert_eq!(back(2 * 86400), "2d");
        assert_eq!(back(20 * 86400), "2w");
        assert_eq!(back(100 * 86400), "3mo");
        assert_eq!(back(800 * 86400), "2y");
    }
}
