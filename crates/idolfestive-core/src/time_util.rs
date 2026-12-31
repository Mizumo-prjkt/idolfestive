use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Timelike};
use chrono_tz::Tz;

fn at_local_hms(dt: DateTime<Tz>, hour: u32, min: u32, sec: u32) -> DateTime<Tz> {
    let naive = dt
        .date_naive()
        .and_time(NaiveTime::from_hms_opt(hour, min, sec).unwrap());
    dt.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or(dt)
}

pub fn begin_of_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    at_local_hms(dt, 0, 0, 0)
}

pub fn begin_of_next_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    let next_date = dt.date_naive() + Duration::days(1);
    let naive = next_date.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
    dt.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(|| dt + Duration::days(1))
}

pub fn begin_of_next_half_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    let noon = at_local_hms(dt, 12, 0, 0);
    if noon > dt {
        noon
    } else {
        begin_of_next_day(dt)
    }
}

pub fn begin_of_current_half_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    let noon = at_local_hms(dt, 12, 0, 0);
    if noon > dt {
        begin_of_day(dt)
    } else {
        noon
    }
}

pub fn next_mid_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    let noon = at_local_hms(dt, 12, 0, 0);
    if noon > dt {
        noon
    } else {
        let next_date = dt.date_naive() + Duration::days(1);
        let naive = next_date.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap());
        dt.timezone()
            .from_local_datetime(&naive)
            .earliest()
            .unwrap_or_else(|| noon + Duration::days(1))
    }
}

pub fn current_mid_day(dt: DateTime<Tz>) -> DateTime<Tz> {
    let noon = at_local_hms(dt, 12, 0, 0);
    if noon > dt {
        let prev_date = dt.date_naive() - Duration::days(1);
        let naive = prev_date.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap());
        dt.timezone()
            .from_local_datetime(&naive)
            .earliest()
            .unwrap_or_else(|| noon - Duration::days(1))
    } else {
        noon
    }
}

pub fn start_of_next_week(dt: DateTime<Tz>) -> DateTime<Tz> {
    let weekday_sun0 = dt.weekday().num_days_from_sunday() as i64;
    let added = if weekday_sun0 == 0 {
        1
    } else {
        8 - weekday_sun0
    };
    let next_date = dt.date_naive() + Duration::days(added);
    let naive = next_date.and_time(NaiveTime::from_hms_opt(0, 0, 0).unwrap());
    dt.timezone()
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(|| dt + Duration::days(added))
}

pub fn seconds_since_midnight(dt: DateTime<Tz>) -> i32 {
    dt.num_seconds_from_midnight() as i32
}
