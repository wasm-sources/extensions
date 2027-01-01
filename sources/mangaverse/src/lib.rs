pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod parse;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use url::Url;

use crate::sites::Site;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct Mangaverse {
    site: Site,
    info: SourceInfo,
    net: Net,
    site_lang: String,
    grid_nonce: Mutex<Option<String>>,
}

impl Mangaverse {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let site_lang = site.lang.to_lowercase();
        Self::build(site, net, now, site_lang)
    }

    #[must_use]
    pub fn with_primary_lang(site: Site, net: Net, now: Clock) -> Self {
        let site_lang = site.lang.split('-').next().unwrap_or_default().to_owned();
        Self::build(site, net, now, site_lang)
    }

    fn build(site: Site, net: Net, _now: Clock, site_lang: String) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: false,
            is_configurable: false,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(format!("{}/{site_lang}/", site.base_url)),
        };
        Self {
            site,
            info,
            net,
            site_lang,
            grid_nonce: Mutex::new(None),
        }
    }

    fn lang_url(&self) -> String {
        format!("{}/{}/", self.site.base_url, self.site_lang)
    }

    fn site_base(&self) -> Result<Url, SourceError> {
        Url::parse(&self.site.base_url).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn send(&self, mut request: Request) -> Result<Response, SourceError> {
        request.url = html::encode(&request.url)?;
        self.net.send(request).await?.success()
    }

    async fn fetch(&self, url: String) -> Result<(String, Url), SourceError> {
        let response = self.send(Request::get(url)).await?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((response.text(), base))
    }

    async fn load_more(
        &self,
        nonce: &str,
        from: &str,
        params: &[(&str, &str)],
    ) -> Result<parse::LoadMoreData, SourceError> {
        let body = self.form_body(nonce, params);
        let endpoint = self
            .site_base()?
            .join("/wp-admin/admin-ajax.php")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(endpoint.to_string(), body)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Referer", from)
            .header("X-Requested-With", "XMLHttpRequest");
        let response = self.send(request).await?;
        let parsed: parse::LoadMore = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(parsed.data)
    }

    fn form_body(&self, nonce: &str, params: &[(&str, &str)]) -> Vec<u8> {
        let mut body = url::form_urlencoded::Serializer::new(String::new());
        body.append_pair("action", "mangaverse_load_more")
            .append_pair("nonce", nonce)
            .append_pair("lang", &self.site_lang);
        for (name, value) in params {
            body.append_pair(name, value);
        }
        body.finish().into_bytes()
    }

    async fn grid_nonce(&self) -> Result<String, SourceError> {
        if let Some(nonce) = self.grid_nonce.lock().ok().and_then(|guard| guard.clone()) {
            return Ok(nonce);
        }
        self.first_grid_page().await?;
        self.grid_nonce
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(parse::missing)
    }

    async fn first_grid_page(&self) -> Result<MangasPage, SourceError> {
        let (text, base) = self.fetch(self.lang_url()).await?;
        let (nonce, page) = parse::grid_page(&text, &base)?;
        if let Ok(mut guard) = self.grid_nonce.lock() {
            *guard = Some(nonce);
        }
        Ok(page)
    }

    async fn more_chapters(
        &self,
        seed: &parse::MoreSeed,
        series_url: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let base = self.site_base()?;
        let mut collected = Vec::new();
        let mut next = 2;
        loop {
            let page_number = next.to_string();
            next += 1;
            let more = self
                .load_more(
                    &seed.nonce,
                    series_url,
                    &[
                        ("type", "series"),
                        ("page", &page_number),
                        ("category_id", &seed.category),
                        ("order", "desc"),
                    ],
                )
                .await?;
            let chapters = parse::chapter_fragment(&more.html, &base)?;
            let keep_going = more.has_more && !chapters.is_empty();
            collected.extend(chapters);
            if !keep_going {
                return Ok(collected);
            }
        }
    }
}

#[async_trait]
impl Source for Mangaverse {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![])
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![])
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page == 1 {
            return self.first_grid_page().await;
        }
        let nonce = self.grid_nonce().await?;
        let page = page.to_string();
        let more = self
            .load_more(
                &nonce,
                &self.lang_url(),
                &[("type", "series_grid"), ("page", &page)],
            )
            .await?;
        parse::grid_fragment(&more, &self.site_base()?)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let query = query.trim();
        if query.is_empty() {
            return self.popular(page).await;
        }
        let mut url =
            Url::parse(&self.lang_url()).map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("s", query)
            .append_pair("lang", &self.site_lang);
        let (text, base) = self.fetch(url.to_string()).await?;
        parse::search_page(&text, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let series_url = format!("{}{}", self.site.base_url, manga.url);
        let (text, base) = self.fetch(series_url.clone()).await?;
        let series = parse::series_page(&text, &base, &manga.url, fetch_chapters)?;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: series.manga,
                chapters,
                related: None,
            });
        }
        let mut list = series.chapters;
        if let Some(seed) = &series.more {
            list.extend(self.more_chapters(seed, &series_url).await?);
        }
        Ok(MangaUpdate {
            manga: series.manga,
            chapters: list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = &self.site.base_url;
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (text, base) = self
            .fetch(format!("{}{}", self.site.base_url, chapter.url))
            .await?;
        parse::pages(&text, &base)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.send(Request::get(url)).await?.into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self.send(Request::get(url)).await?.into_fetched())
    }
}
