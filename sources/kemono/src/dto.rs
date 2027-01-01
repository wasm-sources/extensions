use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeZone, Utc};
use ext_common::api::ExtraInfo;
use ext_common::api::{SChapter, SManga, UpdateStrategy};
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::PROMPT;
use ext_common::markdown::MarkdownDescription;

pub(crate) const POST_DATE_ADDED: &str = "added";
pub(crate) const POST_DATE_PUBLISHED: &str = "published";
pub(crate) const POST_DATE_EDITED: &str = "edited";

const JST_OFFSET_SECS: i32 = 9 * 3600;
const VALID_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "gif", "jpeg", "webp"];

static POSTGRES_ARRAY_ELEMENT_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?:^|,)\s*(?:"((?:[^"\\]|\\.)*)"\s*|([^,]*))"#).ok());
static POSTGRES_ESCAPE_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\\(.)").ok());

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoFavoritesDto {
    pub id: String,
    pub service: String,
    pub faved_seq: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoCreatorDto {
    pub id: String,
    pub name: String,
    pub service: String,
    #[serde(default)]
    pub public_id: Option<String>,
    #[serde(default)]
    indexed: Option<Value>,
    #[serde(default)]
    updated: Option<Value>,
    #[serde(default = "default_favorited")]
    pub favorited: i32,
}

const fn default_favorited() -> i32 {
    -1
}

impl KemonoCreatorDto {
    #[must_use]
    pub(crate) fn indexed_date(&self) -> i64 {
        value_to_epoch_millis(self.indexed.as_ref())
    }

    #[must_use]
    pub(crate) fn updated_date(&self) -> i64 {
        value_to_epoch_millis(self.updated.as_ref())
    }

    #[must_use]
    pub(crate) fn to_smanga(&self, icon_url: &str) -> SManga {
        SManga {
            url: format!("/{}/user/{}", self.service, self.id),
            title: Some(self.name.clone()),
            author: Some(service_name(&self.service)),
            thumbnail_url: Some(format!("{icon_url}/icons/{}/{}", self.service, self.id)),
            description: Some(PROMPT.to_owned()),
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_detailed_smanga(
        &self,
        base_url: &str,
        icon_url: &str,
        tags: &[KemonoTagDto],
        announcements: &[KemonoAnnouncementDto],
        links: &[Self],
    ) -> SManga {
        let mut manga = self.to_smanga(icon_url);
        let mut sorted_tags: Vec<&KemonoTagDto> = tags.iter().collect();
        sorted_tags.sort_by_key(|a| std::cmp::Reverse(a.post_count));
        let mut seen = HashSet::new();
        let genre_list: Vec<&str> = sorted_tags
            .into_iter()
            .map(|t| t.tag.trim())
            .filter(|t| !t.is_empty() && seen.insert((*t).to_owned()))
            .collect();
        if !genre_list.is_empty() {
            manga.genre = Some(genre_list.join(", "));
        }

        let mut md = MarkdownDescription::default();
        let svc = service_name(&self.service);
        md.field("Service", Some(&svc));
        let handle = self
            .public_id
            .as_deref()
            .filter(|id| !id.eq_ignore_ascii_case(&self.name));
        md.field("Handle", handle);
        let mut extra_info = vec![ExtraInfo {
            label: "Service".to_owned(),
            value: svc,
        }];
        if let Some(h) = handle.map(str::trim).filter(|h| !h.is_empty()) {
            extra_info.push(ExtraInfo {
                label: "Handle".to_owned(),
                value: h.to_owned(),
            });
        }
        manga.extra_info = extra_info;

        let link_pairs: Vec<(String, String)> = links
            .iter()
            .map(|l| {
                (
                    format!("{} ({})", l.name, service_name(&l.service)),
                    format!("{base_url}/{}/user/{}", l.service, l.id),
                )
            })
            .collect();
        md.links(&link_pairs, "Linked Accounts");

        let latest_announcement = announcements.iter().fold(
            None,
            |best: Option<&KemonoAnnouncementDto>, item| match best {
                Some(current) if current.added_date() >= item.added_date() => Some(current),
                _ => Some(item),
            },
        );
        if let Some(announcement) = latest_announcement {
            md.separator();
            md.description_html(&announcement.content, base_url, true);
        }
        md.separator();
        md.description_text(PROMPT);
        manga.description = md.build();
        manga
    }
}

#[must_use]
pub(crate) fn service_name(service: &str) -> String {
    match service {
        "fanbox" => "Pixiv Fanbox".to_owned(),
        "subscribestar" => "SubscribeStar".to_owned(),
        "dlsite" => "DLsite".to_owned(),
        "onlyfans" => "OnlyFans".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoTagDto {
    pub tag: String,
    #[serde(default)]
    pub post_count: i32,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoAnnouncementDto {
    pub content: String,
    #[serde(default)]
    added: Option<String>,
}

impl KemonoAnnouncementDto {
    #[must_use]
    pub(crate) fn added_date(&self) -> i64 {
        parse_kemono_date(self.added.as_deref(), 0)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoFancardDto {
    pub hash: String,
    pub ext: String,
    #[serde(default)]
    added: Option<String>,
}

impl KemonoFancardDto {
    #[must_use]
    pub(crate) fn is_valid_image(&self) -> bool {
        let ext = self.ext.strip_prefix('.').unwrap_or(&self.ext);
        self.hash.len() >= 4
            && VALID_IMAGE_EXTENSIONS
                .iter()
                .any(|valid| valid.eq_ignore_ascii_case(ext))
    }

    #[must_use]
    pub(crate) fn added_date(&self) -> i64 {
        parse_kemono_date(self.added.as_deref(), JST_OFFSET_SECS)
    }

    #[must_use]
    pub(crate) fn thumbnail_url(&self, img_url: &str) -> String {
        let p1: String = self.hash.chars().take(2).collect();
        let p2: String = self.hash.chars().skip(2).take(2).collect();
        format!(
            "{img_url}/thumbnail/data/{p1}/{p2}/{}{}",
            self.hash, self.ext
        )
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoPostResponseDto {
    pub post: KemonoPostDto,
    #[serde(default)]
    previews: Vec<KemonoFileDto>,
    #[serde(default)]
    attachments: Vec<KemonoFileDto>,
}

impl KemonoPostResponseDto {
    #[must_use]
    pub(crate) fn servers(&self) -> HashMap<String, String> {
        self.previews
            .iter()
            .chain(&self.attachments)
            .filter_map(|file| {
                let path = file.path.as_ref()?;
                let server = file.server.as_ref()?;
                Some((path.clone(), server.clone()))
            })
            .collect()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoPostDto {
    id: String,
    pub service: String,
    user: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    substring: Option<String>,
    #[serde(default)]
    tags: Option<Value>,
    #[serde(default)]
    added: Option<String>,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    edited: Option<String>,
    #[serde(default)]
    file: Option<KemonoFileDto>,
    #[serde(default)]
    attachments: Vec<KemonoFileDto>,
    #[serde(default)]
    pub has_full: Option<bool>,
    #[serde(default)]
    pub faved_seq: i64,
}

impl KemonoPostDto {
    #[must_use]
    pub(crate) fn post_path(&self) -> String {
        format!("/{}/user/{}/post/{}", self.service, self.user, self.id)
    }

    #[must_use]
    pub(crate) fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let needle = query.to_lowercase();
        let title_match = self
            .title
            .as_deref()
            .is_some_and(|t| t.to_lowercase().contains(&needle));
        let body = self.content.as_deref().or(self.substring.as_deref());
        let body_match = body.is_some_and(|b| b.to_lowercase().contains(&needle));
        title_match || body_match
    }

    fn files(&self) -> Vec<&KemonoFileDto> {
        let mut out = Vec::with_capacity(self.attachments.len() + 1);
        if let Some(file) = &self.file {
            out.push(file);
        }
        out.extend(self.attachments.iter());
        out
    }

    #[must_use]
    pub(crate) fn images(&self) -> Vec<&KemonoFileDto> {
        let mut seen = HashSet::new();
        self.files()
            .into_iter()
            .filter(|file| {
                file.path
                    .as_deref()
                    .is_some_and(|path| is_image_file(path) && seen.insert(path.to_owned()))
            })
            .collect()
    }

    #[must_use]
    pub(crate) fn zips(&self) -> Vec<&KemonoFileDto> {
        let mut seen = HashSet::new();
        self.files()
            .into_iter()
            .filter(|file| {
                file.path.as_deref().is_some_and(|path| {
                    path.to_ascii_lowercase().ends_with(".zip") && seen.insert(path.to_owned())
                })
            })
            .collect()
    }

    #[must_use]
    pub(crate) fn has_content(&self, include_zips: bool) -> bool {
        !self.images().is_empty()
            || (include_zips && !self.zips().is_empty())
            || if self.content.is_some() {
                !self.content_images("").is_empty()
            } else {
                self.substring
                    .as_deref()
                    .is_some_and(|s| s.contains("<img") || s.contains("data-image-container"))
            }
    }

    pub(crate) fn content_images(&self, base: &str) -> Vec<String> {
        static IMAGES: LazyLock<Option<scraper::Selector>> =
            LazyLock::new(|| scraper::Selector::parse("img[src^='/']").ok());
        let (Some(html), Some(selector)) = (&self.content, IMAGES.as_ref()) else {
            return Vec::new();
        };
        scraper::Html::parse_fragment(html)
            .select(selector)
            .filter_map(|el| el.attr("src"))
            .map(|path| format!("{base}/data{path}"))
            .collect()
    }

    pub(crate) fn fill_servers(&mut self, servers: &HashMap<String, String>) {
        if let Some(file) = &mut self.file {
            fill_file_server(file, servers);
        }
        for file in &mut self.attachments {
            fill_file_server(file, servers);
        }
    }

    fn zone_offset_secs(&self) -> i32 {
        if self.service == "fanbox" || self.service == "fantia" {
            JST_OFFSET_SECS
        } else {
            0
        }
    }

    fn parse_date(&self, date_pref: &str) -> i64 {
        let date_str = match date_pref {
            POST_DATE_ADDED => self
                .added
                .as_deref()
                .or(self.published.as_deref())
                .or(self.edited.as_deref()),
            POST_DATE_EDITED => self
                .edited
                .as_deref()
                .or(self.published.as_deref())
                .or(self.added.as_deref()),
            _ => self
                .published
                .as_deref()
                .or(self.added.as_deref())
                .or(self.edited.as_deref()),
        };
        parse_kemono_date(date_str, self.zone_offset_secs())
    }

    fn display_title(&self, post_date: i64) -> String {
        let trimmed = self.title.as_deref().unwrap_or_default().trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
        let date_str = if post_date != 0 {
            format_chapter_date(post_date)
        } else {
            "unknown date".to_owned()
        };
        format!("Post from {date_str}")
    }

    #[must_use]
    pub(crate) fn to_smanga(
        &self,
        creator: Option<&str>,
        base_url: &str,
        img_url: &str,
        icon_url: &str,
        date_pref: &str,
    ) -> SManga {
        let post_date = self.parse_date(date_pref);
        let mut md = MarkdownDescription::default();
        if let Some(html) = self.content.as_deref().or(self.substring.as_deref()) {
            md.description_html(html, base_url, true);
        }
        let mut seen = HashSet::new();
        let tags: Vec<String> = parse_tags(self.tags.as_ref())
            .into_iter()
            .filter(|t| seen.insert(t.clone()))
            .collect();
        let genre = (!tags.is_empty()).then(|| tags.join(", "));
        let thumbnail_url = self.images().first().map_or_else(
            || format!("{icon_url}/icons/{}/{}", self.service, self.user),
            |img| img.thumbnail_url(img_url),
        );
        SManga {
            url: self.post_path(),
            title: Some(self.display_title(post_date)),
            author: Some(creator.map_or_else(|| service_name(&self.service), str::to_owned)),
            description: md.build(),
            genre,
            thumbnail_url: Some(thumbnail_url),
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            ..SManga::default()
        }
    }

    #[must_use]
    pub(crate) fn to_schapter(&self, date_pref: &str) -> SChapter {
        let post_date = self.parse_date(date_pref);
        SChapter {
            url: self.post_path(),
            date_upload: post_date,
            name: self.display_title(post_date),
            ..SChapter::default()
        }
    }
}

fn fill_file_server(file: &mut KemonoFileDto, servers: &HashMap<String, String>) {
    let is_blank = file
        .server
        .as_deref()
        .is_none_or(|server| server.trim().is_empty());
    if is_blank && let Some(path) = file.path.as_deref() {
        file.server = servers.get(path).cloned();
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct KemonoFileDto {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    temp_url: Option<String>,
}

impl KemonoFileDto {
    #[must_use]
    pub(crate) fn data_url(&self) -> String {
        format!(
            "{}/data{}",
            self.server.as_deref().unwrap_or_default(),
            self.path.as_deref().unwrap_or_default()
        )
    }

    #[must_use]
    pub(crate) fn thumbnail_url(&self, img_url: &str) -> String {
        format!(
            "{img_url}/thumbnail/data{}",
            self.path.as_deref().unwrap_or_default()
        )
    }

    #[must_use]
    pub(crate) fn image_url(
        &self,
        img_url: &str,
        has_full: Option<bool>,
        fallback_to_thumbnail: bool,
    ) -> String {
        let has_server = self
            .server
            .as_deref()
            .is_some_and(|server| !server.trim().is_empty());
        if has_server && (has_full != Some(false) || !fallback_to_thumbnail) {
            return self.data_url();
        }
        if let Some(temp) = self
            .temp_url
            .as_deref()
            .filter(|temp| !temp.trim().is_empty())
            && let Ok(mut parsed) = Url::parse(temp)
        {
            parsed.set_fragment(self.path.as_deref());
            return parsed.into();
        }
        self.thumbnail_url(img_url)
    }
}

#[must_use]
pub(crate) fn is_image_file(path: &str) -> bool {
    let ext = path.rsplit('.').next().unwrap_or_default();
    VALID_IMAGE_EXTENSIONS
        .iter()
        .any(|valid| valid.eq_ignore_ascii_case(ext))
}

#[must_use]
pub(crate) fn parse_tags(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            let inner = trimmed
                .strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(trimmed);
            if inner.is_empty() {
                return Vec::new();
            }
            let Some(re) = POSTGRES_ARRAY_ELEMENT_REGEX.as_ref() else {
                return Vec::new();
            };
            re.captures_iter(inner)
                .filter_map(|cap| {
                    let raw_val = if let Some(quoted) = cap.get(1) {
                        POSTGRES_ESCAPE_REGEX.as_ref().map_or_else(
                            || quoted.as_str().to_owned(),
                            |esc| esc.replace_all(quoted.as_str(), "$1").into_owned(),
                        )
                    } else {
                        cap.get(2)?.as_str().to_owned()
                    };
                    let val = raw_val.trim();
                    (!val.is_empty()).then(|| val.to_owned())
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

#[must_use]
pub(crate) fn parse_kemono_date(input: Option<&str>, zone_offset_secs: i32) -> i64 {
    let Some(raw) = input.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return dt.timestamp_millis();
    }
    let naive = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
        .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M"));
    let Ok(naive) = naive else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(zone_offset_secs) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |dt| dt.timestamp_millis())
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "matches Kotlin doubleOrNull?.times(1000)?.toLong()"
)]
fn value_to_epoch_millis(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::String(s)) => parse_kemono_date(Some(s), 0),
        Some(Value::Number(n)) => n.as_f64().map_or(0, |v| (v * 1000.0) as i64),
        _ => 0,
    }
}

fn format_chapter_date(epoch_ms: i64) -> String {
    if let Some(dt) = Local.timestamp_millis_opt(epoch_ms).single() {
        return dt.format("%Y-%m-%d at %H:%M:%S").to_string();
    }
    Utc.timestamp_millis_opt(epoch_ms).single().map_or_else(
        || "unknown date".to_owned(),
        |dt| dt.format("%Y-%m-%d at %H:%M:%S").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inline_images_count_even_without_attachments() {
        let mut post: KemonoPostDto = serde_json::from_value(
            json!({"id":"1","service":"patreon","user":"2","substring":"data-image-container"}),
        )
        .unwrap();
        assert!(post.has_content(false));
        post.content = Some("<img src='https://example.org/remote.jpg'>".into());
        assert!(!post.has_content(false));
        post.content = Some("<p><img src='/inline.jpg'></p>".into());
        assert_eq!(
            post.content_images("https://example.org"),
            ["https://example.org/data/inline.jpg"]
        );
    }

    #[test]
    fn service_names_match_kotlin() {
        assert_eq!(service_name("fanbox"), "Pixiv Fanbox");
        assert_eq!(service_name("subscribestar"), "SubscribeStar");
        assert_eq!(service_name("dlsite"), "DLsite");
        assert_eq!(service_name("onlyfans"), "OnlyFans");
        assert_eq!(service_name("patreon"), "Patreon");
        assert_eq!(service_name("fansly"), "Fansly");
    }

    #[test]
    fn postgres_array_tags_parse_quotes_and_escapes() {
        assert_eq!(
            parse_tags(Some(&json!(r#"{"a, b","c\"d", plain , ""}"#))),
            vec!["a, b", r#"c"d"#, "plain"]
        );
        assert_eq!(parse_tags(Some(&json!("{}"))), Vec::<String>::new());
        assert_eq!(
            parse_tags(Some(&json!([" tag1 ", "", "tag2"]))),
            vec!["tag1", "tag2"]
        );
    }

    #[test]
    fn kemono_dates_parse_utc_and_jst() {
        assert_eq!(
            parse_kemono_date(Some("2024-06-04T23:53:36"), 0),
            1_717_545_216_000
        );
        assert_eq!(
            parse_kemono_date(Some("2026-11-16T22:31:37"), JST_OFFSET_SECS),
            1_794_835_897_000
        );
        assert_eq!(
            parse_kemono_date(Some("2024-06-04T23:53:36Z"), JST_OFFSET_SECS),
            1_717_545_216_000
        );
    }
}
