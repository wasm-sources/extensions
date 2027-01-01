#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://ilikecomix.com";
const SOURCE_ID: i64 = 630_837_345_003_448_937;
const POPULAR_PATH: &str = "/king-porn-comics/";
const ONESHOT: &str = "Oneshot";

pub struct ILikeComix {
    info: SourceInfo,
    net: Net,
}

impl ILikeComix {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "ILikeComix".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("ILikeComix ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}/{}", manga.url)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = parse_html(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((doc, base))
    }

    fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let article_sel = selector("article")?;
        let next_sel = selector("a.nextp")?;
        Ok(MangasPage {
            mangas: doc
                .select(&article_sel)
                .filter_map(|article| parse_entry(article, base).transpose())
                .collect::<Result<Vec<_>, _>>()?,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    fn parse_details(doc: &Html, manga: &SManga) -> Result<SManga, SourceError> {
        let title_sel = selector("h1.post-title")?;
        let raw_title = doc.select(&title_sel).next().map_or_default(jsoup_text);
        if raw_title.trim().is_empty() {
            return Err(SourceError::Other(format!(
                "Empty title for entry: {}",
                manga.url
            )));
        }
        let og_image_sel = selector("meta[property='og:image']")?;
        let og_description_sel = selector("meta[property='og:description']")?;
        let tag_sel = selector("a[rel='tag']")?;
        let genre = doc
            .select(&tag_sel)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(raw_title),
            thumbnail_url: doc
                .select(&og_image_sel)
                .next()
                .and_then(|meta| meta.attr("content"))
                .filter(|content| !content.is_empty())
                .map(str::to_owned),
            description: doc
                .select(&og_description_sel)
                .next()
                .and_then(|meta| meta.attr("content"))
                .filter(|content| !content.is_empty())
                .map(str::to_owned),
            genre: (!genre.is_empty()).then_some(genre),
            status: 2,
            ..SManga::default()
        })
    }
}

fn parse_entry(article: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let link_sel = selector("h2.post-title a")?;
    let Some(link) = article.select(&link_sel).next() else {
        return Ok(None);
    };
    let raw_title = jsoup_text(link).trim().to_owned();
    if raw_title.is_empty() {
        return Ok(None);
    }
    let img_sel = selector("figure.post-image img")?;
    let href = abs_url(base, link, "href");
    Ok(Some(SManga {
        url: encoded_path(&href),
        title: Some(raw_title),
        thumbnail_url: article
            .select(&img_sel)
            .next()
            .map(|img| abs_url(base, img, "src"))
            .filter(|src| !src.is_empty()),
        ..SManga::default()
    }))
}

fn encoded_path(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| parsed.path().trim_start_matches('/').to_owned(),
    )
}

fn popular_url(page: i32) -> String {
    if page == 1 {
        format!("{BASE_URL}{POPULAR_PATH}")
    } else {
        format!("{BASE_URL}{POPULAR_PATH}page/{page}/")
    }
}

fn search_url(query: &str, page: i32) -> String {
    let path = if page > 1 {
        format!("/page/{page}")
    } else {
        "/".to_owned()
    };
    let query_string = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("s", query)
        .finish()
        .replace('+', "%20");
    format!("{BASE_URL}{path}?{query_string}")
}

#[async_trait]
impl Source for ILikeComix {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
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
        let (doc, base) = self.get_doc(&popular_url(page)).await?;
        Self::parse_list(&doc, &base)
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
        if query.trim().is_empty() {
            return Ok(MangasPage {
                mangas: Vec::new(),
                has_next_page: false,
            });
        }
        let (doc, base) = self.get_doc(&search_url(query, page)).await?;
        Self::parse_list(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = manga.clone();
        details.initialized = true;
        if fetch_details {
            let (doc, _) = self.get_doc(&Self::manga_url(&manga)).await?;
            details = Self::parse_details(&doc, &manga)?;
            details.initialized = true;
        }
        let chapters = if fetch_chapters {
            vec![SChapter {
                url: manga.url.clone(),
                name: ONESHOT.to_owned(),
                chapter_number: 1.0,
                ..SChapter::default()
            }]
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/{}", chapter.url)).await?;
        let figure_sel = selector("figure[data-pswp-src]")?;
        let img_sel = selector(".entry-content img")?;
        let mut urls: Vec<String> = doc
            .select(&figure_sel)
            .map(|figure| abs_url(&base, figure, "data-pswp-src"))
            .collect();
        for img in doc.select(&img_sel) {
            let candidates = ["data-pswp-src", "data-src", "data-lazy-src", "src"];
            let url = candidates
                .iter()
                .map(|attr| abs_url(&base, img, attr))
                .find(|value| !value.is_empty());
            if let Some(url) = url {
                urls.push(url);
            }
        }
        Ok(urls
            .into_iter()
            .filter(|url| url.starts_with("http") && url.contains("/comic/"))
            .collect::<Vec<_>>()
            .into_iter()
            .fold(Vec::new(), |mut unique, url| {
                if !unique.contains(&url) {
                    unique.push(url);
                }
                unique
            })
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
        let url = self.image_url(page).await?;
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_html(html: &str) -> Html {
    let flattened = html
        .replace("<template", "<div")
        .replace("</template>", "</div>");
    Html::parse_document(&flattened)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if value.contains("://") => value.to_owned(),
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popular_urls_match_the_site_layout() {
        assert_eq!(popular_url(1), "https://ilikecomix.com/king-porn-comics/");
        assert_eq!(
            popular_url(2),
            "https://ilikecomix.com/king-porn-comics/page/2/"
        );
    }

    #[test]
    fn search_urls_put_the_page_in_the_path() {
        assert_eq!(
            search_url("example", 1),
            "https://ilikecomix.com/?s=example"
        );
        assert_eq!(
            search_url("example", 2),
            "https://ilikecomix.com/page/2?s=example"
        );
        assert_eq!(search_url("a b", 1), "https://ilikecomix.com/?s=a%20b");
    }

    #[test]
    fn manga_url_strips_the_leading_slash_of_the_path() {
        assert_eq!(
            encoded_path("https://ilikecomix.com/category/some-comic/"),
            "category/some-comic/"
        );
    }

    #[test]
    fn entry_url_becomes_a_relative_path() {
        let base = Url::parse("https://ilikecomix.com/king-porn-comics/").unwrap();
        let html = Html::parse_fragment(
            r#"<article><h2 class="post-title"><a href="https://ilikecomix.com/category/entry/">Title</a></h2></article>"#,
        );
        let article = html.select(&selector("article").unwrap()).next().unwrap();
        let manga = parse_entry(article, &base).unwrap().unwrap();
        assert_eq!(manga.url, "category/entry/");
        assert_eq!(manga.title.as_deref(), Some("Title"));
    }
}
