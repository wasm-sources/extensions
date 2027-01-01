use std::fmt::Write as _;

use chrono::{DateTime, Local, TimeZone};
use ext_common::api::{SManga, SourceError, UpdateStrategy};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
pub(crate) struct Archive {
    pub download: String,
    pub posted: i64,
    pub title: String,
}

#[derive(Deserialize)]
pub(crate) struct ArchiveResponse {
    pub archives: Vec<LongArchive>,
    #[serde(rename = "has_next")]
    pub has_next: bool,
}

#[derive(Deserialize)]
pub(crate) struct LongArchive {
    thumbnail: String,
    title: String,
    pub id: i32,
    posted: Option<i64>,
    #[serde(rename = "public_date")]
    public_date: Option<i64>,
    filecount: i32,
    filesize: f64,
    tags: Vec<String>,
    #[serde(rename = "title_jpn")]
    title_jpn: Option<String>,
    uploader: Option<String>,
}

impl LongArchive {
    #[must_use]
    #[expect(clippy::too_many_lines, reason = "builds full archive details")]
    pub(crate) fn to_manga(&self, lang: &str) -> SManga {
        let groups = filter_tags("group", &[], &self.tags);
        let artists = filter_tags("artist", &[], &self.tags);
        let publishers = filter_tags("publisher", &[], &self.tags);
        let characters = filter_tags("character", &[], &self.tags);
        let male = filter_tags("male", &[], &self.tags);
        let female = filter_tags("female", &[], &self.tags);
        let others = filter_tags(
            "",
            &["female", "male", "artist", "publisher", "group", "parody"],
            &self.tags,
        );
        let parodies = filter_tags("parody", &[], &self.tags);
        let mut appended = false;

        let mut description = String::new();
        let _formatted = writeln!(
            description,
            "Uploader: {}",
            self.uploader
                .as_deref()
                .filter(|uploader| !uploader.is_empty())
                .unwrap_or("Anonymous")
        );
        if let Some(publishers) = publishers.as_deref() {
            let _formatted = writeln!(description, "Publishers: {publishers}");
        }
        description.push('\n');

        if let Some(parodies) = parodies.as_deref() {
            let _formatted = writeln!(description, "Parodies: {parodies}");
            appended = true;
        }
        if let Some(characters) = characters.as_deref() {
            let _formatted = writeln!(description, "Characters: {characters}");
            appended = true;
        }
        if appended {
            description.push('\n');
        }
        for (label, value) in [
            ("Male tags: ", male.as_deref()),
            ("Female tags: ", female.as_deref()),
            ("Other tags: ", others.as_deref()),
        ] {
            if let Some(value) = value {
                let _formatted = writeln!(description, "{label}{value}\n");
            }
        }
        if let Some(title) = self.title_jpn.as_deref().filter(|title| !title.is_empty()) {
            let _formatted = writeln!(description, "Japanese Title: {title}");
        }
        let _formatted = writeln!(description, "Pages: {}", self.filecount);
        let _formatted = writeln!(description, "File Size: {}", readable_size(self.filesize));
        if let Some(date) = self.public_date.and_then(format_date) {
            let _formatted = writeln!(description, "Public Date: {date}");
        }
        if let Some(date) = self.posted.and_then(format_date) {
            let _formatted = writeln!(description, "Posted: {date}");
        }

        let mut extra_info = vec![ext_common::api::ExtraInfo {
            label: "Uploader".to_owned(),
            value: self
                .uploader
                .as_deref()
                .filter(|uploader| !uploader.is_empty())
                .unwrap_or("Anonymous")
                .to_owned(),
        }];
        if let Some(value) = publishers {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Publishers".to_owned(),
                value,
            });
        }
        if let Some(value) = parodies {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Parodies".to_owned(),
                value,
            });
        }
        if let Some(value) = characters {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Characters".to_owned(),
                value,
            });
        }
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Pages".to_owned(),
            value: self.filecount.to_string(),
        });
        extra_info.push(ext_common::api::ExtraInfo {
            label: "File Size".to_owned(),
            value: readable_size(self.filesize),
        });
        if let Some(value) = self.public_date.and_then(format_date) {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Public Date".to_owned(),
                value,
            });
        }
        if let Some(value) = self.posted.and_then(format_date) {
            extra_info.push(ext_common::api::ExtraInfo {
                label: "Posted".to_owned(),
                value,
            });
        }
        let language = if lang == "all" {
            ext_common::metadata::to_manga_language(
                self.tags
                    .iter()
                    .filter_map(|tag| tag.strip_prefix("language:"))
                    .filter_map(language_tag),
            )
        } else {
            None
        };
        SManga {
            url: self.id.to_string(),
            title: Some(self.title.clone()),
            thumbnail_url: Some(self.thumbnail.clone()),
            author: groups.or_else(|| artists.clone()),
            artist: artists,
            genre: Some(join_not_null([male, female, others])),
            description: Some(description),
            alt_titles: self
                .title_jpn
                .as_ref()
                .filter(|title| !title.is_empty())
                .cloned()
                .into_iter()
                .collect(),
            extra_info,
            language,
            status: 2,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ImageRequest {
    pub url: String,
    pub name: String,
    pub offset: u64,
    #[serde(rename = "compressedSize")]
    pub compressed_size: u64,
    pub method: u16,
}

impl ImageRequest {
    pub(crate) fn to_json(&self) -> Result<String, SourceError> {
        serde_json::to_string(self).map_err(|error| SourceError::Other(error.to_string()))
    }
}

pub(crate) fn filter_tags(include: &str, exclude: &[&str], tags: &[String]) -> Option<String> {
    let included: Vec<String> = tags
        .iter()
        .filter(|tag| {
            tag.starts_with(&format!("{include}:"))
                && exclude
                    .iter()
                    .all(|substring| !tag.starts_with(&format!("{substring}:")))
        })
        .map(|tag| {
            let value = tag.split_once(':').map_or("", |(_, value)| value);
            let spaced = value.replace('_', " ");
            spaced
                .split(' ')
                .map(titlecase_first)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let joined = included.join(", ");
    (!joined.trim().is_empty()).then_some(joined)
}

fn titlecase_first(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let titlecased: String = first.to_uppercase().collect();
    format!("{titlecased}{}", chars.as_str())
}

fn readable_size(bytes: f64) -> String {
    if bytes >= 300.0 * 1000.0 * 1000.0 {
        format!("{} GB", decimal(bytes / (1000.0 * 1000.0 * 1000.0)))
    } else if bytes >= 100.0 * 1000.0 {
        format!("{} MB", decimal(bytes / (1000.0 * 1000.0)))
    } else if bytes >= 1000.0 {
        format!("{} kB", decimal(bytes / 1000.0))
    } else {
        format!("{} B", kotlin_double(bytes))
    }
}

fn decimal(value: f64) -> String {
    format!("{value:.2}").replace('.', ",")
}

fn kotlin_double(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.1}")
    } else {
        format!("{value}")
    }
}

fn join_not_null<const N: usize>(values: [Option<String>; N]) -> String {
    values.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

fn format_date(seconds: i64) -> Option<String> {
    let date_time = Local.timestamp_opt(seconds, 0).single()?;
    Some(format!(
        "{} ({})",
        date_time.format("%A, %-d %b %Y %H:%M"),
        zone_name(&date_time)
    ))
}

fn zone_name(date_time: &DateTime<Local>) -> String {
    zone_name_for_offset(date_time.offset().local_minus_utc())
}

fn zone_name_for_offset(offset_seconds: i32) -> String {
    const WIB_OFFSET_SECONDS: i32 = 7 * 60 * 60;
    if offset_seconds == WIB_OFFSET_SECONDS {
        "WIB".to_owned()
    } else {
        let hours = offset_seconds / 3600;
        let minutes = offset_seconds.abs() / 60 % 60;
        format!("{hours:+03}:{minutes:02}")
    }
}

fn language_tag(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "english" => Some("en"),
        "japanese" => Some("ja"),
        "chinese" => Some("zh"),
        "korean" => Some("ko"),
        "spanish" => Some("es"),
        "french" => Some("fr"),
        "german" => Some("de"),
        "italian" => Some("it"),
        "portuguese" => Some("pt"),
        "russian" => Some("ru"),
        "indonesian" => Some("id"),
        "thai" => Some("th"),
        "vietnamese" => Some("vi"),
        "arabic" => Some("ar"),
        "turkish" => Some("tr"),
        "polish" => Some("pl"),
        "dutch" => Some("nl"),
        "tagalog" | "filipino" => Some("fil"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_use_comma_decimals_like_the_original_locale() {
        assert_eq!(readable_size(61_106_621.0), "61,11 MB");
        assert_eq!(readable_size(15_846_718.0), "15,85 MB");
        assert_eq!(readable_size(1_500.0), "1,50 kB");
        assert_eq!(readable_size(999.0), "999.0 B");
        assert_eq!(readable_size(300_000_000.0), "0,30 GB");
    }

    #[test]
    fn tags_are_title_cased_and_underscores_become_spaces() {
        let tags = vec![
            "male:sole_male".to_owned(),
            "female:big_breasts".to_owned(),
            "artist:richard_bahman".to_owned(),
        ];
        assert_eq!(
            filter_tags("male", &[], &tags).as_deref(),
            Some("Sole Male")
        );
        assert_eq!(
            filter_tags("artist", &[], &tags).as_deref(),
            Some("Richard Bahman")
        );
        assert_eq!(filter_tags("publisher", &[], &tags), None);
        assert_eq!(filter_tags("", &[], &tags), None);
    }

    #[test]
    fn excluded_prefixes_are_skipped() {
        let tags = vec!["female:x".to_owned(), "other:y".to_owned()];
        assert_eq!(
            filter_tags("female", &["male"], &tags).as_deref(),
            Some("X")
        );
    }

    #[test]
    fn zone_names_fall_back_to_the_offset() {
        assert_eq!(zone_name_for_offset(7 * 60 * 60), "WIB");
        assert_eq!(zone_name_for_offset(0), "+00:00");
        assert_eq!(zone_name_for_offset(-3 * 60 * 60), "-03:00");
    }

    #[test]
    fn dates_are_formatted_like_java_patterns() {
        let text = format_date(1_673_785_923).unwrap();
        assert!(text.contains(", "));
        assert!(text.contains("Jan 2023 "));
        assert!(text.ends_with(')'));
        assert!(format_date(0).unwrap().contains("1970"));
    }
}
