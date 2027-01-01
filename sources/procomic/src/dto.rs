use chrono::DateTime;
use ext_common::{
    api::{ChapterStats, ChapterThumbnail, ContentAccess, MangaStats, SChapter, SManga},
    markdown::MarkdownDescription,
    metadata::{chapter_number_string, comic_type_language},
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
pub(crate) struct Listing {
    pub data: Vec<Content>,
    pub meta: Meta,
}
#[derive(Deserialize)]
pub(crate) struct Meta {
    pub page: i32,
    pub pages: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Content {
    id: i32,
    title: String,
    slug: String,
    #[serde(rename = "type")]
    kind: String,
    description: Option<String>,
    progress: Option<String>,
    thumbnail: Option<String>,
    cover_image: Option<String>,
    #[serde(rename = "cdn_path")]
    cdn_path: String,
    #[serde(rename = "favorites_count")]
    favorites_count: Option<u64>,
    metadata: Option<Metadata>,
    #[serde(default)]
    is_blocked_series: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    descriptions: Option<Value>,
    author: Option<Value>,
    artist: Option<Value>,
    origin: Option<String>,
    year: Option<String>,
    genres: Option<Vec<String>>,
    tags: Option<Vec<String>>,
    alt_titles: Option<Vec<String>>,
    original_title: Option<String>,
    cover_image: Option<String>,
    cover_backdrop: Option<String>,
}

fn names(value: Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s),
        Value::Array(a) => Some(
            a.iter()
                .map(|v| v.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => None,
    }
}
fn capitalized(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}
fn count(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{},{:03}", count(n / 1000), n % 1000)
    }
}

impl Content {
    pub(crate) fn readable(&self) -> bool {
        self.kind != "novel" && !self.is_blocked_series
    }
    pub(crate) fn has_genre(&self, name: &str) -> bool {
        self.metadata
            .as_ref()
            .and_then(|m| m.genres.as_ref())
            .is_some_and(|g| g.iter().any(|v| v == name))
    }
    pub(crate) fn details(self) -> SManga {
        let meta = self.metadata.unwrap_or_default();
        let image = |path: String| {
            if path.starts_with('/') {
                format!("https://{}.procomic.pro{path}", self.cdn_path)
            } else {
                path
            }
        };
        let original_language = meta
            .origin
            .as_deref()
            .or(Some(self.kind.as_str()))
            .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
                "japan" | "japanese" | "jp" | "ja" => Some("ja"),
                "korea" | "korean" | "south korea" | "kr" | "ko" => Some("ko"),
                "china" | "chinese" | "cn" | "zh" => Some("zh"),
                "taiwan" | "tw" | "zh-hant" => Some("zh-Hant"),
                "english" | "en" | "usa" | "us" => Some("en"),
                "arabic" | "ar" => Some("ar"),
                other => comic_type_language(other),
            })
            .map(str::to_owned);
        let mut genres = vec![capitalized(&self.kind)];
        genres.extend(meta.origin.map(|s| capitalized(&s)));
        genres.extend(meta.year);
        genres.extend(meta.genres.unwrap_or_default());
        genres.extend(meta.tags.unwrap_or_default());
        let mut description = MarkdownDescription::default();
        if let Some(n) = self.favorites_count {
            description.info(&format!("🔖 {}", count(n)));
        }
        description.description_text(
            meta.descriptions
                .as_ref()
                .and_then(|v| v["ar"].as_str())
                .filter(|s| !s.trim().is_empty())
                .or(self.description.as_deref())
                .unwrap_or_default(),
        );
        let titles = meta
            .original_title
            .into_iter()
            .chain(meta.alt_titles.unwrap_or_default())
            .filter(|s| !s.trim().eq_ignore_ascii_case(self.title.trim()))
            .collect::<Vec<_>>();
        description.alt_titles(&titles, "Alternative Names");
        SManga {
            url: self.id.to_string(),
            title: Some(self.title),
            alt_titles: titles,
            original_language,
            stats: MangaStats {
                views: None,
                likes: None,
                followers: self.favorites_count.and_then(|n| i64::try_from(n).ok()),
            },
            thumbnail_url: self
                .cover_image
                .or(meta.cover_image)
                .or(self.thumbnail)
                .map(image),
            banner: meta.cover_backdrop.map(image),
            author: meta.author.and_then(names),
            artist: meta.artist.and_then(names),
            description: description.build(),
            genre: Some(genres.join(", ")),
            genres,
            status: match self.progress.as_deref().map(str::trim) {
                Some("مستمر") => 1,
                Some("مكتمل") => 2,
                Some("متوقف" | "متوقف من الراو") => 6,
                _ => 0,
            },
            initialized: true,
            memo: [
                ("slug".into(), self.slug.into()),
                ("type".into(), self.kind.into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Chapters {
    pub total: u32,
    pub data: Vec<Chapter>,
}
#[derive(Deserialize)]
pub(crate) struct ChapterRef {
    pub content_id: i32,
}
#[derive(Deserialize)]
pub(crate) struct Chapter {
    id: i32,
    #[serde(rename = "chapter_number")]
    number: String,
    title: Option<String>,
    language: String,
    translator: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    views: Option<i64>,
    #[serde(default)]
    metadata: Option<ChapterMetadata>,
    #[serde(flatten)]
    locks: Locks,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterMetadata {
    chapter_image_url: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Locks {
    #[serde(rename = "lockedForever")]
    forever: bool,
    locked_by_coins: bool,
    locked_by_shortlink: bool,
    locked_by_exclusive: Option<bool>,
}
impl Chapter {
    pub(crate) fn convert(self, slug: &str, show_locked: bool) -> Option<SChapter> {
        let l = self.locks;
        let locked = l.forever
            || l.locked_by_coins
            || l.locked_by_shortlink
            || l.locked_by_exclusive.unwrap_or_default();
        if self.language != "AR" || locked && !show_locked {
            return None;
        }
        let number = self.number;
        let mut name = format!("\u{200f}{}الفصل {number}", if locked { "🔒 " } else { "" });
        if let Some(t) = self.title.filter(|t| !t.trim().is_empty() && t != &number) {
            name.push_str(" \u{200f}- ");
            name.push_str(&t);
        }
        Some(SChapter {
            url: self.id.to_string(),
            name,
            chapter_number: number.parse().unwrap_or(-1.0),
            number: number.parse::<f64>().ok().map(chapter_number_string),
            thumbnail: self
                .metadata
                .and_then(|m| m.chapter_image_url)
                .filter(|url| !url.trim().is_empty())
                .and_then(|url| ChapterThumbnail::clamped(url, 1.0)),
            content_access: if locked {
                ContentAccess::Locked
            } else {
                ContentAccess::Open
            },
            stats: ChapterStats {
                views: self.views,
                likes: None,
            },
            date_upload: self
                .published_at
                .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
                .map_or(0, |d| d.timestamp_millis()),
            scanlators: self.translator.iter().cloned().collect(),
            scanlator: self.translator,
            memo: [
                ("slug".into(), slug.into()),
                ("number".into(), number.into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        })
    }
}
