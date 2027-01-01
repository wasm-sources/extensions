#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod flight;
mod html;
mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::NaiveDateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, Html};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::dto::{ChapterData, JsonLd, LibraryEntry, Series};
use crate::flight::{extract_document, extract_stream, has_keys, is_list_of};
use crate::html::{own_text, script_data, selector, text};
use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-th.net";
const CDN_URL: &str = "https://cdn.manga-th.net";
const SOURCE_ID: i64 = 4_625_906_154_234_655_279;
const FILTER_HINT: &str = "กด “รีเซ็ต” เพื่อโหลดแนว";

const TYPES: &[(&str, Option<&str>)] = &[
    ("ทุกประเภท", None),
    ("มังงะ", Some("manga")),
    ("มันฮัว", Some("manhua")),
    ("มันฮวา", Some("manhwa")),
    ("โดจิน", Some("doujin")),
];

const STATUSES: &[(&str, Option<&str>)] = &[
    ("ทั้งหมด", None),
    ("ยังไม่จบ", Some("ongoing")),
    ("จบแล้ว", Some("complete")),
    ("พักชั่วคราว", Some("hiatus")),
];

const SORTS: &[(&str, Option<&str>)] = &[
    ("ยอดนิยม", Some("popular")),
    ("อัปเดตล่าสุด", Some("updated")),
    ("คะแนนสูงสุด", Some("rating")),
    ("บุ๊กมาร์กมากสุด", Some("bookmarked")),
    ("ชื่อเรื่อง ก-ฮ", Some("title")),
];

const CONTENT_TYPES: &[&str] = &["manga", "manhwa", "manhua", "doujin"];
const LIBRARY_KEYS: &[&str] = &[
    "slug",
    "contentType",
    "title",
    "searchText",
    "status",
    "tags",
    "totalViews",
    "bookmarkCount",
    "ratingCount",
    "updatedAt",
];
const SERIES_KEYS: &[&str] = &["chapters", "tags"];

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

static RESIZED_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"/_img/v2/[^/]+(/.+)\.jpg$").ok());

pub struct MangaThNet {
    info: SourceInfo,
    net: Net,
}

impl MangaThNet {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga-TH.Net".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Manga-TH.Net ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn rsc_request(url: &str) -> Request {
        Request::get(url)
            .header("RSC", "1")
            .header("X-Requested-With", "XMLHttpRequest")
    }

    async fn build<T: DeserializeOwned>(
        &self,
        url: &str,
        predicate: &(dyn Fn(&Value) -> bool + Sync),
    ) -> Result<T, SourceError> {
        let response = self.net.send(Self::rsc_request(url)).await?.success()?;
        let found = if response
            .header("content-type")
            .is_some_and(|value| value.contains("text/x-component"))
        {
            extract_stream(&response.text())
        } else {
            extract_document(&Html::parse_document(&response.text()))
        };
        response_text(found.find(predicate))
    }

    async fn catalog(&self, content_type: Option<&str>) -> Result<Vec<LibraryEntry>, SourceError> {
        let url = match content_type {
            Some(kind) => format!("{BASE_URL}/library/{kind}"),
            None => format!("{BASE_URL}/library"),
        };
        let entries: Vec<LibraryEntry> = self.build(&url, &is_list_of(LIBRARY_KEYS)).await?;
        Ok(entries
            .into_iter()
            .filter(|entry| CONTENT_TYPES.contains(&entry.content_type.as_str()))
            .collect())
    }

    async fn library(
        &self,
        content_type: Option<&str>,
        query: &str,
        status: Option<&str>,
        tags: &[String],
        sort: &str,
    ) -> Result<MangasPage, SourceError> {
        let text = query.trim().to_lowercase();
        let mut entries: Vec<LibraryEntry> = self
            .catalog(content_type)
            .await?
            .into_iter()
            .filter(|entry| entry.matches(&text, status, tags))
            .collect();
        match sort {
            "updated" => entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated().to_owned())),
            "rating" => entries.sort_by(|left, right| right.rating().total_cmp(&left.rating())),
            "bookmarked" => {
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.bookmark_count));
            }
            "title" => entries.sort_by(|left, right| left.title.cmp(&right.title)),
            _ => entries.sort_by_key(|entry| std::cmp::Reverse(entry.total_views)),
        }
        Ok(MangasPage {
            mangas: entries.iter().map(to_s_manga).collect(),
            has_next_page: false,
        })
    }

    async fn chapter_data(&self, id: &str) -> Result<ChapterData, SourceError> {
        let response = self
            .net
            .send(
                Request::get(format!("{BASE_URL}/api/chapters/{id}"))
                    .header("Referer", format!("{BASE_URL}/chapter/{id}")),
            )
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn response_text<T: DeserializeOwned>(found: Option<Value>) -> Result<T, SourceError> {
    let value = found.ok_or_else(|| SourceError::Other("no Next.js payload found".to_owned()))?;
    serde_json::from_value(value).map_err(|error| SourceError::Other(error.to_string()))
}

fn to_s_manga(entry: &LibraryEntry) -> SManga {
    SManga {
        url: entry.path(),
        title: Some(entry.title.clone()),
        thumbnail_url: entry.cover_path().map(|path| format!("{CDN_URL}{path}")),
        ..SManga::default()
    }
}

fn content_type_name(path: &str) -> String {
    let kind = path.split('/').nth(1).unwrap_or_default();
    let mut chars = kind.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn creative_status(value: Option<&str>) -> i32 {
    match value {
        Some("ongoing") => STATUS_ONGOING,
        Some("complete") => STATUS_COMPLETED,
        Some("hiatus") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn resize_image(url: &str) -> String {
    RESIZED_IMAGE_RE.as_ref().map_or_else(
        || url.to_owned(),
        |re| re.replace_all(url, "$1").into_owned(),
    )
}

fn artist_of(doc: &Html) -> Option<String> {
    let spans = selector("span")?;
    let found = doc
        .select(&spans)
        .find(|span| own_text(*span).to_lowercase().contains("นักวาด"))?;
    let sibling = found.next_sibling_element()?;
    if sibling.value().name() != "span" {
        return None;
    }
    let value = text(sibling);
    (value != "-").then_some(value)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .map_or(0, |date| date.and_utc().timestamp_millis())
}

fn to_s_chapter(chapter: &crate::dto::Chapter, locked: bool) -> SChapter {
    let label = chapter.label();
    SChapter {
        url: format!("/chapter/{}", chapter.id),
        name: label,
        memo: if locked {
            [("locked".into(), serde_json::Value::Bool(true))]
                .into_iter()
                .collect()
        } else {
            serde_json::Map::new()
        },
        number: Some(ext_common::metadata::chapter_number_string(
            chapter.number(),
        )),
        content_access: if locked {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Only the legacy chapter_number field requires f32"
        )]
        chapter_number: chapter.number() as f32,
        date_upload: parse_date(chapter.published_at()),
        ..SChapter::default()
    }
}

fn series_to_s_manga(
    path: &str,
    series: &Series,
    info: &crate::dto::JsonLdSeries,
    artist: Option<String>,
) -> Result<SManga, SourceError> {
    let title = info
        .name
        .clone()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let mut genres: Vec<String> = vec![content_type_name(path)];
    genres.extend(series.tags.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    let genre = genres
        .into_iter()
        .filter(|genre| seen.insert(genre.to_lowercase()))
        .collect::<Vec<_>>()
        .join(", ");

    let mut description = MarkdownDescription::default();
    description.description(series.synopsis());
    description.field("Translator", series.translator());
    description.alt_titles(&info.alternate_name);

    Ok(SManga {
        url: path.to_owned(),
        title: Some(title),
        thumbnail_url: info.image.as_deref().map(resize_image),
        author: info.author.as_ref().map(|author| author.name.clone()),
        artist,
        original_language: path
            .split('/')
            .nth(1)
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        alt_titles: info.alternate_name.clone(),
        extra_info: [("Translator", series.translator().map(str::to_owned))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|v| !v.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        description: description.build(),
        genre: Some(genre),
        status: creative_status(info.creative_work_status.as_deref()),
        initialized: true,
        ..SManga::default()
    })
}

fn states_of(filters: &[FilterChange]) -> [usize; 3] {
    let mut states = [0usize; 3];
    for change in filters {
        if let Some(index) = usize::try_from(change.position).ok()
            && let Some(slot) = states.get_mut(index)
            && let Some(state) = change
                .select_state
                .and_then(|value| usize::try_from(value).ok())
        {
            *slot = state;
        }
    }
    states
}

fn option_at(table: &[(&str, Option<&str>)], state: usize) -> Option<String> {
    table
        .get(state)
        .and_then(|(_, value)| *value)
        .map(str::to_owned)
}

#[async_trait]
impl Source for MangaThNet {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, table: &[(&str, Option<&str>)]| Filter::Select {
            name: name.to_owned(),
            values: table.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        };
        Ok(vec![
            select("ประเภท", TYPES),
            select("สถานะ", STATUSES),
            select("เรียงตาม", SORTS),
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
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
        self.library(None, "", None, &[], "popular").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.library(None, "", None, &[], "updated").await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let chosen = states_of(filters);
        let content_type = option_at(TYPES, chosen[0]);
        let status = option_at(STATUSES, chosen[1]);
        let sort = option_at(SORTS, chosen[2]).unwrap_or_else(|| "popular".to_owned());
        self.library(
            content_type.as_deref(),
            query,
            status.as_deref(),
            &[],
            &sort,
        )
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let payloads = extract_document(&doc);
        let series: Series = response_text(payloads.find(&has_keys(SERIES_KEYS)))?;
        let ld = script_data(&doc, "script[type='application/ld+json']")
            .ok_or_else(|| SourceError::Other("missing JSON-LD".to_owned()))?;
        let ld: JsonLd =
            serde_json::from_str(&ld).map_err(|error| SourceError::Other(error.to_string()))?;
        let info = ld
            .series()
            .ok_or_else(|| SourceError::Other("missing ComicSeries".to_owned()))?;
        let details = series_to_s_manga(&manga.url, &series, info, artist_of(&doc))?;
        let chapters = series
            .chapters
            .iter()
            .map(|chapter| to_s_chapter(chapter, series.coin_prices.contains_key(&chapter.id)))
            .collect();
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        if chapter
            .memo
            .get("locked")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_else(|| {
                matches!(
                    chapter.content_access,
                    ext_common::api::ContentAccess::Locked
                ) || chapter.name.starts_with('🔒')
            })
        {
            return Ok(Vec::new());
        }
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let data = self.chapter_data(id).await?;
        Ok(data
            .image_urls()
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_read_as_utc() {
        assert_eq!(parse_date(Some("2026-12-06 19:04:51")), 1_796_583_891_000);
        assert_eq!(parse_date(Some("bad")), 0);
        assert_eq!(parse_date(None), 0);
    }

    #[test]
    fn genres_start_with_the_content_type() {
        assert_eq!(content_type_name("/manga/tensei-goblin"), "Manga");
        assert_eq!(content_type_name("/manhwa/x"), "Manhwa");
        assert_eq!(content_type_name(""), "");
    }

    #[test]
    fn resized_covers_keep_their_original_path() {
        assert_eq!(
            resize_image("https://cdn.test/_img/v2/800x1200/covers/a/b.jpg"),
            "https://cdn.test/covers/a/b"
        );
        assert_eq!(
            resize_image("https://cdn.test/covers/a/b.jpg"),
            "https://cdn.test/covers/a/b.jpg"
        );
    }

    #[test]
    fn filter_states_pick_the_selected_option() {
        assert_eq!(option_at(TYPES, 1).as_deref(), Some("manga"));
        assert_eq!(option_at(TYPES, 0), None);
        assert_eq!(option_at(SORTS, 9).as_deref(), None);
        let changes = vec![FilterChange {
            position: 0,
            select_state: Some(2),
            ..FilterChange::default()
        }];
        assert_eq!(
            option_at(TYPES, states_of(&changes)[0]).as_deref(),
            Some("manhua")
        );
    }
}
