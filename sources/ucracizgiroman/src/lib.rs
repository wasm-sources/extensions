mod feed;
mod markdown;
mod post;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use tokio::sync::mpsc::Sender;
use url::Url;

use feed::{FeedResponse, encode_query, feed_url};
use post::{DRIVE_FRAME, Post, element_text, resolve_attr, selector};

const BASE_URL: &str = "https://www.ucracizgiroman.com";
const SITE_HOST: &str = "www.ucracizgiroman.com";
const BLOGSPOT_HOST: &str = "ucracizgiroman.blogspot.com";
const DOWNLOAD_HOST: &str = "drive.usercontent.google.com";
const SIGN_IN_HOST: &str = "accounts.google.com";
const DOCUMENT_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

pub struct UcraCizgiRoman {
    info: SourceInfo,
    net: Net,
}

impl UcraCizgiRoman {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Arc<dyn Fn() -> i64 + Send + Sync>) -> Self {
        Self {
            info: SourceInfo {
                id: 2_895_434_874_576_908_511,
                name: "Ücra Çizgi Roman".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Ücra Çizgi Roman ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_series(
        &self,
        page: i32,
        query: &str,
        order: &str,
    ) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(feed_url(page, query, order)).header("Accept", "*/*"))
            .await?
            .success()?;
        serde_json::from_slice::<FeedResponse>(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?
            .into_page()
    }

    async fn get_post(&self, url: &str) -> Result<Post, SourceError> {
        let response = self.net.send(document_request(url)).await?.success()?;
        Post::parse(&response)
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if !is_site(url)
            || url.path().strip_suffix(".html").is_none()
            || url
                .path_segments()
                .is_none_or(|segments| segments.count() != 3)
        {
            return Ok(None);
        }
        let series_url = {
            let post = self.get_post(&site_url(url.path())).await?;
            let Some(series_url) = post
                .named_link("div.post_body a[href]", "Sayıyı İndir")?
                .filter(is_site)
            else {
                return if post.first("div.issue")?.is_some() || post.is_readable()? {
                    post.manga(url.path()).map(Some)
                } else {
                    Ok(None)
                };
            };
            series_url
        };
        let path = series_url.path();
        self.get_post(&site_url(path)).await?.manga(path).map(Some)
    }

    async fn download_pdf(&self, url: &str) -> Result<Response, SourceError> {
        let request = document_request(url).header("Cache-Control", "no-store");
        let response = self.net.send(request).await?;
        if response.code == 404
            || Url::parse(&response.url).is_ok_and(|url| url.host_str() == Some(SIGN_IN_HOST))
        {
            return Err(SourceError::Other(
                "This file isn't available on Google Drive".to_owned(),
            ));
        }
        if !is_html(&response) {
            return Ok(response);
        }
        let (confirmation_url, referer) = confirmation_request(&response)?;
        let mut request =
            document_request(confirmation_url.as_str()).header("Cache-Control", "no-store");
        if let Some(referer) = referer {
            request = request.header("Referer", referer.as_str());
        }
        let response = self.net.send(request).await?;
        if is_html(&response) {
            return Err(drive_error(&Post::parse(&response)?)?);
        }
        Ok(response)
    }

    async fn fetch(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn site_url(path: &str) -> String {
    format!("{BASE_URL}{path}")
}

fn is_site(url: &Url) -> bool {
    matches!(url.host_str(), Some(SITE_HOST | BLOGSPOT_HOST))
        && matches!(url.scheme(), "http" | "https")
}

fn document_request(url: &str) -> Request {
    Request::get(url).header("Accept", DOCUMENT_ACCEPT)
}

fn is_html(response: &Response) -> bool {
    response
        .header("content-type")
        .and_then(|content_type| content_type.split(';').next())
        .and_then(|mime| mime.trim().split_once('/'))
        .is_some_and(|(_, subtype)| subtype.eq_ignore_ascii_case("html"))
}

fn confirmation_request(response: &Response) -> Result<(Url, Option<Url>), SourceError> {
    let page = Post::parse(response)?;
    let Some(form) = page.first("form#download-form")? else {
        return Err(drive_error(&page)?);
    };
    let mut url = resolve_attr(&page.base, form, "action").ok_or_else(missing_element)?;
    let mut fields = url.query().unwrap_or_default().to_owned();
    for input in form.select(&selector("input[type=hidden]")?) {
        if !fields.is_empty() {
            fields.push('&');
        }
        fields.push_str(&encode_query(input.attr("name").unwrap_or_default()));
        fields.push('=');
        fields.push_str(&encode_query(input.attr("value").unwrap_or_default()));
    }
    if !fields.is_empty() {
        url.set_query(Some(&fields));
    }
    let referer = drive_referer(page.location, &url);
    Ok((url, referer))
}

fn drive_referer(mut location: Url, url: &Url) -> Option<Url> {
    if location.scheme() == "https" && url.scheme() != "https" {
        return None;
    }
    if location.set_username("").is_err() || location.set_password(None).is_err() {
        return None;
    }
    location.set_fragment(None);
    if location.origin() != url.origin() {
        location.set_path("/");
        location.set_query(None);
    }
    Some(location)
}

fn drive_error(page: &Post) -> Result<SourceError, SourceError> {
    let message = page
        .first(".uc-error-subcaption")?
        .or(page.first("title")?)
        .map_or_else(String::new, element_text);
    Ok(SourceError::Other(message))
}

fn pdf_url(frame: &Url) -> Result<String, SourceError> {
    let id = frame
        .path_segments()
        .and_then(|mut segments| segments.nth(2))
        .ok_or_else(missing_element)?;
    let id = percent_encoding::percent_decode_str(id).decode_utf8_lossy();
    Ok(format!(
        "https://{DOWNLOAD_HOST}/download?id={}&export=download",
        encode_query(&id)
    ))
}

fn pdf_rendering_unavailable() -> SourceError {
    SourceError::Other("PDF rendering is not available on this platform".to_owned())
}

fn invalid_url(error: url::ParseError) -> SourceError {
    SourceError::Other(error.to_string())
}

fn missing_element() -> SourceError {
    SourceError::Other("java.lang.NullPointerException: null".to_owned())
}

#[async_trait]
impl Source for UcraCizgiRoman {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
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
        self.get_series(page, "", "published").await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.get_series(page, "", "updated").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query)
            && matches!(url.scheme(), "http" | "https")
        {
            return Ok(MangasPage {
                mangas: self.manga_by_url(&url).await?.into_iter().collect(),
                has_next_page: false,
            });
        }
        self.get_series(page, query, "published").await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        if !fetch_details && !fetch_chapters {
            return Err(SourceError::Other("java.lang.IllegalStateException: getMangaUpdate called with nothing to fetch (fetchDetails=false, fetchChapters=false)".to_owned()));
        }
        let post = self.get_post(&site_url(&manga.url)).await?;
        Ok(MangaUpdate {
            manga: post.manga(&manga.url)?,
            chapters: post.chapters(&manga.url)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(|manga| site_url(&manga.url)),
            chapters
                .iter()
                .map(|chapter| Some(site_url(&chapter.url)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let download_url = {
            let post = self.get_post(&site_url(&chapter.url)).await?;
            let Some(frame) = post.first(DRIVE_FRAME)? else {
                return post.image_pages();
            };
            let frame_url = resolve_attr(&post.base, frame, "src").ok_or_else(missing_element)?;
            pdf_url(&frame_url)?
        };
        self.download_pdf(&download_url).await?;
        Err(pdf_rendering_unavailable())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or_else(missing_element)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        if Url::parse(&url).is_ok_and(|url| {
            url.host_str() == Some(DOWNLOAD_HOST)
                && url
                    .fragment()
                    .is_some_and(|index| index.parse::<i32>().is_ok())
        }) {
            return Err(pdf_rendering_unavailable());
        }
        let fetched = self.fetch(&url).await?;
        if let Some(progress) = progress {
            let _progress_sent = progress.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_download_url_takes_the_decoded_file_id() {
        let frame = Url::parse("https://drive.google.com/file/d/a%2Bb/preview?foo=bar").unwrap();
        assert_eq!(
            pdf_url(&frame).unwrap(),
            "https://drive.usercontent.google.com/download?id=a%2Bb&export=download"
        );
    }
}
