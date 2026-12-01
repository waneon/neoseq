//! Resolving relative date operands against the request's local date.

use super::grammar::{PlanRelativeDate, RelativeDateUnit};
use super::invalid_plan;
use crate::QueryError;
use domain::LocalDate;

pub(crate) fn resolve_relative_date(
    relative: PlanRelativeDate,
    today: &LocalDate,
) -> Result<String, QueryError> {
    let (year, month, day) = parse_date(today.as_str())?;
    match relative.unit {
        RelativeDateUnit::Day => {
            format_date_from_days(days_from_civil(year, month, day) + i64::from(relative.offset))
        }
        RelativeDateUnit::Week => {
            let days = days_from_civil(year, month, day);
            let weekday_from_monday = (days + 3).rem_euclid(7);
            format_date_from_days(days - weekday_from_monday + i64::from(relative.offset) * 7)
        }
        RelativeDateUnit::Month => {
            let month_index = i64::from(year) * 12 + i64::from(month - 1);
            let shifted = month_index + i64::from(relative.offset);
            let year = shifted.div_euclid(12);
            let month = shifted.rem_euclid(12) + 1;
            if !(1..=9_999).contains(&year) {
                return Err(invalid_plan("relative date is outside the supported range"));
            }
            Ok(format!("{year:04}-{month:02}-01"))
        }
    }
}

pub(crate) fn parse_date(value: &str) -> Result<(i32, u32, u32), QueryError> {
    let date = LocalDate::new(value.to_owned()).map_err(|error| invalid_plan(error.to_string()))?;
    let value = date.as_str();
    Ok((
        value[0..4]
            .parse()
            .map_err(|error| invalid_plan(format!("invalid year: {error}")))?,
        value[5..7]
            .parse()
            .map_err(|error| invalid_plan(format!("invalid month: {error}")))?,
        value[8..10]
            .parse()
            .map_err(|error| invalid_plan(format!("invalid day: {error}")))?,
    ))
}

// Proleptic Gregorian conversion, with 1970-01-01 as day zero.
pub(crate) fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let adjusted_year = i64::from(year) - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = i64::from(month) + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub(crate) fn format_date_from_days(days: i64) -> Result<String, QueryError> {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    if !(1..=9_999).contains(&year) {
        return Err(invalid_plan("relative date is outside the supported range"));
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates_match_calendar_boundaries() {
        let today = LocalDate::new("2026-09-04").unwrap();
        assert_eq!(
            resolve_relative_date(
                PlanRelativeDate {
                    unit: RelativeDateUnit::Day,
                    offset: -5,
                },
                &today,
            )
            .unwrap(),
            "2026-08-30"
        );
        assert_eq!(
            resolve_relative_date(
                PlanRelativeDate {
                    unit: RelativeDateUnit::Week,
                    offset: 0,
                },
                &today,
            )
            .unwrap(),
            "2026-08-31"
        );
        assert_eq!(
            resolve_relative_date(
                PlanRelativeDate {
                    unit: RelativeDateUnit::Month,
                    offset: -9,
                },
                &today,
            )
            .unwrap(),
            "2025-12-01"
        );
    }
}
