mod date;
mod html;
mod parse;
mod preferences;

pub mod sites;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use scraper::Html;
use tokio::sync::{Mutex, mpsc::Sender};
use url::{Url, form_urlencoded};

use crate::preferences::Settings;
use crate::sites::{Quirk, Site};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub struct FoolSlide {
    site: Site,
    info: SourceInfo,
    net: Net,
    now: Clock,
    settings: Settings,
    seen_manga: Mutex<HashSet<String>>,
}

impl FoolSlide {
    #[must_use]
    pub fn new(site: Site, net: Net, now: Clock) -> Self {
        let info = SourceInfo {
            id: site.id,
            name: site.name.clone(),
            lang: site.lang.clone(),
            supports_latest: site.supports_latest,
            is_configurable: true,
            display_name: format!("{} ({})", site.name, site.lang.to_uppercase()),
            base_url: Some(site.base_url.clone()),
            home_url: Some(site.base_url.clone()),
        };
        let settings = Settings::new(&site);
        Self {
            site,
            info,
            net,
            now,
            settings,
            seen_manga: Mutex::default(),
        }
    }

    fn list_url(&self, base: &str, kind: &str, page: i32) -> String {
        format!("{base}{}/{kind}/{page}/", self.site.url_modifier)
    }

    async fn document(
        &self,
        base: &str,
        request: Request,
        ensure_success: bool,
    ) -> Result<(Html, Url), SourceError> {
        let response = self
            .net
            .send(request.header("Referer", format!("{base}/")))
            .await?;
        let response = if ensure_success {
            response.success()?
        } else {
            response
        };
        let doc = Html::parse_document(&response.text());
        let url = html::doc_base(&doc, &response.url)?;
        Ok((doc, url))
    }

    async fn adult_document(&self, base: &str, url: String) -> Result<(Html, Url), SourceError> {
        let request = if self.settings.adult() && matches!(&self.net, Net::Host(_)) {
            form_post(url, b"adult=true".to_vec()).header("Origin", base)
        } else {
            Request::get(url)
        };
        self.document(base, request, true).await
    }

    async fn directory(&self, base: &str, page: i32) -> Result<(Html, Url), SourceError> {
        self.document(
            base,
            Request::get(self.list_url(base, "directory", page)),
            true,
        )
        .await
    }

    fn parse_directory(&self, doc: &Html, url: &Url) -> Result<MangasPage, SourceError> {
        parse::listing(
            doc,
            url,
            &self.site.popular_selector,
            Some(&self.site.popular_next_page_selector),
            true,
        )
    }

    async fn unique_latest(&self, base: &str, page: i32) -> Result<MangasPage, SourceError> {
        let mut seen = self.seen_manga.lock().await;
        if page == 1 {
            seen.clear();
        }
        let (doc, url) = self
            .document(
                base,
                Request::get(self.list_url(base, "latest", page)),
                false,
            )
            .await?;
        let mut result = self.parse_directory(&doc, &url)?;
        result.mangas.retain(|manga| seen.insert(manga.url.clone()));
        drop(seen);
        result.has_next_page &= !result.mangas.is_empty();
        Ok(result)
    }

    async fn latest_from_directory(&self, base: &str) -> Result<MangasPage, SourceError> {
        let now = (self.now)();
        let mut series = Vec::new();
        let mut page = 1;
        loop {
            let (doc, url) = self.directory(base, page).await?;
            let result = self.parse_directory(&doc, &url)?;
            series.extend(
                result
                    .mangas
                    .into_iter()
                    .zip(parse::directory_dates(&doc, &self.site, now)?),
            );
            if !result.has_next_page {
                break;
            }
            page += 1;
        }
        series.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        Ok(MangasPage {
            mangas: series.into_iter().map(|(manga, _)| manga).collect(),
            has_next_page: false,
        })
    }

    async fn resolve_cover(
        &self,
        base: &str,
        cover: parse::Cover,
    ) -> Result<Option<String>, SourceError> {
        let cover = match cover {
            parse::Cover::Image(url) => Some(url),
            parse::Cover::Missing => None,
            parse::Cover::Chapter(url) => {
                let (chapter, url) = self.adult_document(base, url).await?;
                parse::pages(&chapter, &url)?
                    .into_iter()
                    .next()
                    .and_then(|page| page.image_url)
            }
        };
        Ok(if self.site.quirks.contains(&Quirk::FullSizeDetailsCover) {
            cover.map(|url| url.replace("/thumb_", "/"))
        } else {
            cover
        })
    }

    async fn search_by_url(&self, base: &str, url: &Url) -> Result<MangasPage, SourceError> {
        let nora = self.site.quirks.contains(&Quirk::NoraLinks);
        if !nora && !self.site.quirks.contains(&Quirk::SeinagiLinks) {
            return Err(SourceError::Other(
                "getMangaByUrl not implemented".to_owned(),
            ));
        }
        let base_url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(series) = series_url(base_url, url, nora) else {
            return Ok(MangasPage::default());
        };
        let (mut manga, cover) = {
            let (doc, url) = self.adult_document(base, series.to_string()).await?;
            let mut manga = parse::details(&doc, &self.site)?;
            let cover = parse::cover(&doc, &url, &self.site)?;
            manga.title = Some(html::text(html::required(
                doc.root_element(),
                &html::selector("h1.title")?,
            )?));
            (manga, cover)
        };
        manga.thumbnail_url = self.resolve_cover(base, cover).await?;
        series.path().clone_into(&mut manga.url);
        Ok(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        let base = self.settings.base_url();
        Ok(self
            .net
            .send(Request::get(url).header("Referer", format!("{base}/")))
            .await?
            .success()?
            .into_fetched())
    }
}

fn series_url(mut base: Url, url: &Url, nora: bool) -> Option<Url> {
    let host = url.host_str()?;
    let base_host = base.host_str()?;
    let matches_host = if nora {
        host.strip_prefix("www.").unwrap_or(host)
            == base_host.strip_prefix("www.").unwrap_or(base_host)
    } else {
        host == base_host
    };
    if !matches_host {
        return None;
    }
    let mut segments = url
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .map(|segment| percent_decode_str(segment).decode_utf8_lossy());
    if nora && segments.next()?.as_ref() != "lector" {
        return None;
    }
    if !matches!(segments.next()?.as_ref(), "series" | "read") {
        return None;
    }
    let slug = segments.next()?;
    let mut path = base.path_segments_mut().ok()?;
    path.pop_if_empty();
    if nora {
        path.push("lector");
    }
    path.push("series").extend(slug.split(['/', '\\'])).push("");
    drop(path);
    Some(base)
}

fn form_post(url: String, body: Vec<u8>) -> Request {
    Request::post(url, body).header("Content-Type", "application/x-www-form-urlencoded")
}

#[async_trait]
impl Source for FoolSlide {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.settings.base_url();
        if self.site.quirks.contains(&Quirk::UniqueLatestAsPopular) {
            return self.unique_latest(&base, page).await;
        }
        let (doc, url) = self.directory(&base, page).await?;
        self.parse_directory(&doc, &url)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.settings.base_url();
        if self.site.quirks.contains(&Quirk::LatestFromDirectory) {
            return self.latest_from_directory(&base).await;
        }
        let (doc, url) = self
            .document(
                &base,
                Request::get(self.list_url(&base, "latest", page)),
                true,
            )
            .await?;
        parse::listing(
            &doc,
            &url,
            &self.site.latest_selector,
            self.site.latest_next_page_selector.as_deref(),
            false,
        )
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.settings.base_url();
        if let Some(url) = preferences::http_url(query) {
            return self.search_by_url(&base, &url).await;
        }
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("search", query)
            .finish()
            .into_bytes();
        let request = form_post(format!("{base}{}/search/", self.site.url_modifier), body);
        let (doc, url) = self.document(&base, request, true).await?;
        parse::listing(
            &doc,
            &url,
            &self.site.search_selector,
            Some(&self.site.search_next_page_selector),
            false,
        )
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        mut chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other(
                "getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()
            ));
        }
        let base = self.settings.base_url();
        let selective = self.site.quirks.contains(&Quirk::SelectiveUpdate);
        let cover = {
            let (doc, url) = self
                .adult_document(&base, format!("{base}{}", manga.url))
                .await?;
            let cover = if !selective || fetch_details {
                let mut details = parse::details(&doc, &self.site)?;
                details.url = manga.url;
                manga = details;
                Some(parse::cover(&doc, &url, &self.site)?)
            } else {
                None
            };
            if !selective || fetch_chapters {
                chapters = parse::chapters(&doc, &self.site, (self.now)())?;
                if selective {
                    chapters.retain(|chapter| {
                        let name = chapter.name.trim();
                        name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit())
                    });
                }
            }
            cover
        };
        if let Some(cover) = cover {
            manga.thumbnail_url = self.resolve_cover(&base, cover).await?;
        }
        manga.initialized = true;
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
        let base = self.settings.base_url();
        Ok((
            manga.map(|manga| format!("{base}{}", manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(format!("{base}{}", chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.settings.base_url();
        let (doc, url) = self
            .adult_document(&base, format!("{base}{}", chapter.url))
            .await?;
        parse::pages(&doc, &url)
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
        let url = self.image_url(page).await?;
        let image = self.fetch_to_file(&url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(image)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_links_resolve_on_the_configured_host() {
        let url = |value| Url::parse(value).unwrap();
        let nora = url("https://www.noranofansub.com");
        let reader = url("http://noranofansub.com/lector/read/a%20b/en/0/1/");
        assert_eq!(
            series_url(nora.clone(), &reader, true).unwrap().as_str(),
            "https://www.noranofansub.com/lector/series/a%20b/"
        );
        assert!(series_url(nora, &url("http://noranofansub.com/read/a/"), true).is_none());
        let seinagi = url("https://reader.seinagi.org.es");
        assert!(
            series_url(
                seinagi,
                &url("https://adulto.seinagi.org.es/series/a/"),
                false
            )
            .is_none()
        );
    }
}
