//! When a scheduled task runs next: every so often, at a time of day on
//! chosen weekdays, or once. Times of day follow the computer's time zone, through its
//! daylight-saving changes. All instants are milliseconds since the epoch.

use chrono::{DateTime, Datelike, Days, LocalResult, NaiveDateTime, NaiveTime, TimeDelta, TimeZone, Utc};
use serde_json::Value;

use crate::auth::iso;

pub const MIN_INTERVAL_MS: i64 = 60_000;
/// A time of day missed by more than this (the computer was off or asleep) is skipped.
const MISSED_GRACE_MS: i64 = 10 * 60_000;

/// An ISO time with an offset; seconds may be left out.
pub fn parse_iso(text: &str) -> Option<i64> {
    let text = text.trim();
    let parsed = DateTime::parse_from_rfc3339(text).ok().or_else(|| {
        let (minutes, offset) = (text.get(..16)?, text.get(16..)?);
        DateTime::parse_from_rfc3339(&format!("{minutes}:00{offset}")).ok()
    })?;
    // It is stored in UTC, which must stay a four-digit year.
    let utc = parsed.with_timezone(&Utc);
    (0..=9999).contains(&utc.year()).then(|| utc.timestamp_millis())
}

pub fn iso_ms(ms: i64) -> Option<String> {
    DateTime::from_timestamp_millis(ms).filter(|at| (0..=9999).contains(&at.year())).map(iso)
}

fn time_of_day(text: &str) -> Option<NaiveTime> {
    let (hour, minute) = text.trim().split_once(':')?;
    if hour.is_empty() || hour.len() > 2 || minute.len() != 2 || !(hour.to_owned() + minute).bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    NaiveTime::from_hms_opt(hour.parse().ok()?, minute.parse().ok()?, 0)
}

/// The chosen weekdays (0 is Sunday), sorted; None for every day.
fn weekdays(schedule: &Value) -> Option<Vec<u64>> {
    let mut days: Vec<u64> = schedule["weekdays"].as_array()?.iter().filter_map(Value::as_u64).collect();
    days.sort_unstable();
    days.dedup();
    (!days.is_empty() && days.len() < 7).then_some(days)
}

fn interval(schedule: &Value) -> i64 {
    schedule["everyMs"].as_i64().unwrap_or(MIN_INTERVAL_MS).max(MIN_INTERVAL_MS)
}

/// The instant the wall clock shows `wall`. A repeated hour means its first pass; a time the
/// clock skips means as long after midnight as it would have been, so an hour later.
fn instant<Z: TimeZone>(zone: &Z, wall: NaiveDateTime) -> Option<i64> {
    match zone.from_local_datetime(&wall) {
        LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => Some(at.timestamp_millis()),
        LocalResult::None => (1..=96).find_map(|quarters| {
            let gap = TimeDelta::minutes(15 * quarters);
            let before = zone.from_local_datetime(&wall.checked_sub_signed(gap)?).latest()?;
            Some(before.timestamp_millis() + gap.num_milliseconds())
        }),
    }
}

/// The first occurrence after `from`. An interval counts on from `due`, the occurrence it was
/// at, so a late run does not push the later ones back; occurrences gone by are skipped.
pub fn next<Z: TimeZone>(schedule: &Value, from: i64, due: Option<i64>, zone: &Z) -> Option<i64> {
    match schedule["type"].as_str()? {
        "once" => parse_iso(schedule["runAt"].as_str()?).filter(|at| *at > from),
        "interval" => {
            let every = interval(schedule);
            let Some(due) = due else { return from.checked_add(every) };
            if from < due { Some(due) } else { from.checked_add(every - (from - due) % every) }
        }
        "fixed_time" => {
            let time = time_of_day(schedule["timeOfDay"].as_str()?)?;
            let days = weekdays(schedule);
            let today = zone.timestamp_millis_opt(from).single()?.naive_local().date();
            let first = today.checked_sub_days(Days::new(1))?;
            (0..=8).filter_map(|offset| first.checked_add_days(Days::new(offset))).find_map(|day| {
                if days.as_ref().is_some_and(|days| !days.contains(&u64::from(day.weekday().num_days_from_sunday()))) {
                    return None;
                }
                instant(zone, day.and_time(time)).filter(|at| *at > from)
            })
        }
        _ => None,
    }
}

/// Whether both mean the same times, however they are written.
pub fn same(a: &Value, b: &Value) -> bool {
    a["type"] == b["type"]
        && match a["type"].as_str() {
            Some("interval") => interval(a) == interval(b),
            Some("once") => a["runAt"].as_str().and_then(parse_iso) == b["runAt"].as_str().and_then(parse_iso),
            Some("fixed_time") => {
                let time = |schedule: &Value| schedule["timeOfDay"].as_str().and_then(time_of_day);
                time(a).is_some() && time(a) == time(b) && weekdays(a) == weekdays(b)
            }
            Some(_) => true,
            None => false,
        }
}

/// The occurrence to run now for one due at `due`: itself, or for a time of day missed by too
/// long a later one that is still on time. None when there is none.
pub fn on_time<Z: TimeZone>(schedule: &Value, due: i64, now: i64, zone: &Z) -> Option<i64> {
    if schedule["type"] != "fixed_time" || now - due <= MISSED_GRACE_MS { Some(due) } else { current_slot(schedule, now, zone) }
}

/// The time of day `now` is at most the grace period past, if any.
pub fn current_slot<Z: TimeZone>(schedule: &Value, now: i64, zone: &Z) -> Option<i64> {
    if schedule["type"] != "fixed_time" {
        return None;
    }
    next(schedule, now - MISSED_GRACE_MS - 1, None, zone).filter(|slot| *slot <= now)
}

/// A schedule from the UI, checked and in the form it is stored.
pub fn checked(schedule: &Value) -> Result<Value, String> {
    let mut schedule = schedule.clone();
    let valid = match schedule["type"].as_str() {
        Some("interval") if schedule["everyMs"].as_i64().is_none_or(|every| every < MIN_INTERVAL_MS) => Err("A task runs at most once a minute."),
        Some("interval") => Ok(()),
        Some("fixed_time") if schedule["timeOfDay"].as_str().and_then(time_of_day).is_none() => Err("The time of day must be HH:MM, such as 09:30."),
        Some("fixed_time") => Ok(()),
        Some("once") => match schedule["runAt"].as_str().and_then(parse_iso).and_then(iso_ms) {
            Some(at) => {
                schedule["runAt"] = Value::String(at);
                Ok(())
            }
            None => Err("The run time must be a date and time with an offset."),
        },
        _ => Err("The task has no schedule."),
    };
    valid.map(|()| schedule).map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, NaiveDate};
    use serde_json::json;

    use super::*;

    /// Berlin in 2026: summer time from 29 March 01:00 UTC to 25 October 01:00 UTC.
    #[derive(Clone)]
    struct Berlin;

    impl TimeZone for Berlin {
        type Offset = FixedOffset;

        fn from_offset(_: &FixedOffset) -> Berlin {
            Berlin
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<FixedOffset> {
            self.offset_from_local_datetime(&local.and_time(NaiveTime::MIN))
        }

        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<FixedOffset> {
            let fits = |hours: i32| {
                let offset = FixedOffset::east_opt(hours * 3600).unwrap();
                Some(offset).filter(|offset| self.offset_from_utc_datetime(&(*local - *offset)) == *offset)
            };
            match (fits(2), fits(1)) {
                (Some(first), Some(second)) => LocalResult::Ambiguous(first, second),
                (Some(only), None) | (None, Some(only)) => LocalResult::Single(only),
                (None, None) => LocalResult::None,
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_time(NaiveTime::MIN))
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let change = |month, day| NaiveDate::from_ymd_opt(2026, month, day).unwrap().and_hms_opt(1, 0, 0).unwrap();
            let summer = *utc >= change(3, 29) && *utc < change(10, 25);
            FixedOffset::east_opt(if summer { 7200 } else { 3600 }).unwrap()
        }
    }

    fn after(schedule: &Value, from: &str) -> String {
        next(schedule, parse_iso(from).unwrap(), None, &Berlin).and_then(iso_ms).unwrap_or_default()
    }

    #[test]
    fn a_time_of_day_follows_daylight_saving() {
        let nine = json!({ "type": "fixed_time", "timeOfDay": "09:00" });
        assert_eq!(after(&nine, "2026-03-28T12:00Z"), "2026-03-29T07:00:00.000Z");
        assert_eq!(after(&nine, "2026-10-24T12:00Z"), "2026-10-25T08:00:00.000Z");
        // 02:30 is skipped on 29 March, and comes twice on 25 October but runs once.
        let night = json!({ "type": "fixed_time", "timeOfDay": "2:30" });
        assert_eq!(after(&night, "2026-03-28T12:00Z"), "2026-03-29T01:30:00.000Z");
        assert_eq!(after(&night, "2026-10-24T12:00Z"), "2026-10-25T00:30:00.000Z");
        assert_eq!(after(&night, "2026-10-25T00:30Z"), "2026-10-26T01:30:00.000Z");
    }

    #[test]
    fn weekdays_are_those_of_the_zone() {
        // Monday 00:30 in Berlin is still Sunday in UTC.
        let monday = json!({ "type": "fixed_time", "timeOfDay": "00:30", "weekdays": [1] });
        assert_eq!(after(&monday, "2026-12-20T12:00Z"), "2026-12-20T23:30:00.000Z");
        assert_eq!(after(&monday, "2026-12-20T23:30Z"), "2026-12-27T23:30:00.000Z");
    }

    #[test]
    fn an_interval_keeps_its_cadence_past_missed_occurrences() {
        let every = json!({ "type": "interval", "everyMs": 600_000 });
        assert_eq!(next(&every, 1_000, None, &Utc), Some(601_000));
        assert_eq!(next(&every, 605_000, Some(600_000), &Utc), Some(1_200_000));
        assert_eq!(next(&every, 6_000_000, Some(600_000), &Utc), Some(6_600_000));
        assert_eq!(next(&every, 5_000, Some(600_000), &Utc), Some(600_000));
    }

    #[test]
    fn a_missed_time_of_day_is_skipped_unless_a_later_one_is_on_time() {
        let nine = json!({ "type": "fixed_time", "timeOfDay": "09:00" });
        let at = |text: &str| parse_iso(text).unwrap();
        let due = at("2026-12-20T09:00Z");
        assert_eq!(on_time(&nine, due, at("2026-12-20T09:10Z"), &Utc), Some(due));
        assert_eq!(on_time(&nine, due, at("2026-12-20T09:11Z"), &Utc), None);
        assert_eq!(on_time(&nine, due, at("2026-12-22T09:05Z"), &Utc), Some(at("2026-12-22T09:00Z")));
        // An interval always catches up with one run.
        assert_eq!(on_time(&json!({ "type": "interval", "everyMs": 60_000 }), due, at("2026-12-22T09:05Z"), &Utc), Some(due));
    }

    #[test]
    fn schedules_are_checked_and_compared_by_meaning() {
        for bad in ["2026-11-03T09:00", "2026-13-03T09:00Z", "2026-02-30T09:00Z", "9999-12-31T23:30-01:00", "tomorrow"] {
            assert!(checked(&json!({ "type": "once", "runAt": bad })).is_err(), "{bad}");
        }
        assert_eq!(checked(&json!({ "type": "once", "runAt": "2026-11-03T09:00-08:00" })).unwrap()["runAt"], "2026-11-03T17:00:00.000Z");
        assert!(checked(&json!({ "type": "interval", "everyMs": 59_999 })).is_err());
        assert!(checked(&json!({ "type": "fixed_time", "timeOfDay": "24:00" })).is_err());
        let time = |text: &str, days: Value| json!({ "type": "fixed_time", "timeOfDay": text, "weekdays": days });
        assert!(same(&time("9:00", json!([0, 1, 2, 3, 4, 5, 6])), &time("09:00", json!([]))));
        assert!(!same(&time("9:00", json!([1])), &time("09:00", json!([2]))));
    }
}
