#[cfg(target_arch = "wasm32")]
mod wasm;

mod date;
mod filters;
mod nextjs;
mod parse;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use scraper::Html;
use serde_json::Value;
use tokio::sync::mpsc::Sender;

use crate::parse::{
    ChapterList, MangaDetails, PageList, comic_series_json, doc_base_url, has_html_payload,
    html_payload, is_comic_series, is_status_badge, manga_list, parse_status,
    status_badge_from_body, status_text, updated_date,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://wurmz.net";
const SOURCE_ID: i64 = 925_868_633_785_419_090;

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

pub struct Wurmz {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Wurmz {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Wurmz".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Wurmz ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    fn encode(value: &str) -> String {
        utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
    }

    fn list_url(params: &[(&str, String)]) -> String {
        if params.is_empty() {
            return format!("{BASE_URL}/semua-komik");
        }
        let query = params
            .iter()
            .map(|(key, value)| format!("{}={}", Self::encode(key), Self::encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{BASE_URL}/semua-komik?{query}")
    }

    async fn get_html(&self, url: &str) -> Result<(Html, url::Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_list(&self, params: &[(&str, String)]) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_html(&Self::list_url(params)).await?;
        let (mangas, has_next_page) = manga_list(&doc, &base)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    fn rsc_url(path: &str) -> String {
        format!("{BASE_URL}{path}?_rsc=")
    }

    async fn get_rsc(&self, path: &str) -> Result<String, SourceError> {
        Ok(self
            .net
            .send(Request::get(Self::rsc_url(path)))
            .await?
            .success()?
            .text())
    }
}

fn details_from_body(body: &str) -> Result<MangaDetails, SourceError> {
    let details = if let Some(found) = nextjs::extract_nextjs_rsc(body, &is_comic_series) {
        serde_json::from_value::<MangaDetails>(found).ok()
    } else if let Some(found) = nextjs::extract_nextjs_rsc(body, &has_html_payload) {
        html_payload(&found).and_then(|html| serde_json::from_str::<MangaDetails>(html).ok())
    } else {
        comic_series_json(body).and_then(|json| serde_json::from_str::<MangaDetails>(json).ok())
    };
    details.ok_or_else(|| SourceError::Other("Gagal memproses detail komik".to_owned()))
}

fn status_from_body(body: &str) -> String {
    nextjs::extract_nextjs_rsc(body, &is_status_badge)
        .as_ref()
        .and_then(status_text)
        .map(str::to_owned)
        .or_else(|| status_badge_from_body(body))
        .unwrap_or_default()
}

fn chapters_from_body(body: &str, manga_url: &str, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let found = nextjs::extract_nextjs_rsc(body, &is_chapter_list)
        .ok_or_else(|| SourceError::Other("Gagal memproses daftar chapter".to_owned()))?;
    let list: ChapterList =
        serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut chapters = list.to_chapters(manga_url);
    if let Some(raw) = updated_date(body)
        && let Some(first) = chapters.first_mut()
    {
        first.date_upload = date::parse_date(&raw, now);
    }
    Ok(chapters)
}

fn is_page_list(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key("images"))
}

fn is_chapter_list(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.contains_key("chapters"))
}

fn extract_pages(response: &Response) -> Result<Option<Value>, SourceError> {
    let content_type = response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map_or("", |(_, value)| value.as_str());
    let body = response.text();
    if content_type.contains("text/x-component") {
        Ok(nextjs::extract_nextjs_rsc(&body, &is_page_list))
    } else {
        Ok(nextjs::extract_nextjs_html(&body, &is_page_list)?)
    }
}

#[async_trait]
impl Source for Wurmz {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filters::filters())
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
        self.get_list(&[
            ("sort", "popular_all".to_owned()),
            ("page", page.to_string()),
        ])
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_list(&[("sort", "update".to_owned()), ("page", page.to_string())])
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let mut params: Vec<(&str, String)> = Vec::new();
        if !query.is_empty() {
            params.push(("q", query.to_owned()));
        }
        if page > 1 {
            params.push(("page", page.to_string()));
        }
        let sort =
            filters::selected(changes, filters::SORT_POSITION, filters::SORTS).unwrap_or("update");
        params.push(("sort", sort.to_owned()));
        if let Some(kind) = filters::selected(changes, filters::TYPE_POSITION, filters::TYPES)
            && !kind.is_empty()
        {
            params.push(("type", kind.to_owned()));
        }
        if let Some(status) =
            filters::selected(changes, filters::STATUS_POSITION, filters::STATUSES)
            && !status.is_empty()
        {
            params.push(("status", status.to_owned()));
        }
        if let Some(genre) = filters::selected(changes, filters::GENRE_POSITION, filters::GENRES)
            && !genre.is_empty()
        {
            params.push(("genre", genre.to_owned()));
        }
        self.get_list(&params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let body = self.get_rsc(&manga.url).await?;
        let parsed = details_from_body(&body)?;
        let status = parse_status(&status_from_body(&body));
        let details = SManga {
            status,
            ..parsed.to_smanga(&manga.url)
        };
        let updated = chapters_from_body(&body, &manga.url, (self.now)())?;
        Ok(MangaUpdate {
            manga: details,
            chapters: updated,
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
        let response = self
            .net
            .send(Request::get(Self::rsc_url(&chapter.url)))
            .await?
            .success()?;
        let found = extract_pages(&response)?
            .ok_or_else(|| SourceError::Other("Gagal memproses daftar gambar".to_owned()))?;
        let list: PageList =
            serde_json::from_value(found).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(list
            .into_urls()
            .iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.clone()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn body() -> String {
        [
            r#"0:{"a":1}"#,
            r#"34:T4c,{"@context":"https://schema.org","@type":"ComicSeries","name":"A","author":{"@type":"Person","name":"B"},"genre":["x"],"numberOfEpisodes":2}2d:["$","script"]"#,
            r#"31:["$","span",null,{"className":"status-badge","children":"Ongoing"}]]}]]}],"#,
            r#"2e:["$","$L2f",null,{"sourceSlug":"manhwa/a","chapters":[{"chapter_label":"89","chapter_sort":89},{"chapter_label":"88","chapter_sort":88}]}]"#,
        ]
        .join("\n")
    }

    #[test]
    fn details_come_out_of_the_comic_series_chunk() {
        let parsed = details_from_body(&body()).unwrap();
        assert_eq!(parsed.name, "A");
        let manga = parsed.to_smanga("/detail/manhwa/a");
        assert_eq!(manga.title.as_deref(), Some("A"));
        assert_eq!(manga.author.as_deref(), Some("B"));
        assert!(manga.initialized);
    }

    #[test]
    fn missing_details_report_the_original_message() {
        let error = details_from_body("1:\"$Sreact.fragment\"").unwrap_err();
        assert_eq!(
            SourceError::Other("Gagal memproses detail komik".to_owned()).to_string(),
            error.to_string()
        );
    }

    #[test]
    fn chapter_lists_keep_the_server_order() {
        let chapters = chapters_from_body(&body(), "/detail/manhwa/a", 0).unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters.first().unwrap().url, "/detail/manhwa/a/chapter/89");
        assert!((chapters.first().unwrap().chapter_number - 89.0).abs() < f32::EPSILON);
    }

    #[test]
    fn search_urls_follow_the_original_parameter_order() {
        assert_eq!(
            Wurmz::list_url(&[
                ("q", "love".to_owned()),
                ("page", "2".to_owned()),
                ("sort", "update".to_owned())
            ]),
            "https://wurmz.net/semua-komik?q=love&page=2&sort=update"
        );
        assert_eq!(
            Wurmz::list_url(&[("sort", "popular_all".to_owned()), ("page", "1".to_owned())]),
            "https://wurmz.net/semua-komik?sort=popular_all&page=1"
        );
        assert_eq!(
            Wurmz::rsc_url("/detail/manhwa/a/chapter/89"),
            "https://wurmz.net/detail/manhwa/a/chapter/89?_rsc="
        );
    }
}
