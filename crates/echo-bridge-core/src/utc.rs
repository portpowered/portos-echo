//! UTC calendar parts of a wall time, and the timestamp format the endpoint and media names use.
use crate::Error;

/// `YYYY-MM-DDTHH:MM:SSZ`.
/// # Errors
/// [`Error::Input`] outside years 0 to 9999.
pub fn endpoint_timestamp(now: std::time::SystemTime) -> Result<String, Error> {
    let (days, time) = utc_parts(now)?;
    let (year, month, day) = calendar(days);
    Ok(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    ))
}

/// Days since the Unix epoch and the second of that day.
/// # Errors
/// [`Error::Input`] outside years 0 to 9999.
pub fn utc_parts(now: std::time::SystemTime) -> Result<(i64, i64), Error> {
    let seconds = match now.duration_since(std::time::UNIX_EPOCH) {
        Ok(value) => i64::try_from(value.as_secs()).map_err(|_| Error::Input)?,
        Err(value) => {
            let value = value.duration();
            -i64::try_from(value.as_secs()).map_err(|_| Error::Input)? - i64::from(value.subsec_nanos() != 0)
        }
    };
    if !(-62_167_219_200..=253_402_300_799).contains(&seconds) {
        return Err(Error::Input);
    }
    Ok((seconds.div_euclid(86_400), seconds.rem_euclid(86_400)))
}

/// Year, month and day of a day since the Unix epoch.
// March-based Gregorian eras: each 400-year era contains exactly 146097 days.
#[must_use]
pub fn calendar(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = march_month + if march_month < 10 { 3 } else { -9 };
    (year + i64::from(month <= 2), month, day)
}

/// `[<label> context: YYYY-MM-DD Weekday HH:MM:SS UTC+00:00; <zone>]`: the time snapshot the models
/// are told. Std has no portable local-zone discovery, so the operator's zone is named, not applied.
/// # Errors
/// [`Error::Input`] outside years 0 to 9999.
pub fn time_context(label: &str, now: std::time::SystemTime, zone: Option<&str>) -> Result<String, Error> {
    let (days, time) = utc_parts(now)?;
    let (year, month, day) = calendar(days);
    let weekday = match (days + 4).rem_euclid(7) {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    };
    let zone = zone.map_or_else(
        || "local offset unavailable".into(),
        |zone| format!("operator time zone: {zone}; answer time questions in {zone}"),
    );
    Ok(format!(
        "[{label} context: {year:04}-{month:02}-{day:02} {weekday} {:02}:{:02}:{:02} UTC+00:00; {zone}]",
        time / 3600,
        time / 60 % 60,
        time % 60
    ))
}
