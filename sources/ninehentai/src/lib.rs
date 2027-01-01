#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Months};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://9hentai.so";
const SOURCE_ID: i64 = 7_689_490_563_697_355_048;
const SEARCH_URL: &str = "/api/getBook";
const MANGA_URL: &str = "/api/getBookByID";
const TAG_URL: &str = "/api/getTag";
const SORT_POSITION: i32 = 2;
const MIN_PAGES_POSITION: i32 = 3;
const MAX_PAGES_POSITION: i32 = 4;
const INCLUDED_POSITION: i32 = 5;
const EXCLUDED_POSITION: i32 = 6;
const ARTIST_POSITION: i32 = 7;
const GROUP_POSITION: i32 = 8;
const PARODY_POSITION: i32 = 9;
const CHARACTER_POSITION: i32 = 10;
const CATEGORY_POSITION: i32 = 11;
const DEFAULT_MIN_PAGES: i32 = 0;
const DEFAULT_MAX_PAGES: i32 = 2_000;
const POPULAR_SORT: i32 = 1;

#[derive(Deserialize)]
struct Manga {
    id: i64,
    total_page: i32,
    title: String,
    image_server: String,
}

#[derive(Deserialize)]
struct SearchResponse {
    total_count: i32,
    results: Vec<Manga>,
}

#[derive(Deserialize)]
struct SingleMangaResponse {
    results: Manga,
}

#[derive(Deserialize)]
struct TagResponse {
    results: Vec<Tag>,
}

#[derive(Deserialize, Clone)]
struct Tag {
    id: i64,
    name: String,
    #[serde(rename = "type", default = "default_tag_type")]
    kind: i32,
}

fn default_tag_type() -> i32 {
    1
}

pub struct NineHentai {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl NineHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "NineHentai".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("NineHentai ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn post_json(&self, path: &str, body: String) -> Result<String, SourceError> {
        let request = Request::post(format!("{BASE_URL}{path}"), body.into_bytes())
            .header("Content-Type", "application/json");
        Ok(self.net.send(request).await?.success()?.text())
    }

    async fn fetch_by_id(&self, id: i64) -> Result<Manga, SourceError> {
        let body = format!("{{\"id\":{id}}}");
        let text = self.post_json(MANGA_URL, body).await?;
        let response: SingleMangaResponse =
            serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(response.results)
    }

    async fn get_tags(&self, queries: &str, tag_type: i32) -> Result<Vec<Tag>, SourceError> {
        let mut tags = Vec::new();
        for query in queries
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            let Ok(name) = serde_json::to_string(query) else {
                continue;
            };
            let body = format!("{{\"tag_name\":{name},\"tag_type\":{tag_type}}}");
            let text = self.post_json(TAG_URL, body).await?;
            let response: TagResponse = serde_json::from_str(&text)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            if let Some(first) = response.results.into_iter().next() {
                tags.push(first);
            }
        }
        Ok(tags)
    }

    async fn search_request(
        &self,
        search_text: &str,
        page: i32,
        sort: i32,
        range: (i32, i32),
        included: &[Tag],
        excluded: &[Tag],
    ) -> Result<MangasPage, SourceError> {
        let body = search_body(search_text, page - 1, sort, range, included, excluded);
        let text = self.post_json(SEARCH_URL, body).await?;
        let response: SearchResponse =
            serde_json::from_str(&text).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: response.results.iter().map(to_smanga).collect(),
            has_next_page: response.total_count > page,
        })
    }

    fn parse_details(manga: &mut SManga, document: &Html) -> Result<(), SourceError> {
        let Some(info) = document.select(&selector("div#bigcontainer")?).next() else {
            return Ok(());
        };
        manga.title = Some(jsoup_text_of(&info, "h1")?);
        manga.thumbnail_url = document
            .select(&selector(r#"meta[property="og:image"]"#)?)
            .next()
            .and_then(|element| element.value().attr("content"))
            .map(|content| content.replace("/cover.jpg", "/1.jpg"))
            .or_else(|| manga.thumbnail_url.clone());
        manga.status = 2;
        manga.artist = select_text(&info, "div.field-name:contains(Artist:) a.tag")?;
        manga.author = select_text(&info, "div.field-name:contains(Group:) a.tag")?
            .or_else(|| Some("Unknown circle".to_owned()));
        manga.genre = select_text(&info, "div.field-name:contains(Tag:) a.tag")?;
        manga.genres = manga.effective_genres();
        manga.extra_info.clear();
        let mut description = String::new();
        if let Some(alternative) = select_text(&info, "h2")? {
            manga.alt_titles = vec![alternative.clone()];
            description.push_str("Alternative Title: ");
            description.push_str(&alternative);
            description.push_str("\n\n");
        }
        if let Some(pages) = select_text(&info, "div#info > div:contains(pages)")? {
            manga.extra_info.push(ext_common::api::ExtraInfo {
                label: "Pages".into(),
                value: pages.clone(),
            });
            description.push_str("Pages: ");
            description.push_str(&pages);
            description.push_str("\n\n");
        }
        if let Some(parody) = select_text(&info, "div.field-name:contains(Parody:) a.tag")? {
            manga.extra_info.push(ext_common::api::ExtraInfo {
                label: "Parody".into(),
                value: parody.clone(),
            });
            description.push_str("Parody: ");
            description.push_str(&parody);
            description.push_str("\n\n");
        }
        if let Some(category) = select_text(&info, "div.field-name:contains(Category:) a.tag")? {
            manga.extra_info.push(ext_common::api::ExtraInfo {
                label: "Category".into(),
                value: category.clone(),
            });
            description.push_str("Category: ");
            description.push_str(&category);
            description.push_str("\n\n");
        }
        if let Some(language) = select_text(&info, "div.field-name:contains(Language:) a.tag")? {
            description.push_str("Language: ");
            description.push_str(&language);
        }
        let description = description.trim().to_owned();
        manga.description = Some(description);
        Ok(())
    }
}

fn to_smanga(manga: &Manga) -> SManga {
    SManga {
        url: format!("/g/{}", manga.id),
        title: Some(manga.title.clone()),
        thumbnail_url: Some(format!("{}1.jpg", manga.image_server)),
        ..SManga::default()
    }
}

fn search_body(
    text: &str,
    page: i32,
    sort: i32,
    range: (i32, i32),
    included: &[Tag],
    excluded: &[Tag],
) -> String {
    let text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "{{\"search\":{{\"text\":{text},\"page\":{page},\"sort\":{sort},\"pages\":{{\"range\":[{},{}]}},\"tag\":{{\"items\":{{\"included\":[{}],\"excluded\":[{}]}}}}}}}}",
        range.0,
        range.1,
        tags_json(included),
        tags_json(excluded),
    )
}

fn tags_json(tags: &[Tag]) -> String {
    tags.iter()
        .map(|tag| {
            let name = serde_json::to_string(&tag.name).unwrap_or_else(|_| "\"\"".to_owned());
            if tag.kind == 1 {
                format!("{{\"id\":{},\"name\":{name}}}", tag.id)
            } else {
                format!(
                    "{{\"id\":{},\"name\":{name},\"type\":{}}}",
                    tag.id, tag.kind
                )
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text_of(element: &ElementRef<'_>, css: &str) -> Result<String, SourceError> {
    element
        .select(&selector(css)?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other(format!("missing {css}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn select_text(element: &ElementRef<'_>, css: &str) -> Result<Option<String>, SourceError> {
    let (container, needle, descendant) = match css.split_once(":contains(") {
        None => (css, None, ""),
        Some((container, rest)) => {
            let (needle, after) = rest
                .split_once(')')
                .ok_or_else(|| SourceError::Other(format!("invalid selector {css}")))?;
            (container, Some(needle.to_lowercase()), after.trim())
        }
    };
    let needle_ref = needle.as_deref();
    let containers: Vec<ElementRef<'_>> = element
        .select(&selector(container)?)
        .filter(|candidate| {
            needle_ref.is_none_or(|needle| jsoup_text(*candidate).to_lowercase().contains(needle))
        })
        .collect();
    let matched: Vec<String> = if descendant.is_empty() {
        containers.into_iter().map(jsoup_text).collect()
    } else {
        let child = selector(descendant)?;
        containers
            .into_iter()
            .flat_map(|candidate| {
                candidate
                    .select(&child)
                    .map(jsoup_text)
                    .collect::<Vec<String>>()
            })
            .collect()
    };
    if matched.is_empty() {
        Ok(None)
    } else {
        Ok(Some(matched.join(", ")))
    }
}

fn parse_chapter_date(text: &str, now_ms: i64) -> i64 {
    let parts: Vec<&str> = text.split(' ').collect();
    let Some(value) = parts.first().and_then(|part| part.parse::<i64>().ok()) else {
        return 0;
    };
    let unit = parts
        .get(1)
        .map_or("", |unit| unit.strip_suffix('s').unwrap_or(unit));
    let Some(now) = DateTime::from_timestamp_millis(now_ms) else {
        return 0;
    };
    let shifted = match unit {
        "sec" => now.checked_sub_signed(chrono::TimeDelta::seconds(value)),
        "min" => now.checked_sub_signed(chrono::TimeDelta::minutes(value)),
        "hour" => now.checked_sub_signed(chrono::TimeDelta::hours(value)),
        "day" => now.checked_sub_signed(chrono::TimeDelta::days(value)),
        "week" => now.checked_sub_signed(chrono::TimeDelta::days(value * 7)),
        "month" => i32::try_from(value)
            .ok()
            .and_then(|months| now.checked_sub_months(Months::new(months.unsigned_abs()))),
        "year" => i32::try_from(value)
            .ok()
            .and_then(|years| now.checked_sub_months(Months::new(years.unsigned_abs() * 12))),
        _ => None,
    };
    shifted.map_or(0, |date| date.timestamp_millis())
}

#[async_trait]
impl Source for NineHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Search by id with \"id:\" in front of query".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Select {
                name: "Sort by".to_owned(),
                values: [
                    "Newest",
                    "Popular Right now",
                    "Most Fapped",
                    "Most Viewed",
                    "By Title",
                ]
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
                default: 0,
            },
            Filter::Text {
                name: "Minimum Pages".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Maximum Pages".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Included Tags".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Excluded Tags".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Artist".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Group".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Parody".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Character".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "Category".to_owned(),
                default: String::new(),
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_request(
            "",
            page,
            POPULAR_SORT,
            (DEFAULT_MIN_PAGES, DEFAULT_MAX_PAGES),
            &[],
            &[],
        )
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_request(
            "",
            page,
            0,
            (DEFAULT_MIN_PAGES, DEFAULT_MAX_PAGES),
            &[],
            &[],
        )
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(id) = query.strip_prefix("id:") {
            let Some(id) = id.parse::<i64>().ok() else {
                return Ok(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                });
            };
            let manga = self.fetch_by_id(id).await?;
            return Ok(MangasPage {
                mangas: vec![to_smanga(&manga)],
                has_next_page: false,
            });
        }
        let sort = i32::try_from(selected_state(filters, SORT_POSITION).unwrap_or(0)).unwrap_or(0);
        let min_pages = text_value(filters, MIN_PAGES_POSITION)
            .and_then(|text| text.parse::<i32>().ok())
            .unwrap_or(DEFAULT_MIN_PAGES);
        let max_pages = text_value(filters, MAX_PAGES_POSITION)
            .and_then(|text| text.parse::<i32>().ok())
            .unwrap_or(DEFAULT_MAX_PAGES);
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        for (position, tag_type) in [
            (INCLUDED_POSITION, 1),
            (EXCLUDED_POSITION, 1),
            (GROUP_POSITION, 2),
            (PARODY_POSITION, 3),
            (ARTIST_POSITION, 4),
            (CHARACTER_POSITION, 5),
            (CATEGORY_POSITION, 6),
        ] {
            let Some(text) = text_value(filters, position).filter(|text| !text.trim().is_empty())
            else {
                continue;
            };
            let tags = self.get_tags(&text, tag_type).await?;
            if position == EXCLUDED_POSITION {
                excluded.extend(tags);
            } else {
                included.extend(tags);
            }
        }
        self.search_request(
            query,
            page,
            sort,
            (min_pages, max_pages),
            &included,
            &excluded,
        )
        .await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(Self::manga_url(&manga)))
            .await?
            .success()?;
        let path = Url::parse(&response.url)
            .map_or_else(|_| manga.url.clone(), |url| url.path().to_owned());
        let document = Html::parse_document(&response.text());
        Self::parse_details(&mut manga, &document)?;
        manga.initialized = true;
        let time = document
            .select(&selector("div#info div time")?)
            .next()
            .map_or_else(String::new, jsoup_text);
        let chapter = SChapter {
            url: path,
            name: "Chapter".to_owned(),
            date_upload: parse_chapter_date(&time, (self.now)()),
            ..SChapter::default()
        };
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_id = chapter
            .url
            .split_once("/g/")
            .map_or(chapter.url.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .ok_or_else(|| SourceError::Other("missing manga id".to_owned()))?
            .parse::<i64>()
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let manga = self.fetch_by_id(manga_id).await?;
        Ok((1..=manga.total_page)
            .map(|page| Page {
                index: page - 1,
                url: String::new(),
                image_url: Some(format!("{}{page}.jpg", manga.image_server)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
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

fn selected_state(filters: &[FilterChange], position: i32) -> Option<usize> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

fn text_value(filters: &[FilterChange], position: i32) -> Option<String> {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_bodies_keep_the_field_order() {
        assert_eq!(
            search_body("", 0, 2, (1, 50), &[], &[]),
            "{\"search\":{\"text\":\"\",\"page\":0,\"sort\":2,\"pages\":{\"range\":[1,50]},\"tag\":{\"items\":{\"included\":[],\"excluded\":[]}}}}"
        );
        assert_eq!(
            search_body("a \"b\"", 3, 0, (0, 2_000), &[], &[]),
            "{\"search\":{\"text\":\"a \\\"b\\\"\",\"page\":3,\"sort\":0,\"pages\":{\"range\":[0,2000]},\"tag\":{\"items\":{\"included\":[],\"excluded\":[]}}}}"
        );
    }

    #[test]
    fn tags_omit_the_default_type() {
        let tags = vec![
            Tag {
                id: 3,
                name: "Big Breasts".to_owned(),
                kind: 1,
            },
            Tag {
                id: 4,
                name: "Ahegao".to_owned(),
                kind: 6,
            },
        ];
        assert_eq!(
            tags_json(&tags),
            "{\"id\":3,\"name\":\"Big Breasts\"},{\"id\":4,\"name\":\"Ahegao\",\"type\":6}"
        );
    }

    #[test]
    fn chapter_dates_are_relative_to_now() {
        assert_eq!(
            parse_chapter_date("3 days ago", 1_700_000_000_000),
            1_700_000_000_000 - 3 * 86_400_000
        );
        assert_eq!(
            parse_chapter_date("2 weeks ago", 1_700_000_000_000),
            1_700_000_000_000 - 14 * 86_400_000
        );
        assert_eq!(parse_chapter_date("", 1), 0);
    }

    #[test]
    fn thumbnails_use_image_server() {
        let manga = Manga {
            id: 42,
            total_page: 10,
            title: "Example".to_owned(),
            image_server: "https://cdn.example/42/".to_owned(),
        };
        assert_eq!(
            to_smanga(&manga).thumbnail_url.as_deref(),
            Some("https://cdn.example/42/1.jpg")
        );
    }

    #[test]
    fn details_replace_cover_with_first_page() {
        let html = Html::parse_document(
            r#"<html><head><meta property="og:image" content="https://cdn.example/42/cover.jpg"></head><body><div id="bigcontainer"><h1>Title</h1></div></body></html>"#,
        );
        let mut manga = SManga {
            url: "/g/42".to_owned(),
            ..SManga::default()
        };
        NineHentai::parse_details(&mut manga, &html).unwrap();
        assert_eq!(
            manga.thumbnail_url.as_deref(),
            Some("https://cdn.example/42/1.jpg")
        );
    }
}
