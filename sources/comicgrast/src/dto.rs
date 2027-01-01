use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Tokyo;
use serde::Deserialize;

#[derive(Deserialize)]
pub(crate) struct ComicData {
    #[serde(rename = "serial_comic_id")]
    pub serial_comic_id: i32,
    #[serde(rename = "story_number")]
    pub story_number: i32,
}

#[derive(Deserialize)]
pub(crate) struct ComicPage {
    pub name: String,
    pub seed: String,
    pub size: i32,
}

pub(crate) fn parse_chapter_date(text: &str) -> i64 {
    NaiveDate::parse_from_str(text, "%Y/%m/%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|local| Tokyo.from_local_datetime(&local).single())
        .map_or(0, |instant| instant.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_dates_are_midnight_in_tokyo() {
        assert_eq!(
            parse_chapter_date("1970/01/02"),
            1_000 * 60 * 60 * 24 - 9 * 60 * 60 * 1000
        );
        assert_eq!(parse_chapter_date("not a date"), 0);
    }
}
