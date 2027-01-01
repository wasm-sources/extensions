#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;

use std::fmt::Write;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};
use crate::markdown::element_to_markdown;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://webtoonhentai.org";
const SOURCE_ID: i64 = 5_114_393_880_070_298_909;
const UPSTREAM_URL: &str = "https://manhwa18.cc";
const BUTTON_NAMES: &[&str] = &["Read First", "Read Last"];

const TAGS: &[(&str, &str)] = &[
    ("Adult", "adult"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Harem", "harem"),
    ("Mature", "mature"),
    ("Romance", "romance"),
    ("Smut", "smut"),
];

pub struct WebtoonHentai {
    info: SourceInfo,
    net: Net,
}

#[derive(Deserialize)]
struct ChapterDto {
    pages: Vec<String>,
}

impl WebtoonHentai {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Webtoon Hentai (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Webtoon Hentai (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_doc(&self, url: String) -> Result<(scraper::Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = scraper::Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn manga_list(
        &self,
        path: &str,
        page: i32,
        query: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = format!("{BASE_URL}/{path}");
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if let Some(query) = query {
            pairs.push(("q", query.to_owned()));
        }
        if page > 1 {
            pairs.push(("page", page.to_string()));
        }
        if !pairs.is_empty() {
            url.push('?');
            let encoded: Vec<String> = pairs
                .iter()
                .map(|(key, value)| format!("{key}={}", query_encode(value)))
                .collect();
            url.push_str(&encoded.join("&"));
        }
        let (doc, base) = self.get_doc(url).await?;
        let cards = parse_selector(".grid a.card")?;
        let title_sel = parse_selector(".title")?;
        let image_sel = parse_selector("img")?;
        let mut mangas = Vec::new();
        for card in doc.select(&cards) {
            let title = card
                .select(&title_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
            mangas.push(SManga {
                url: strip_domain(&abs_url(&base, card, "href")),
                title: Some(title),
                thumbnail_url: card
                    .select(&image_sel)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                ..SManga::default()
            });
        }
        let next_sel = parse_selector("a[rel=next]")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn query_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.' | '_' | '*' | '+') {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn proxy_url(path: &str, value: &str) -> String {
    format!("{BASE_URL}{path}?url={}", query_encode(value))
}

#[async_trait]
impl Source for WebtoonHentai {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Ignored with a text search".to_owned(),
            },
            Filter::Select {
                name: "Tag".to_owned(),
                values: std::iter::once("All".to_owned())
                    .chain(TAGS.iter().map(|(label, _)| (*label).to_owned()))
                    .collect(),
                default: 0,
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
        self.manga_list("popular", page, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.manga_list("", page, None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            return self.manga_list("search", page, Some(query.trim())).await;
        }
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let index = usize::try_from(state)
            .ok()
            .and_then(|state| state.checked_sub(1));
        match index.and_then(|index| TAGS.get(index)) {
            Some((_, slug)) => self.manga_list(&format!("tags/{slug}"), page, None).await,
            None => self.popular(page).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(Self::manga_url(&manga)).await?;
        let heading = parse_selector(".series-info h1")?;
        let title = doc
            .select(&heading)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("java.lang.NullPointerException: null".to_owned()))?
            .trim_start_matches("18+ ")
            .to_owned();
        let cover_sel = parse_selector(".series-cover img")?;
        let thumbnail_url = doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(&base, img, "src"));
        let description_sel = parse_selector(".series-info .desc p")?;
        let description = doc
            .select(&description_sel)
            .next()
            .map(|element| element_to_markdown(element, &base))
            .filter(|text| !text.trim().is_empty());
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url,
            description,
            initialized: true,
            ..SManga::default()
        };
        let chapter_links = parse_selector(".chap-grid a.chap")?;
        let name_sel = parse_selector(".name")?;
        let mut chapters: Vec<SChapter> = Vec::new();
        for element in doc.select(&chapter_links) {
            let url = strip_domain(&abs_url(&base, element, "href"));
            let label = element
                .select(&name_sel)
                .next()
                .map(jsoup_text)
                .ok_or_else(|| {
                    SourceError::Other("java.lang.NullPointerException: null".to_owned())
                })?;
            let name = if BUTTON_NAMES.contains(&label.as_str()) {
                let slug = url.rsplit('/').next().unwrap_or_default();
                let spaced = slug.replace('-', " ");
                let mut chars = spaced.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => String::new(),
                }
            } else {
                label
            };
            if chapters.iter().any(|chapter| chapter.url == url) {
                continue;
            }
            chapters.push(SChapter {
                url,
                name,
                ..SChapter::default()
            });
        }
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let parsed = Url::parse(&chapter_url)
            .map_err(|error| SourceError::Other(format!("invalid chapter url: {error}")))?;
        let segments: Vec<&str> = parsed
            .path_segments()
            .map_or_else(Vec::new, Iterator::collect);
        let (Some(slug), Some(chapter_slug)) = (segments.get(1), segments.get(2)) else {
            return Err(SourceError::Other("invalid chapter url".to_owned()));
        };
        let api_url = proxy_url(
            "/api-proxy/v1/chapter",
            &format!("{UPSTREAM_URL}/webtoon/{slug}/{chapter_slug}"),
        );
        let response = self.net.send(Request::get(api_url)).await?.success()?;
        let dto: ChapterDto = serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(dto
            .pages
            .into_iter()
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(proxy_url("/api-proxy/v1/imgproxy", &image)),
                music_key: None,
            })
            .collect())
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_encode_matches_okhttp_components() {
        assert_eq!(
            query_encode("https://manhwa18.cc/webtoon/a/chapter-22"),
            "https%3A%2F%2Fmanhwa18.cc%2Fwebtoon%2Fa%2Fchapter-22"
        );
        assert_eq!(query_encode("a b+c*d"), "a%20b+c*d");
    }

    #[test]
    fn proxy_url_appends_the_encoded_value() {
        assert_eq!(
            proxy_url("/api-proxy/v1/imgproxy", "https://img.example/a.jpg"),
            "https://webtoonhentai.org/api-proxy/v1/imgproxy?url=https%3A%2F%2Fimg.example%2Fa.jpg"
        );
    }
}
