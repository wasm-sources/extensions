use chrono::DateTime;
use ext_common::api::{SChapter, SManga};
use serde::Deserialize;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

#[derive(Debug, Deserialize)]
pub(crate) struct Results {
    offset: i32,
    limit: i32,
    #[serde(rename = "results")]
    pub items: Vec<Manga>,
    total: i32,
}

impl Results {
    #[must_use]
    pub(crate) fn has_next(&self) -> bool {
        let len = i64::try_from(self.items.len()).unwrap_or(i64::MAX);
        i64::from(self.total) > len + i64::from(self.offset) * i64::from(self.limit)
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct Manga {
    pub title: String,
    pub description: String,
    pub author: String,
    pub artist: String,
    pub status: String,
    pub id: String,
    version: i32,
}

impl Manga {
    #[must_use]
    pub(crate) fn cover(&self) -> String {
        format!("/media/{}/cover.jpg?version={}", self.id, self.version)
    }

    #[must_use]
    pub(crate) fn into_smanga(self, api_url: &str) -> SManga {
        let cover = self.cover();
        let status = match self.status.as_str() {
            "ongoing" | "hiatus" => STATUS_ONGOING,
            "completed" | "cancelled" => STATUS_COMPLETED,
            _ => STATUS_UNKNOWN,
        };
        SManga {
            url: self.id,
            title: Some(self.title),
            artist: Some(self.artist),
            author: Some(self.author),
            description: Some(self.description),
            thumbnail_url: Some(format!("{api_url}{cover}")),
            status,
            ..SManga::default()
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Chapter {
    name: String,
    volume: Option<i32>,
    pub number: f32,
    pub scan_group: String,
    id: String,
    version: i32,
    length: i32,
    upload_time: String,
}

impl Chapter {
    #[must_use]
    pub(crate) fn title(&self) -> String {
        let mut out = String::new();
        if let Some(volume) = self.volume {
            out.push_str("Vol ");
            out.push_str(&volume.to_string());
            out.push(' ');
        }
        out.push_str("Chapter ");
        out.push_str(&format_chapter_number(self.number));
        if !self.name.is_empty() {
            out.push_str(" - ");
            out.push_str(&self.name);
        }
        out
    }

    #[must_use]
    pub(crate) fn timestamp(&self) -> i64 {
        DateTime::parse_from_rfc3339(&self.upload_time).map_or(0, |dt| dt.timestamp_millis())
    }

    #[must_use]
    pub(crate) fn parts(&self) -> String {
        format!("/{}|{}|{}", self.id, self.version, self.length)
    }

    #[must_use]
    pub(crate) fn into_schapter(self, manga_url: &str) -> SChapter {
        let name = self.title();
        let url = format!("{manga_url}{}", self.parts());
        let date_upload = self.timestamp();
        SChapter {
            url,
            name,
            date_upload,
            chapter_number: self.number,
            scanlator: Some(self.scan_group),
            ..SChapter::default()
        }
    }
}

#[must_use]
pub(crate) fn format_chapter_number(number: f32) -> String {
    let raw = number.to_string();
    if !number.is_finite() {
        return raw;
    }
    let (negative, unsigned) = raw
        .strip_prefix('-')
        .map_or((false, raw.as_str()), |rest| (true, rest));
    let (int_part, frac_part) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let sign = if negative { "-" } else { "" };

    if frac_part.len() <= 2 {
        let trimmed = frac_part.trim_end_matches('0');
        return if trimmed.is_empty() {
            if int_part == "0" {
                "0".to_owned()
            } else {
                format!("{sign}{int_part}")
            }
        } else {
            format!("{sign}{int_part}.{trimmed}")
        };
    }

    let frac_bytes = frac_part.as_bytes();
    let &[d1, d2, d3, ref rest @ ..] = frac_bytes else {
        return number.to_string();
    };
    let rest_nonzero = rest.iter().any(|&b| b != b'0');
    let round_up = d3 > b'5' || (d3 == b'5' && (rest_nonzero || (d2 - b'0') % 2 == 1));

    let mut digits: Vec<u8> = int_part.bytes().chain([d1, d2]).collect();
    if round_up {
        let mut carry = true;
        for byte in digits.iter_mut().rev() {
            if !carry {
                break;
            }
            if *byte == b'9' {
                *byte = b'0';
            } else {
                *byte += 1;
                carry = false;
            }
        }
        if carry {
            digits.insert(0, b'1');
        }
    }

    let split = digits.len() - 2;
    let (whole, frac) = digits.split_at(split);
    let whole = std::str::from_utf8(whole).unwrap_or("0");
    let frac = std::str::from_utf8(frac)
        .unwrap_or("")
        .trim_end_matches('0');
    if frac.is_empty() {
        if whole == "0" {
            "0".to_owned()
        } else {
            format!("{sign}{whole}")
        }
    } else {
        format!("{sign}{whole}.{frac}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_chapter_numbers_like_bigdecimal_half_even() {
        assert_eq!(format_chapter_number(12.0), "12");
        assert_eq!(format_chapter_number(12.5), "12.5");
        assert_eq!(format_chapter_number(12.25), "12.25");
        assert_eq!(format_chapter_number(12.345), "12.34");
        assert_eq!(format_chapter_number(12.355), "12.36");
        assert_eq!(format_chapter_number(12.3451), "12.35");
        assert_eq!(format_chapter_number(0.0), "0");
        assert_eq!(format_chapter_number(-0.001), "0");
        assert_eq!(format_chapter_number(9.999), "10");
        assert_eq!(format_chapter_number(-1.5), "-1.5");
    }

    #[test]
    fn builds_chapter_title_with_optional_volume_and_name() {
        let ch = Chapter {
            name: "Intro".to_owned(),
            volume: Some(2),
            number: 1.5,
            scan_group: "Scans".to_owned(),
            id: "cid".to_owned(),
            version: 1,
            length: 10,
            upload_time: "2024-02-06T12:32:17.939540+00:00".to_owned(),
        };
        assert_eq!(ch.title(), "Vol 2 Chapter 1.5 - Intro");
        assert_eq!(ch.timestamp(), 1_707_222_737_939);
        assert_eq!(ch.parts(), "/cid|1|10");

        let bare = Chapter {
            name: String::new(),
            volume: None,
            number: 24.0,
            scan_group: String::new(),
            id: "cid".to_owned(),
            version: 2,
            length: 5,
            upload_time: "not-a-date".to_owned(),
        };
        assert_eq!(bare.title(), "Chapter 24");
        assert_eq!(bare.timestamp(), 0);
    }

    #[test]
    fn results_has_next_matches_kotlin_formula() {
        let res = Results {
            offset: 0,
            limit: 10,
            items: Vec::new(),
            total: 5,
        };
        assert!(res.has_next());

        let done = Results {
            offset: 10,
            limit: 10,
            items: Vec::new(),
            total: 5,
        };
        assert!(!done.has_next());
    }
}
