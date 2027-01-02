#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    ChapterStats, Fetched, Filter, FilterChange, MangaStats, MangaUpdate, MangasPage, Page,
    PrefValue, Preference, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::metadata::{chapter_number_string, comic_type_language, rating_from_scale};
use ext_common::{Net, Request};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://shadowss.net";
const SOURCE_ID: i64 = 8_617_573_161_604_126_293;
const ORDERS: &[(&str, &str)] = &[
    ("الأحدث", "updated"),
    ("الأكثر قراءة", "popular"),
    ("التقييم", "rating"),
    ("العنوان", "title"),
];
const STATUSES: &[(&str, &str)] = &[
    ("أي حالة", ""),
    ("مستمر", "ongoing"),
    ("مكتمل", "completed"),
    ("متوقف", "hiatus"),
];

pub struct Eshadow {
    info: SourceInfo,
    net: Net,
}

impl Eshadow {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "EShadow".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("EShadow ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn manga_list(
        &self,
        order: &str,
        query: &str,
        status: &str,
    ) -> Result<MangasPage, SourceError> {
        let url = format!(
            "{BASE_URL}/api/manga?q={}&status={}",
            encode_query(query),
            encode_query(status)
        );
        let response = self.net.send(Request::get(url)).await?.success()?;
        let mut parsed: MangaList = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        sort_mangas(&mut parsed.items, order);
        let mangas = parsed.items.into_iter().map(Manga::into_smanga).collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_details(&self, slug: &str) -> Result<Manga, SourceError> {
        let url = format!("{BASE_URL}/api/manga/{slug}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: MangaDetails = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(parsed.manga)
    }

    async fn fetch_chapter_pages(&self, id: &str) -> Result<Vec<String>, SourceError> {
        let url = format!("{BASE_URL}/api/chapters/{id}");
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: ChapterDetails = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))?;
        Ok(parsed
            .chapter
            .pages
            .into_iter()
            .map(|path| format!("{BASE_URL}{path}"))
            .collect())
    }
}

#[derive(Deserialize)]
struct MangaList {
    items: Vec<Manga>,
}

#[derive(Deserialize)]
struct MangaDetails {
    manga: Manga,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manga {
    id: String,
    slug: String,
    title: String,
    #[serde(default)]
    alt_titles: Vec<String>,
    description: Option<String>,
    cover: Option<String>,
    header: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    author: Option<String>,
    artist: Option<String>,
    #[serde(default)]
    rating: f64,
    #[serde(default)]
    reads: i64,
    #[serde(default)]
    chapters: Vec<Chapter>,
}

impl Manga {
    fn into_smanga(self) -> SManga {
        let title_trimmed = self.title.trim().to_owned();
        let alt_titles = self
            .alt_titles
            .into_iter()
            .filter(|alt| alt != &self.title)
            .collect();
        let thumbnail_url = self.cover.as_deref().map(|path| resized_image(path, 560));
        let banner = self
            .header
            .as_deref()
            .filter(|path| Some(*path) != self.cover.as_deref())
            .map(|path| resized_image(path, 1400));
        let mut genres: Vec<String> = self
            .genres
            .iter()
            .flat_map(|item| item.split('،'))
            .map(|item| item.trim().to_owned())
            .collect();
        if let Some(extra) = match self.kind.as_deref() {
            Some("manga") => Some("مانجا"),
            Some("manhwa") => Some("مانهوا"),
            Some("manhua") => Some("مانها"),
            _ => None,
        } {
            genres.push(extra.to_owned());
        }
        let mut memo = Map::new();
        memo.insert("slug".to_owned(), Value::String(self.slug));
        SManga {
            url: self.id,
            title: Some(title_trimmed),
            alt_titles,
            thumbnail_url,
            banner,
            artist: self.artist.as_deref().and_then(take_if_name),
            author: self.author.as_deref().and_then(take_if_name),
            status: match self.status.as_deref() {
                Some("ongoing") => 1,
                Some("completed") => 2,
                Some("hiatus") => 6,
                _ => 0,
            },
            original_language: self
                .kind
                .as_deref()
                .and_then(comic_type_language)
                .map(str::to_owned),
            rating: (self.rating > 0.0)
                .then(|| rating_from_scale(self.rating, 10.0, None))
                .flatten(),
            description: self
                .description
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(escape_markdown),
            genres,
            stats: MangaStats {
                views: Some(self.reads),
                ..MangaStats::default()
            },
            memo,
            ..SManga::default()
        }
    }
}

#[derive(Deserialize)]
struct ChapterDetails {
    chapter: Chapter,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chapter {
    id: String,
    slug: String,
    number: f64,
    title: Option<String>,
    language: String,
    published_at: Option<String>,
    #[serde(default)]
    reads: i64,
    #[serde(default)]
    pages: Vec<String>,
}

impl Chapter {
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "legacy chapter_number requires f32"
    )]
    fn into_schapter(self, manga_slug: &str) -> SChapter {
        let is_english = self.language == "en";
        let label = chapter_number_string(self.number);
        let prefix = if is_english { "Chapter" } else { "الفصل" };
        let default_title = format!("Chapter {label}");
        let suffix = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty() && *text != default_title);
        let name = match suffix {
            Some(text) => format!("{prefix} {label} - {text}"),
            None => format!("{prefix} {label}"),
        };
        let mut memo = Map::new();
        memo.insert(
            "slug".to_owned(),
            Value::String(format!("{manga_slug}/{}", self.slug)),
        );
        SChapter {
            url: self.id,
            name,
            number: Some(label),
            chapter_number: self.number as f32,
            date_upload: self
                .published_at
                .as_deref()
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map_or(0, |dt| dt.timestamp_millis()),
            note: is_english.then(|| "EN".to_owned()),
            stats: ChapterStats {
                views: Some(self.reads),
                ..ChapterStats::default()
            },
            memo,
            ..SChapter::default()
        }
    }
}

fn sort_mangas(items: &mut [Manga], order: &str) {
    match order {
        "popular" => items.sort_by_key(|a| std::cmp::Reverse(a.reads)),
        "rating" => items.sort_by(|a, b| b.rating.total_cmp(&a.rating)),
        "title" => items.sort_by(|a, b| a.title.cmp(&b.title)),
        _ => {}
    }
}

fn manga_slug(manga: &SManga) -> Result<&str, SourceError> {
    let raw = manga
        .memo
        .get("slug")
        .and_then(Value::as_str)
        .ok_or_else(|| SourceError::Other("missing manga slug".to_owned()))?;
    Ok(match raw {
        "manga" | "boruto-two-blue-vortex-english" => "boruto-two-blue-vortex",
        other => other,
    })
}

fn resized_image(path: &str, width: u32) -> String {
    format!(
        "{BASE_URL}/api/img?src={}&w={width}&q=80",
        encode_query(path)
    )
}

fn take_if_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (trimmed != "Unknown" && trimmed.chars().any(char::is_alphabetic)).then(|| trimmed.to_owned())
}

fn encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            b' ' => out.push_str("%20"),
            _ => {
                let _written = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        if !out.is_empty() {
            out.push('\n');
        }
        let mut chars = line.chars().peekable();
        if let Some(&first) = chars.peek()
            && matches!(first, '#' | '>' | '-' | '+' | '*')
        {
            out.push('\\');
        }
        for ch in chars {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '`' | '~' | '<') {
                out.push('\\');
            }
            out.push(ch);
        }
    }
    out
}

#[async_trait]
impl Source for Eshadow {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "الترتيب".to_owned(),
                values: ORDERS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "الحالة".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("popular", "", "").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("updated", "", "").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut order = "";
        let mut status = "";
        for change in filters {
            if let Ok(index) = usize::try_from(change.select_state.unwrap_or(0)) {
                match change.position {
                    0 => {
                        if let Some((_, value)) = ORDERS.get(index) {
                            order = value;
                        }
                    }
                    1 => {
                        if let Some((_, value)) = STATUSES.get(index) {
                            status = value;
                        }
                    }
                    _ => {}
                }
            }
        }
        self.manga_list(order, query, status).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga_slug(&manga)?;
        let details = self.fetch_details(slug).await?;
        let chapters = if fetch_chapters {
            details
                .chapters
                .iter()
                .map(|ch| {
                    let mut memo = Map::new();
                    memo.insert(
                        "slug".to_owned(),
                        Value::String(format!("{}/{}", details.slug, ch.slug)),
                    );
                    Chapter {
                        id: ch.id.clone(),
                        slug: ch.slug.clone(),
                        number: ch.number,
                        title: ch.title.clone(),
                        language: ch.language.clone(),
                        published_at: ch.published_at.clone(),
                        reads: ch.reads,
                        pages: Vec::new(),
                    }
                    .into_schapter(&details.slug)
                })
                .collect()
        } else {
            chapters
        };
        let manga = if fetch_details {
            let mut updated = details.into_smanga();
            updated.initialized = true;
            updated
        } else {
            manga
        };
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(manga_slug)
            .transpose()?
            .map(|slug| format!("{BASE_URL}/manga/{slug}"));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                let slug = chapter
                    .memo
                    .get("slug")
                    .and_then(Value::as_str)
                    .unwrap_or(&chapter.url);
                Some(format!("{BASE_URL}/read/{slug}"))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let images = if let Some(pages) = chapter
            .memo
            .get("pages")
            .and_then(|value| serde_json::from_value::<Vec<String>>(value.clone()).ok())
        {
            pages
        } else {
            self.fetch_chapter_pages(&chapter.url).await?
        };
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}
