#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod dto;
mod image;
mod proto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::Entry;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://manga-one.com";
const API_URL: &str = "https://manga-one.com/api/client";
const SOURCE_ID: i64 = 7_948_822_981_386_785_924;
const HIDE_LOCKED_PREF_KEY: &str = "hide_locked";
const FILTER_FETCH_HINT: &str = "「リセット」をタップしてフィルターを読み込む";
const ALL_CATEGORY: &str = "すべて";

pub struct Mangaone {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_locked: Mutex<bool>,
}

impl Mangaone {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Manga One".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Manga One ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_locked: Mutex::new(false),
        }
    }

    fn hides_locked(&self) -> bool {
        self.hide_locked.lock().is_ok_and(|guard| *guard)
    }

    fn preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(HIDE_LOCKED_PREF_KEY.to_owned()),
            title: Some("Hide Locked Chapters".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.hides_locked()),
            default: false,
        }]
    }

    async fn get_fields(&self, url: String) -> Result<Vec<u8>, SourceError> {
        let response = self
            .net
            .send(Request::get(url).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        Ok(response.body)
    }

    async fn post_fields(&self, url: String) -> Result<Vec<u8>, SourceError> {
        let request = Request::post(url, Vec::new()).header("X-Requested-With", "XMLHttpRequest");
        let response = self.net.send(request).await?.success()?;
        Ok(response.body)
    }
}

fn api_url(params: &[(&str, &str)]) -> String {
    let query: Vec<String> = params
        .iter()
        .map(|(key, value)| format!("{key}={}", encode_query(value)))
        .collect();
    format!("{API_URL}?{}", query.join("&"))
}

fn encode_query(value: &str) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn to_manga(entry: &Entry) -> SManga {
    SManga {
        url: entry.id.to_string(),
        title: Some(entry.name.clone()),
        thumbnail_url: entry.cover.clone(),
        ..SManga::default()
    }
}

fn collapse_ascii_whitespace(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending = false;
    for character in raw.chars() {
        if character.is_ascii_whitespace() {
            pending = true;
            continue;
        }
        if pending && !out.is_empty() {
            out.push(' ');
        }
        pending = false;
        out.push(character);
    }
    out
}

fn fragment_text(html: &str) -> String {
    let fragment = scraper::Html::parse_fragment(html);
    let raw: String = fragment.root_element().text().collect();
    collapse_ascii_whitespace(&raw)
}

fn chapter_from(fields: &dto::Chapters, title_id: &str) -> SChapter {
    let locked = fields.points.as_ref().is_some_and(dto::Points::is_locked);
    let lock = if locked { "\u{1f512} " } else { "" };
    let name = match fields.sub_name.as_deref() {
        Some(sub_name) => format!("{} - {sub_name}", fields.title),
        None => fields.title.clone(),
    };
    let mut memo = Map::new();
    memo.insert("titleId".to_owned(), Value::String(title_id.to_owned()));
    SChapter {
        url: fields.id.to_string(),
        name: format!("{lock}{name}"),
        date_upload: date::parse_date(fields.date.as_deref()),
        memo,
        ..SChapter::default()
    }
}

fn title_id_from(chapter: &SChapter) -> String {
    chapter
        .memo
        .get("titleId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

#[async_trait]
impl Source for Mangaone {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        }])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Self::preferences(self))
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_locked.lock()
        {
            *guard = value;
        }
        Ok(Self::preferences(self))
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let body = self.get_fields(api_url(&[("rq", "ranking")])).await?;
        let fields = proto::parse(&body);
        let lists = dto::ranking_lists(&fields);
        let mangas = lists
            .iter()
            .find(|list| proto::string(list, 2) == Some(ALL_CATEGORY))
            .map_or_else(Vec::new, |list| {
                dto::ranking_titles(list).iter().map(to_manga).collect()
            });
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let body = self.get_fields(api_url(&[("rq", "rensai")])).await?;
        let fields = proto::parse(&body);
        let lists = proto::messages(&fields, 1);
        let day = date::jst_day_index((self.now)());
        let mangas = lists.get(day).map_or_else(Vec::new, |list| {
            dto::response_list_titles(list)
                .iter()
                .map(to_manga)
                .collect()
        });
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let params: Vec<(&str, &str)> = if query.trim().is_empty() {
            vec![("rq", "title/search")]
        } else {
            vec![("rq", "title/search"), ("query", query)]
        };
        let body = self.post_fields(api_url(&params)).await?;
        let fields = proto::parse(&body);
        let mangas = dto::response_list_titles(&fields)
            .iter()
            .map(to_manga)
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title_id = manga.url.clone();
        let updated = if fetch_details {
            let params = [("rq", "viewer_v2"), ("title_id", manga.url.as_str())];
            let body = self.post_fields(api_url(&params)).await?;
            let fields = proto::parse(&body);
            let details = dto::details(&fields)
                .ok_or_else(|| SourceError::Other("missing manga details".to_owned()))?;
            SManga {
                title: Some(details.name),
                author: details.authors,
                description: details.info_text.as_deref().map(fragment_text),
                thumbnail_url: details.thumbnail,
                initialized: true,
                ..SManga::default()
            }
        } else {
            manga
        };

        let chapter_list = if fetch_chapters {
            let params = [
                ("rq", "viewer/chapter_list"),
                ("title_id", title_id.as_str()),
                ("page", "1"),
                ("limit", "9999"),
                ("sort_type", "desc"),
                ("type", "chapter"),
            ];
            let body = self.get_fields(api_url(&params)).await?;
            let fields = proto::parse(&body);
            let hide_locked = self.hides_locked();
            dto::chapters(&fields)
                .iter()
                .filter(|chapter| {
                    !hide_locked || !chapter.points.as_ref().is_some_and(dto::Points::is_locked)
                })
                .map(|chapter| chapter_from(chapter, &title_id))
                .collect()
        } else {
            chapters
        };

        Ok(MangaUpdate {
            manga: updated,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/title/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| {
                Some(format!(
                    "{BASE_URL}/manga/{}/chapter/{}",
                    title_id_from(chapter),
                    chapter.url
                ))
            })
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let title_id = title_id_from(chapter);
        let params = [
            ("rq", "viewer_v2"),
            ("title_id", title_id.as_str()),
            ("chapter_id", chapter.url.as_str()),
        ];
        let body = self.post_fields(api_url(&params)).await?;
        let fields = proto::parse(&body);
        let viewer = dto::viewer(&fields);
        if viewer.pages.is_empty() {
            return Err(SourceError::Other(
                "Log in via WebView and rent or purchase this chapter to read.".to_owned(),
            ));
        }
        Ok(viewer
            .pages
            .iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{url}#{}:{}", viewer.key, viewer.iv)),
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fragment = Url::parse(&url)
            .ok()
            .and_then(|url| url.fragment().map(str::to_owned));
        let response = self.net.send(Request::get(url)).await?.success()?;
        let fetched = match fragment
            .as_deref()
            .and_then(|fragment| fragment.split_once(':'))
        {
            Some((key, iv)) => Fetched {
                content_type: response
                    .header("content-type")
                    .unwrap_or("image/jpeg")
                    .to_owned(),
                body: image::decrypt(key, iv, &response.body)?,
            },
            None => response.into_fetched(),
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_urls_percent_encode_the_request_names() {
        assert_eq!(
            api_url(&[("rq", "viewer/chapter_list")]),
            "https://manga-one.com/api/client?rq=viewer%2Fchapter_list"
        );
        assert_eq!(
            api_url(&[("rq", "title/search"), ("query", "a b")]),
            "https://manga-one.com/api/client?rq=title%2Fsearch&query=a%20b"
        );
    }

    #[test]
    fn fragment_text_collapses_only_ascii_whitespace() {
        assert_eq!(fragment_text("a\nb\t c"), "a b c");
        assert_eq!(fragment_text("a\u{3000}\n\nb"), "a\u{3000} b");
    }
}
