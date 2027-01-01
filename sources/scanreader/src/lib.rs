mod html;
mod parse;
pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{doc_base_url, select_first};
use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct ScanReader {
    config: Site,
    info: SourceInfo,
    net: Net,
}

fn other(error: impl std::fmt::Display) -> SourceError {
    SourceError::Other(error.to_string())
}

fn request_url(raw: &str) -> String {
    Url::parse(raw).map_or_else(|_| raw.to_owned(), |url| url.to_string())
}

impl ScanReader {
    #[must_use]
    pub fn new(config: Site, net: Net, _now: Clock) -> Self {
        let info = SourceInfo {
            id: config.id,
            name: config.name.clone(),
            lang: config.lang.clone(),
            supports_latest: true,
            is_configurable: false,
            display_name: format!("{} ({})", config.name, config.lang.to_uppercase()),
            base_url: Some(config.base_url.clone()),
            home_url: Some(config.base_url.clone()),
        };
        Self { config, info, net }
    }

    fn root(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    fn base(&self) -> Result<Url, SourceError> {
        Url::parse(self.root()).map_err(other)
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.root(), manga.url)
    }

    fn chapter_url(&self, chapter: &SChapter) -> String {
        format!("{}{}", self.root(), chapter.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(Request::get(request_url(url)))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_text(&self, url: &str) -> Result<String, SourceError> {
        let response = self
            .net
            .send(Request::get(request_url(url)))
            .await?
            .success()?;
        Ok(response.text())
    }

    async fn popular_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let root = self.root();
        let (url, css) = match page {
            1 => (format!("{root}/"), "div.popular-section div.manga-card"),
            2 => (format!("{root}/bibliotheque/?sort=views"), "div.manga-card"),
            _ => (
                format!("{root}/bibliotheque/page/{}/?sort=views", page - 1),
                "div.manga-card",
            ),
        };
        let (doc, base) = self.get_doc(&url).await?;
        let mangas = parse::cards(&doc, &base, css);
        let has_next_page = if page > 1 {
            select_first(doc.root_element(), "a.pagination-next").is_some()
        } else {
            !mangas.is_empty()
        };
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest_page(&self, page: i32) -> Result<MangasPage, SourceError> {
        let root = self.root();
        let url = if page > 1 {
            format!("{root}/dernieres-sorties/page/{page}/")
        } else {
            format!("{root}/dernieres-sorties/")
        };
        let (doc, base) = self.get_doc(&url).await?;
        Ok(MangasPage {
            mangas: parse::latest_cards(&doc, &base),
            has_next_page: select_first(doc.root_element(), "a.pagination-next").is_some(),
        })
    }

    async fn search_page(&self, query: &str) -> Result<MangasPage, SourceError> {
        let mut url = self.base()?;
        url.query_pairs_mut()
            .append_pair("s", query.trim())
            .append_pair("post_type", "manga");
        let (doc, base) = self.get_doc(url.as_str()).await?;
        Ok(MangasPage {
            mangas: parse::cards(&doc, &base, "div.manga-card"),
            has_next_page: false,
        })
    }

    async fn chapters_for(
        &self,
        ajax: (String, String),
        manga_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let (manga_id, nonce) = ajax;
        let (content_type, body) = multipart(&[
            ("action", "load_protected_chapters_html".to_owned()),
            ("manga_id", manga_id),
            ("nonce", nonce),
        ]);
        let url = format!("{}/wp-admin/admin-ajax.php", self.root());
        let response = self
            .net
            .send(
                Request::post(url, body)
                    .header("Content-Type", content_type)
                    .header("Referer", manga_url)
                    .header("X-Requested-With", "XMLHttpRequest"),
            )
            .await?
            .success()?;
        let html = parse::ajax_html(&response.text());
        if matches!(html.trim(), "0" | "-1") {
            return Ok(Vec::new());
        }
        Ok(parse::chapters(&html, &self.base()?))
    }

    async fn update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = self.manga_url(&manga);
        let (mut manga, ajax) = {
            let (doc, base) = self.get_doc(&manga_url).await?;
            read_manga_page(&doc, &base, manga)
        };
        let chapters = if !fetch_chapters {
            chapters
        } else if let Some(ajax) = ajax {
            self.chapters_for(ajax, &manga_url).await?
        } else {
            Vec::new()
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    pub async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = self.base()?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let slug = match segments.as_slice() {
            ["mangas", slug, ..] if !slug.trim().is_empty() => *slug,
            _ => return Ok(None),
        };
        let manga = SManga {
            url: format!("/mangas/{slug}/"),
            ..SManga::default()
        };
        Ok(Some(self.update(manga, Vec::new(), false).await?.manga))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(request_url(url)))
            .await?
            .success()?
            .into_fetched())
    }
}

fn read_manga_page(
    doc: &Html,
    base: &Url,
    mut manga: SManga,
) -> (SManga, Option<(String, String)>) {
    parse::apply_details(doc, base, &mut manga);
    let ajax = parse::ajax_params(doc);
    (manga, ajax)
}

fn multipart(parts: &[(&str, String)]) -> (String, Vec<u8>) {
    const BOUNDARY: &str = "----scanreaderFormBoundary7Mw2Kd9Qx4Ta";
    let mut body = String::new();
    for (name, value) in parts {
        let _formatted = write!(
            body,
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
    }
    let _formatted = write!(body, "--{BOUNDARY}--\r\n");
    (
        format!("multipart/form-data; boundary={BOUNDARY}"),
        body.into_bytes(),
    )
}

#[async_trait]
impl Source for ScanReader {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.popular_page(page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.latest_page(page).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(match self.manga_by_url(&url).await? {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        self.search_page(query).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.update(manga, chapters, fetch_chapters).await
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let body = self.get_text(&self.chapter_url(chapter)).await?;
        parse::pages(&body)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| other("missing image URL"))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multipart_body_carries_each_part() {
        let (content_type, body) = multipart(&[("action", "x".to_owned())]);
        assert!(content_type.starts_with("multipart/form-data; boundary="));
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"action\"\r\n\r\nx\r\n"));
        assert!(text.ends_with("--\r\n"));
    }

    #[test]
    fn request_urls_are_percent_encoded() {
        assert_eq!(
            request_url("https://scanreader.net/mangas/a♡/"),
            "https://scanreader.net/mangas/a%E2%99%A1/"
        );
    }
}
