//! Local calendar dates the way the TS computes them with `new Date('YYYY-MM-DDT00:00:00')`.

use chrono::{Datelike, Days, NaiveDate};

/// `new Date('${date}T00:00:00')`: V8 takes month 1-12 and day 1-31, letting an overlong day roll
/// into the next month (`2026-02-30` is 2 March); anything else is an Invalid Date (`None`).
pub fn parse(date: &str) -> Option<NaiveDate> {
    let mut parts = date.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, 1)?.checked_add_days(Days::new(day - 1))
}

/// `isoDate(date)`; an Invalid Date prints `NaN-NaN-NaN`.
pub fn iso(date: Option<NaiveDate>) -> String {
    date.map_or_else(|| "NaN-NaN-NaN".into(), |d| d.format("%Y-%m-%d").to_string())
}

pub fn today() -> String {
    chrono::Local::now().date_naive().format("%Y-%m-%d").to_string()
}

pub fn add_days(date: &str, days: i64) -> String {
    iso(parse(date).and_then(|d| {
        if days >= 0 {
            d.checked_add_days(Days::new(days as u64))
        } else {
            d.checked_sub_days(Days::new(days.unsigned_abs()))
        }
    }))
}

/// Monday..Sunday of the ISO week holding `date`, and its week number (`None` = NaN).
pub fn iso_week(date: &str) -> (String, String, Option<u32>) {
    let Some(day) = parse(date) else {
        return (iso(None), iso(None), None);
    };
    let monday = day - Days::new(u64::from(day.weekday().num_days_from_monday()));
    let sunday = monday + Days::new(6);
    (iso(Some(monday)), iso(Some(sunday)), Some(monday.iso_week().week()))
}

/// Every day from `start` through `end` (string comparison, as the TS loop does).
pub fn days_between(start: &str, end: &str) -> Vec<String> {
    let mut days = Vec::new();
    let mut day = parse(start);
    while let Some(current) = day {
        let text = iso(Some(current));
        if text.as_str() > end {
            break;
        }
        days.push(text);
        day = current.succ_opt();
    }
    days
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_js_dates() {
        // Expectations from Node: isoWeek / addDays in pms-reports.ts and pms-linked-task.ts.
        assert_eq!(iso_week("2026-12-19"), ("2026-12-14".into(), "2026-12-20".into(), Some(51)));
        assert_eq!(iso_week("2027-01-01"), ("2026-12-28".into(), "2027-01-03".into(), Some(53)));
        assert_eq!(iso_week("2026-01-01"), ("2025-12-29".into(), "2026-01-04".into(), Some(1)));
        assert_eq!(iso_week("2026-13-01"), ("NaN-NaN-NaN".into(), "NaN-NaN-NaN".into(), None));
        assert_eq!(add_days("2026-12-31", 1), "2027-01-01");
        assert_eq!(add_days("2026-02-30", 0), "2026-03-02");
        assert_eq!(days_between("2026-02-27", "2026-03-01"), ["2026-02-27", "2026-02-28", "2026-03-01"]);
        assert!(days_between("2026-02-30", "2026-02-30").is_empty());
    }
}
