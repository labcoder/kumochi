//! Convert UTC instants using the Windows time zone's historical daylight-saving rules.

use time::{Date, Month, PrimitiveDateTime, Time, UtcDateTime};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation,
    SystemTimeToTzSpecificLocalTimeEx, TIME_ZONE_ID_INVALID,
};

const SYSTEM_YEARS: std::ops::RangeInclusive<u16> = 1601..=30_827;

pub(super) fn local_date(utc: UtcDateTime) -> Option<Date> {
    date_in_zone(utc, &zone()?)
}

/// The civil date and time of day here at `utc`, to the minute.
pub(super) fn local_time(utc: UtcDateTime) -> Option<PrimitiveDateTime> {
    time_in_zone(utc, &zone()?)
}

fn zone() -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
    let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: the output points to writable storage for one complete zone record.
    let read = unsafe { GetDynamicTimeZoneInformation(&raw mut zone) };
    (read != TIME_ZONE_ID_INVALID).then_some(zone)
}

fn date_in_zone(utc: UtcDateTime, zone: &DYNAMIC_TIME_ZONE_INFORMATION) -> Option<Date> {
    time_in_zone(utc, zone).map(PrimitiveDateTime::date)
}

fn time_in_zone(
    utc: UtcDateTime,
    zone: &DYNAMIC_TIME_ZONE_INFORMATION,
) -> Option<PrimitiveDateTime> {
    let year = u16::try_from(utc.year()).ok()?;
    if !SYSTEM_YEARS.contains(&year) {
        return None;
    }
    let input = SYSTEMTIME {
        wYear: year,
        wMonth: u16::from(u8::from(utc.month())),
        wDay: u16::from(utc.day()),
        wHour: u16::from(utc.hour()),
        wMinute: u16::from(utc.minute()),
        wSecond: u16::from(utc.second()),
        wMilliseconds: utc.millisecond(),
        ..SYSTEMTIME::default()
    };
    let mut local = SYSTEMTIME::default();
    // SAFETY: both inputs live through the synchronous call; the output is separate writable storage.
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(zone), &raw const input, &raw mut local) }
        .ok()?;
    if !SYSTEM_YEARS.contains(&local.wYear) {
        return None;
    }
    let date = Date::from_calendar_date(
        i32::from(local.wYear),
        Month::try_from(u8::try_from(local.wMonth).ok()?).ok()?,
        u8::try_from(local.wDay).ok()?,
    )
    .ok()?;
    let hour = u8::try_from(local.wHour).ok()?;
    let minute = u8::try_from(local.wMinute).ok()?;
    Some(PrimitiveDateTime::new(
        date,
        Time::from_hms(hour, minute, 0).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use time::macros::{date, utc_datetime};
    use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows::Win32::System::Time::EnumDynamicTimeZoneInformation;

    use super::*;

    fn installed_zone(key: &str) -> DYNAMIC_TIME_ZONE_INFORMATION {
        for index in 0.. {
            let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
            // SAFETY: enumeration writes one zone record to the supplied storage.
            let status = unsafe { EnumDynamicTimeZoneInformation(index, &raw mut zone) };
            assert_ne!(status, ERROR_NO_MORE_ITEMS.0, "missing Windows zone {key}");
            assert_eq!(status, ERROR_SUCCESS.0);
            if zone
                .TimeZoneKeyName
                .iter()
                .copied()
                .take_while(|ch| *ch != 0)
                .eq(key.encode_utf16())
            {
                return zone;
            }
        }
        unreachable!("enumeration returns ERROR_NO_MORE_ITEMS");
    }

    #[test]
    fn pacific_uses_the_march_rules_in_effect_before_and_after_2007() {
        let pacific = installed_zone("Pacific Standard Time");
        assert_eq!(
            date_in_zone(utc_datetime!(2006-03-20 07:30), &pacific),
            Some(date!(2006 - 03 - 19))
        );
        assert_eq!(
            date_in_zone(utc_datetime!(2008-03-20 07:30), &pacific),
            Some(date!(2008 - 03 - 20))
        );
        assert_eq!(
            date_in_zone(utc_datetime!(1600-12-31 12:00), &pacific),
            None
        );
    }

    #[test]
    fn international_date_line_uses_the_next_local_year() {
        let islands = installed_zone("Line Islands Standard Time");
        assert_eq!(
            date_in_zone(utc_datetime!(2006-12-31 12:00), &islands),
            Some(date!(2007 - 01 - 01))
        );
    }
}
