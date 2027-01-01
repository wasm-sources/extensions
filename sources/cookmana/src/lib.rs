#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::TimeZone;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use url::Url;

const BASE: &str = "https://cookmana12.com";
const COVER_HOST: &str = "https://smallimage.11toon8.com";
const PRIMARY_IMAGE_HOST: &str = "www.pl3040.com";
const FALLBACK_IMAGE_HOST: &str = "www.pl4050.com";
const PAGE_SIZE: i32 = 102;
const SEARCH_PAGE_SIZE: i32 = 30;
const CHAPTER_PAGE_SIZE: i32 = 2000;
const SORT_OPTIONS: &[(&str, &str); 2] =
    &[("인기", "/api/popular/list"), ("최신", "/api/lastest/list")];

pub struct Cookmana {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<String>>>,
    base: Mutex<String>,
}

#[derive(Deserialize)]
struct ListDto {
    #[serde(rename = "last_page")]
    last_page: i32,
    data: Vec<ListItemDto>,
}

#[derive(Deserialize)]
struct ListItemDto {
    id: String,
    title: String,
    src: Option<String>,
    tags: Option<String>,
    author: Option<String>,
}

#[derive(Deserialize)]
struct SearchDto {
    data: SearchDataDto,
}

#[derive(Deserialize)]
struct SearchDataDto {
    total: i32,
    list: Vec<SearchItemDto>,
}

#[derive(Deserialize)]
struct SearchItemDto {
    id: String,
    title: String,
    tags: Option<String>,
    author: Option<String>,
}

#[derive(Deserialize)]
struct EpisodeListDto {
    #[serde(rename = "last_page")]
    last_page: i32,
    data: Vec<EpisodeItemDto>,
}

#[derive(Deserialize)]
struct EpisodeItemDto {
    id: String,
    title: String,
    datetime: Option<String>,
}

#[derive(Deserialize)]
struct DetailDto {
    data: Option<DetailDataDto>,
}

#[derive(Deserialize)]
struct DetailDataDto {
    folder3: String,
    urls: String,
    #[serde(rename = "parentId")]
    parent_id: Option<String>,
}

fn absolute_url(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_owned()
    }
}

fn genre_list(tags: Option<&str>) -> Option<String> {
    tags.map(|tags| {
        tags.split(',')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(", ")
    })
}

fn listed(
    id: &str,
    title: &str,
    thumbnail_url: Option<String>,
    tags: Option<&str>,
    author: Option<&str>,
) -> SManga {
    SManga {
        url: format!("/episode/{id}"),
        title: Some(title.to_owned()),
        thumbnail_url,
        author: author.map(str::to_owned),
        genre: genre_list(tags),
        ..SManga::default()
    }
}

impl ListItemDto {
    fn to_manga(&self) -> SManga {
        listed(
            &self.id,
            &self.title,
            self.src.as_deref().map(absolute_url),
            self.tags.as_deref(),
            self.author.as_deref(),
        )
    }
}

impl SearchItemDto {
    fn to_manga(&self) -> SManga {
        listed(
            &self.id,
            &self.title,
            Some(format!("{COVER_HOST}/data/toon_category/{}.webp", self.id)),
            self.tags.as_deref(),
            self.author.as_deref(),
        )
    }
}

impl EpisodeItemDto {
    fn to_chapter(&self, parent: &str) -> SChapter {
        let title = compose_hangul(&self.title);
        let parent = compose_hangul(parent);
        let rest = title
            .strip_prefix(format!("{parent} ").as_str())
            .unwrap_or(title.as_str());
        let name = rest.strip_prefix(parent.as_str()).unwrap_or(rest);
        SChapter {
            url: format!("/detail/{}", self.id),
            name: name.to_owned(),
            date_upload: upload_millis(self.datetime.as_deref()),
            ..SChapter::default()
        }
    }
}

fn upload_millis(datetime: Option<&str>) -> i64 {
    let seoul = chrono::FixedOffset::east_opt(9 * 3600);
    datetime
        .and_then(|text| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok())
        .and_then(|naive| seoul?.from_local_datetime(&naive).single())
        .map_or(0, |date| date.timestamp_millis())
}

fn compose_pair(first: char, second: char) -> Option<char> {
    let (a, b) = (u32::from(first), u32::from(second));
    let code = if (0x1100..0x1113).contains(&a) && (0x1161..0x1176).contains(&b) {
        0xAC00 + ((a - 0x1100) * 21 + (b - 0x1161)) * 28
    } else if (0xAC00..0xD7A4).contains(&a)
        && (a - 0xAC00) % 28 == 0
        && (0x11A8..0x11C3).contains(&b)
    {
        a + (b - 0x11A7)
    } else {
        return None;
    };
    char::from_u32(code)
}

fn compose_hangul(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        match out.last().and_then(|&last| compose_pair(last, ch)) {
            Some(syllable) => {
                if let Some(slot) = out.last_mut() {
                    *slot = syllable;
                }
            }
            None => out.push(ch),
        }
    }
    out.into_iter().collect()
}

fn is_cookmana_host(host: Option<&str>) -> bool {
    host.and_then(|host| host.strip_prefix("cookmana")?.strip_suffix(".com"))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn cover_url(style: &str) -> Option<&str> {
    let rest = style.split_once("url('")?.1;
    rest.split_once("')")
        .map(|(url, _)| url)
        .filter(|url| !url.is_empty())
}

fn select<'a>(document: &'a Html, css: &str) -> Vec<ElementRef<'a>> {
    match Selector::parse(css) {
        Ok(selector) => document.select(&selector).collect(),
        Err(_) => Vec::new(),
    }
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn first_text(document: &Html, css: &str) -> Option<String> {
    select(document, css)
        .first()
        .map(|element| text(*element))
        .filter(|value| !value.is_empty())
}

fn parse_details(url: &str, document: &Html) -> Result<SManga, SourceError> {
    let title = first_text(document, ".dt-left-tt h1")
        .ok_or_else(|| SourceError::Other("title not found".into()))?;
    let genres: Vec<String> = select(document, "a[href^=\"/lastest?type=\"]")
        .into_iter()
        .map(|element| text(element).trim_start_matches('#').to_owned())
        .collect();
    let thumbnail_url = select(document, ".dt-mn-bgimg")
        .first()
        .and_then(|element| element.value().attr("style"))
        .and_then(cover_url)
        .map(absolute_url);
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        thumbnail_url,
        author: first_text(document, "a[href^=\"/author\"]"),
        description: first_text(document, ".detail-title2 p"),
        genre: (!genres.is_empty()).then(|| genres.join(", ")),
        initialized: true,
        ..SManga::default()
    })
}

fn select_index(filters: &[FilterChange], position: usize) -> Option<usize> {
    filters
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(position))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
}

impl Cookmana {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        let name = "Cookmana";
        Self {
            net,
            genres: Mutex::new(None),
            base: Mutex::new(BASE.into()),
            info: SourceInfo {
                id: 661_147_347_145_612_262,
                name: name.into(),
                lang: lang.into(),
                display_name: format!("{name} ({})", lang.to_uppercase()),
                supports_latest: true,
                is_configurable: true,
                base_url: Some(BASE.into()),
                home_url: Some(BASE.into()),
            },
        }
    }

    fn base(&self) -> String {
        self.base.lock().map_or_else(|_| BASE.into(), |s| s.clone())
    }

    fn endpoint(&self, path: &str, query: &[(&str, String)]) -> Result<String, SourceError> {
        let mut url = Url::parse(&format!("{}{path}", self.base()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url.to_string())
    }

    async fn api<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn document(&self, url: &str) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&String::from_utf8_lossy(
            &response.body,
        )))
    }

    fn loaded_genres(&self) -> Option<Vec<String>> {
        let names = self.genres.lock().ok()?.clone()?;
        (!names.is_empty()).then_some(names)
    }

    async fn load_genres(&self) -> Result<(), SourceError> {
        let document = self.document(&format!("{}/lastest", self.base())).await?;
        let names: Vec<String> = select(&document, ".typeSwitch button")
            .into_iter()
            .map(text)
            .collect();
        if let Ok(mut slot) = self.genres.lock() {
            *slot = Some(names);
        }
        Ok(())
    }

    async fn list(&self, page: i32, path: &str, genre: usize) -> Result<MangasPage, SourceError> {
        let url = self.endpoint(
            path,
            &[
                ("page", page.to_string()),
                ("type", genre.to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
            ],
        )?;
        let list: ListDto = self.api(&url).await?;
        Ok(MangasPage {
            mangas: list.data.iter().map(ListItemDto::to_manga).collect(),
            has_next_page: page < list.last_page,
        })
    }

    async fn search_text(&self, page: i32, query: &str) -> Result<MangasPage, SourceError> {
        let url = self.endpoint(
            "/api/search",
            &[
                ("key", query.to_owned()),
                ("page", page.to_string()),
                ("pageSize", SEARCH_PAGE_SIZE.to_string()),
            ],
        )?;
        let result: SearchDto = self.api(&url).await?;
        Ok(MangasPage {
            mangas: result
                .data
                .list
                .iter()
                .map(SearchItemDto::to_manga)
                .collect(),
            has_next_page: page * SEARCH_PAGE_SIZE < result.data.total,
        })
    }

    async fn manga_from_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let segments: Vec<&str> = match url.path_segments() {
            Some(parts) => parts.collect(),
            None => Vec::new(),
        };
        let id = match segments.as_slice() {
            ["episode", id] => (*id).to_owned(),
            ["detail", chapter] => {
                let detail: DetailDto = self
                    .api(&self.endpoint(&format!("/api/detail/{chapter}"), &[])?)
                    .await?;
                match detail.data.and_then(|data| data.parent_id) {
                    Some(id) => id,
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let manga = SManga {
            url: format!("/episode/{id}"),
            ..SManga::default()
        };
        Ok(Some(
            self.manga_update(manga, vec![], true, false).await?.manga,
        ))
    }

    async fn chapter_list(&self, id: &str, parent: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 1;
        loop {
            let url = self.endpoint(
                &format!("/api/episode/list/{id}"),
                &[
                    ("page", page.to_string()),
                    ("order", "desc".to_owned()),
                    ("pageSize", CHAPTER_PAGE_SIZE.to_string()),
                ],
            )?;
            let list: EpisodeListDto = self.api(&url).await?;
            chapters.extend(list.data.iter().map(|item| item.to_chapter(parent)));
            if page >= list.last_page {
                break;
            }
            page += 1;
        }
        Ok(chapters)
    }
}

fn sort_filter() -> Filter {
    Filter::Select {
        name: "정렬".into(),
        values: SORT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).into())
            .collect(),
        default: 0,
    }
}

#[async_trait]
impl Source for Cookmana {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let first = self.loaded_genres().is_none();
        let _preload = self.load_genres().await;
        let mut out = vec![Filter::Header {
            name: "검색어 입력 시 필터는 무시됩니다".into(),
        }];
        let genres = if first { None } else { self.loaded_genres() };
        if let Some(values) = genres {
            out.push(Filter::Select {
                name: "장르".into(),
                values,
                default: 0,
            });
        }
        out.push(sort_filter());
        if first {
            out.push(Filter::Separator {
                name: String::new(),
            });
            out.push(Filter::Header {
                name: "Tap 'Reset' to load filters".into(),
            });
        }
        Ok(out)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::EditTextPreference {
            key: Some("overrideBaseUrl".into()),
            title: Some("Custom Base URL".into()),
            summary: Some(self.base()),
            visible: true,
            enabled: true,
            current_value: Some(self.base()),
            default: Some(BASE.into()),
            dialog_title: Some("Custom Base URL".into()),
            dialog_message: Some("Leave blank to use the default URL.".into()),
            text: None,
        }])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, SORT_OPTIONS[0].1, 0).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(page, SORT_OPTIONS[1].1, 0).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
            && is_cookmana_host(url.host_str())
            && let Some(manga) = self.manga_from_url(&url).await?
        {
            return Ok(MangasPage {
                mangas: vec![manga],
                has_next_page: false,
            });
        }
        if !query.trim().is_empty() {
            return self.search_text(page, query).await;
        }
        if !filters.is_empty() && self.loaded_genres().is_none() {
            let _preload = self.load_genres().await;
        }
        let genres_loaded = self.loaded_genres().is_some();
        let genre = if genres_loaded {
            select_index(filters, 1)
        } else {
            None
        };
        let sort_position = if genres_loaded { 2 } else { 1 };
        let path = match select_index(filters, sort_position) {
            Some(1) => SORT_OPTIONS[1].1,
            _ => SORT_OPTIONS[0].1,
        };
        self.list(page, path, genre.unwrap_or(0)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let id = manga.url.rsplit('/').next().unwrap_or_default().to_owned();
        let details = {
            let document = self
                .document(&format!("{}{}", self.base(), manga.url))
                .await?;
            parse_details(&manga.url, &document)?
        };
        let chapters = if fetch_chapters {
            let parent = details.title.clone().unwrap_or_default();
            self.chapter_list(&id, &parent).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters,
            related: None,
        })
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let id = chapter.url.rsplit('/').next().unwrap_or_default();
        let detail: DetailDto = self
            .api(&self.endpoint(&format!("/api/detail/{id}"), &[])?)
            .await?;
        let data = detail
            .data
            .ok_or_else(|| SourceError::Other("Chapter not found".into()))?;
        Ok(data
            .urls
            .split(',')
            .filter(|item| !item.trim().is_empty())
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "https://{PRIMARY_IMAGE_HOST}/kr{}/{}",
                    data.folder3,
                    item.rsplit('/').next().unwrap_or_default()
                )),
                music_key: None,
            })
            .collect())
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(text)) = (position, value) {
            let next = if text.trim().is_empty() {
                Some(BASE.to_owned())
            } else {
                Url::parse(text.trim())
                    .ok()
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map(|u| u.origin().ascii_serialization())
            };
            if let Some(next) = next
                && let Ok(mut base) = self.base.lock()
            {
                *base = next;
            }
        }
        self.preferences().await
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<tokio::sync::mpsc::Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = match self.fetch_thumbnail(&url).await {
            Ok(fetched) => fetched,
            Err(_) => {
                self.fetch_thumbnail(&url.replacen(PRIMARY_IMAGE_HOST, FALLBACK_IMAGE_HOST, 1))
                    .await?
            }
        };
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_conjoining_jamo_into_syllables() {
        assert_eq!(compose_hangul("\u{110B}\u{1167}\u{11AF}"), "열");
        assert_eq!(compose_hangul("\u{110B}\u{1167}"), "여");
        assert_eq!(compose_hangul("ab 열"), "ab 열");
    }

    #[tokio::test]
    async fn genres_load_on_reset() {
        let tape =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../record/cookmana/ko/tape");
        let source = Cookmana::new("ko", Net::Tape(tape), Arc::new(|| 0));
        let first = source.filters().await.unwrap();
        assert!(matches!(first.last(), Some(Filter::Header { .. })));
        let reset = source.filters().await.unwrap();
        assert!(
            matches!(reset.get(1).unwrap(), Filter::Select { name, values, .. } if name == "장르" && !values.is_empty())
        );
    }
}
