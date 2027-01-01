mod dto;
mod html;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::ApiResponse;
use crate::html::{abs_url, jsoup_text, selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-park.com";
const RESULT_SELECTOR: &str = "div.list div.rankingHome ul.common-list li a, \
    div.list div.series div.titles li a, div.list div.search-result ul.common-list li a";

const TYPES: &[(&str, &str, &str)] = &[
    ("(ランキング) 総合", "ranking", "all"),
    ("(ランキング) 女性", "ranking", "woman"),
    ("(ランキング) 男性", "ranking", "man"),
    ("(ランキング) 大人向け", "ranking", "adult"),
    ("月曜日", "series", "mon"),
    ("火曜日", "series", "tue"),
    ("水曜日", "series", "wed"),
    ("木曜日", "series", "thu"),
    ("金曜日", "series", "fri"),
    ("土曜日", "series", "sat"),
    ("日曜日", "series", "sun"),
    ("完", "series", "end"),
];

pub struct MangaParkPublisher {
    info: SourceInfo,
    net: Net,
}

impl MangaParkPublisher {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let display_name = format!("Manga-Park ({})", lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: 2_905_661_176_145_448_719,
                name: "Manga-Park".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name,
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn parse_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let links = selector(RESULT_SELECTOR)?;
        let titles = selector("div.info h3")?;
        let thumbs = selector("div.thumb > img")?;
        let mangas = doc
            .select(&links)
            .map(|link| {
                let title = link
                    .select(&titles)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
                Ok(SManga {
                    url: strip_domain(&abs_url(base, link, "href")),
                    title: Some(jsoup_text(title)),
                    thumbnail_url: link
                        .select(&thumbs)
                        .next()
                        .map(|img| abs_url(base, img, "src")),
                    ..SManga::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    fn details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
        let title_info_selector = selector("div.titleMain div.titleInfo")?;
        let title_info = doc
            .select(&title_info_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
        let h1 = selector("h1")?;
        let title = title_info
            .select(&h1)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let author_selector = selector("p.author")?;
        let description_selector = selector("p.explanation")?;
        let thumb_selector = selector("div.titleThumb img")?;
        let category_selector = selector("div.titleCategory ul li a")?;
        let status_selector = selector("div.tag ul li a")?;
        let genre = title_info
            .select(&category_selector)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        let status_text = title_info.select(&status_selector).next().map(jsoup_text);
        let status = match status_text.as_deref() {
            Some(text) if text.contains("完結") => 2,
            Some(text) if text.contains("更新") => 1,
            Some(text) if text.contains("休載中") => 6,
            _ => 0,
        };
        Ok(SManga {
            title: Some(jsoup_text(title)),
            author: title_info.select(&author_selector).next().map(jsoup_text),
            description: doc.select(&description_selector).next().map(jsoup_text),
            thumbnail_url: doc
                .select(&thumb_selector)
                .next()
                .map(|img| abs_url(base, img, "src")),
            genre: Some(genre),
            status,
            initialized: true,
            ..SManga::default()
        })
    }

    fn chapters(doc: &Html, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let items = selector("div.chapter ul li[data-chapter-id]")?;
        let titles = selector("p.chapterTitle")?;
        let free_badge = selector("div.free-badge img")?;
        let date_selector = selector("div.date span")?;
        let mut chapters = doc
            .select(&items)
            .map(|item| {
                let title = item
                    .select(&titles)
                    .next()
                    .ok_or_else(|| SourceError::Other("missing chapter title".to_owned()))?;
                let title = jsoup_text(title);
                let is_free = item.select(&free_badge).next().is_some();
                let mut memo = Map::new();
                memo.insert("slug".to_owned(), Value::String(manga.url.clone()));
                Ok(SChapter {
                    url: item.attr("data-chapter-id").unwrap_or_default().to_owned(),
                    name: if is_free {
                        format!("🆓 {title}")
                    } else {
                        title
                    },
                    chapter_number: item
                        .attr("data-chapter-name")
                        .and_then(|value| value.parse().ok())
                        .unwrap_or_default(),
                    scanlator: None,
                    date_upload: item
                        .select(&date_selector)
                        .next()
                        .map_or(0, |span| parse_date(&jsoup_text(span))),
                    memo,
                    ..Default::default()
                })
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        chapters.reverse();
        Ok(chapters)
    }

    fn search_url(query: &str, kind: &str, value: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        if !query.trim().is_empty() {
            url.set_path("/search/freeword");
            url.set_query(Some(&format!("key={}", query_component(query))));
        } else if kind == "ranking" {
            url.set_path("/ranking");
            url.set_query(Some(&format!("target={}", query_component(value))));
        } else {
            url.set_path(&format!("/series/{}", query_component(value)));
        }
        Ok(url)
    }

    fn type_index(filters: &[FilterChange]) -> usize {
        filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .filter(|state| *state < TYPES.len())
            .unwrap_or_default()
    }
}

fn parse_date(text: &str) -> i64 {
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y/%m/%d") else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(9 * 3600) else {
        return 0;
    };
    let Some(datetime) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    offset
        .from_local_datetime(&datetime)
        .single()
        .map_or(0, |value| value.timestamp_millis())
}

fn query_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let allowed = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
            );
        if allowed {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[async_trait]
impl Source for MangaParkPublisher {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Filter by".to_owned(),
            values: TYPES
                .iter()
                .map(|(label, _, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
        let (doc, base) = self
            .get_doc(format!("{BASE_URL}/ranking?target=all"))
            .await?;
        Self::parse_page(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}/series")).await?;
        Self::parse_page(&doc, &base)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (_, kind, value) = *TYPES
            .get(Self::type_index(filters))
            .ok_or_else(|| SourceError::Other("invalid TYPES index".to_owned()))?;
        let url = Self::search_url(query, kind, value)?;
        let (doc, base) = self.get_doc(url.into()).await?;
        Self::parse_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = format!("{BASE_URL}{}", manga.url);
        let (doc, base) = self.get_doc(url).await?;
        let details = Self::details(&doc, &base)?;
        let chapters = Self::chapters(&doc, &manga)?;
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
            .map(|chapter| {
                chapter
                    .memo
                    .get("slug")
                    .and_then(Value::as_str)
                    .map(|slug| Some(format!("{BASE_URL}{slug}")))
                    .ok_or_else(|| SourceError::Other("missing chapter slug".to_owned()))
            })
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = format!("{BASE_URL}/api/chapter/{}", chapter.url);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let parsed: ApiResponse = serde_json::from_slice(&response.body).map_err(|_error| {
            SourceError::Other("You need to purchase this chapter.".to_owned())
        })?;
        parsed
            .data
            .chapter
            .iter()
            .flat_map(|page| &page.images)
            .enumerate()
            .map(|(index, image)| {
                let mut image_url = Url::parse(&image.path)
                    .map_err(|error| SourceError::Other(format!("invalid image url: {error}")))?;
                image_url.set_fragment(Some(&image.key));
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.into()),
                    music_key: None,
                })
            })
            .collect()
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
        let response = self.net.send(Request::get(url.clone())).await?.success()?;
        let content_type = response
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or_else(
                || "application/octet-stream".to_owned(),
                |(_, value)| value.clone(),
            );
        let mut body = response.body;
        if let Some(key) = xor_key(&url) {
            xor_in_place(&mut body, &key);
        }
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(Fetched { content_type, body })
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

fn xor_key(url: &str) -> Option<Vec<u8>> {
    let fragment = Url::parse(url).ok()?.fragment()?.to_owned();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(fragment)
        .ok()?;
    (!decoded.is_empty()).then_some(decoded)
}

fn xor_in_place(body: &mut [u8], key: &[u8]) {
    for (index, byte) in body.iter_mut().enumerate() {
        if let Some(mask) = key.get(index % key.len()) {
            *byte ^= mask;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tokyo_dates() {
        assert_eq!(parse_date("2018/8/18"), 1_534_518_000_000);
        assert_eq!(parse_date("2026/12/5"), 1_796_396_400_000);
        assert_eq!(parse_date(""), 0);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn search_urls_follow_the_filter_type() {
        assert_eq!(
            MangaParkPublisher::search_url("", "ranking", "woman")
                .unwrap()
                .as_str(),
            "https://manga-park.com/ranking?target=woman"
        );
        assert_eq!(
            MangaParkPublisher::search_url("", "series", "end")
                .unwrap()
                .as_str(),
            "https://manga-park.com/series/end"
        );
        assert_eq!(
            MangaParkPublisher::search_url("love", "series", "end")
                .unwrap()
                .as_str(),
            "https://manga-park.com/search/freeword?key=love"
        );
    }

    #[test]
    fn query_components_encode_like_okhttp() {
        assert_eq!(query_component("a b"), "a%20b");
        assert_eq!(query_component("a&b=c"), "a%26b%3Dc");
        assert_eq!(query_component("日本語"), "%E6%97%A5%E6%9C%AC%E8%AA%9E");
    }

    #[test]
    fn type_index_falls_back_to_the_default() {
        assert_eq!(MangaParkPublisher::type_index(&[]), 0);
        let change = |state: i32| FilterChange {
            position: 0,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(MangaParkPublisher::type_index(&[change(11)]), 11);
        assert_eq!(MangaParkPublisher::type_index(&[change(99)]), 0);
    }

    #[test]
    fn xor_uses_the_base64_fragment_as_a_cyclic_key() {
        let url = "https://manga-park.com/i.jpg.enc?x=1#a2V5";
        assert_eq!(xor_key(url).as_deref(), Some(&b"key"[..]));
        assert_eq!(xor_key("https://manga-park.com/i.jpg"), None);
        let mut body = vec![0x00, 0x01, 0x02, 0x03];
        xor_in_place(&mut body, b"key");
        assert_eq!(body, vec![0x6b, 0x64, 0x7b, 0x68]);
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
