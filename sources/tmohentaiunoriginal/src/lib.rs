mod html;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, RateLimit, Request, Response};
use scraper::{ElementRef, Html};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector, strip_domain};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tmohentai.app";
const SOURCE_ID: i64 = 6_465_093_267_346_907_024;
const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const ORDER_POPULAR: &str = "likes_count";
const ORDER_LATEST: &str = "creation";
const SINGLE_CHAPTER_NAME: &str = "Capítulo único";

pub struct Tmohentaiunoriginal {
    info: SourceInfo,
    net: Net,
    rate: RateLimit,
}

impl Tmohentaiunoriginal {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "TMOHentai (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("TMOHentai (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            rate: RateLimit::default(),
        }
    }

    async fn get_document(&self, url: String) -> Result<(Html, Url, Response), SourceError> {
        self.rate.wait(1, 1);
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base, response))
    }

    async fn library(
        &self,
        page: i32,
        order: Option<&str>,
        search: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/biblioteca"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let mut pairs = vec![("page", page.to_string())];
        if let Some(order) = order {
            pairs.push(("order_item", order.to_owned()));
            pairs.push(("order_dir", "desc".to_owned()));
        }
        if let Some(search) = search.filter(|search| !search.trim().is_empty()) {
            pairs.push(("title", search.to_owned()));
        }
        url.query_pairs_mut()
            .extend_pairs(pairs.iter().map(|(key, value)| (*key, value.as_str())));
        let (doc, base, _) = self.get_document(url.to_string()).await?;
        parse_manga_list(&doc, &base)
    }
}

fn parse_manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = parse_selector("a.manga-card[href*=\"/library/\"]")?;
    let next_sel = parse_selector("ul.pagination li.active + li a[href*='page=']")?;
    let mangas = doc
        .select(&card_sel)
        .filter_map(|card| manga_from_card(card, base))
        .collect();
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let title_sel = parse_selector("h3.manga-card__title").ok()?;
    let cover_sel = parse_selector("img.manga-card__cover").ok()?;
    let title = card
        .select(&title_sel)
        .next()
        .map(jsoup_text)
        .filter(|title| !title.is_empty())?;
    let thumbnail_url = card
        .select(&cover_sel)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    Some(SManga {
        url: strip_domain(&abs_url(base, card, "href")),
        title: Some(title),
        thumbnail_url,
        author: None,
        artist: None,
        description: None,
        genre: None,
        status: STATUS_UNKNOWN,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_el = doc
        .select(&parse_selector("h1#md-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&parse_selector("img#md-cover")?)
        .next()
        .map(|cover| abs_url(base, cover, "src"));
    let description = doc
        .select(&parse_selector(
            ".md-info-row--synopsis .md-info-row__value p",
        )?)
        .next()
        .map(jsoup_text)
        .filter(|text| !text.is_empty());
    let genres: Vec<String> = doc
        .select(&parse_selector("#md-tags-list span.label-info")?)
        .map(jsoup_text)
        .collect();
    let authors: Vec<String> = doc
        .select(&parse_selector(".md-badge--author")?)
        .map(|el| jsoup_text(el).trim().to_owned())
        .collect();
    let author = Some(authors.join(", ")).filter(|author| !author.trim().is_empty());
    let status_text = doc
        .select(&parse_selector(".md-cover-card__status")?)
        .next()
        .map_or_else(String::new, jsoup_text)
        .to_lowercase();
    let status = if status_text.contains("complete") {
        STATUS_COMPLETED
    } else if status_text.contains("ongoing") {
        STATUS_ONGOING
    } else {
        STATUS_UNKNOWN
    };
    Ok(SManga {
        url: String::new(),
        title: Some(jsoup_text(title_el)),
        thumbnail_url,
        artist: author.clone(),
        author,
        description,
        genres,
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn chapters_from_doc(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = parse_selector("a.md-preview-read-btn[href*=\"/view_uploads/\"]")?;
    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for (index, link) in doc.select(&link_sel).enumerate() {
        let absolute = abs_url(base, link, "href");
        let before_fragment = absolute.split('#').next().unwrap_or_default();
        let url = strip_domain(before_fragment);
        if !seen.insert(url.clone()) {
            continue;
        }
        let name = if index == 0 {
            SINGLE_CHAPTER_NAME.to_owned()
        } else {
            format!("Lectura {}", index + 1)
        };
        chapters.push(SChapter {
            url,
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn page_images(doc: &Html, base: &Url) -> Result<Vec<String>, SourceError> {
    let img_sel = parse_selector("#reader-wrap .reader-img-wrap img")?;
    let mut seen = HashSet::new();
    let mut images = Vec::new();
    for img in doc.select(&img_sel) {
        let found = ["data-src", "data-original", "src"]
            .iter()
            .map(|attr| abs_url(base, img, attr))
            .find(|url| !url.trim().is_empty());
        if let Some(url) = found
            && seen.insert(url.clone())
        {
            images.push(url);
        }
    }
    Ok(images)
}

fn urls_of(manga: Option<&SManga>, chapters: &[SChapter]) -> (Option<String>, Vec<Option<String>>) {
    let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
    let chapter_urls = chapters
        .iter()
        .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
        .collect();
    (manga_url, chapter_urls)
}

#[async_trait]
impl Source for Tmohentaiunoriginal {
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
        self.library(page, Some(ORDER_POPULAR), None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.library(page, Some(ORDER_LATEST), None).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.library(page, None, Some(query.trim())).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        previous: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base, _) = self
            .get_document(format!("{BASE_URL}{}", manga.url))
            .await?;
        Ok(MangaUpdate {
            manga: if fetch_details {
                parse_details(&doc, &base)?
            } else {
                manga
            },
            chapters: if fetch_chapters {
                chapters_from_doc(&doc, &base)?
            } else {
                previous
            },
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok(urls_of(manga, chapters))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let before_fragment = chapter.url.split('#').next().unwrap_or_default();
        let (doc, base, _) = self
            .get_document(format!("{BASE_URL}{before_fragment}"))
            .await?;
        Ok(page_images(&doc, &base)?
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        match &page.image_url {
            Some(url) if !url.is_empty() => Ok(url.clone()),
            _ => Err(SourceError::Unsupported),
        }
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

impl Tmohentaiunoriginal {
    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        self.rate.wait(1, 1);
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
    fn chapters_are_numbered_by_position_and_deduplicated() {
        let html = r#"<a class="md-preview-read-btn" href="/view_uploads/9#top">a</a>
            <a class="md-preview-read-btn" href="/view_uploads/9">b</a>
            <a class="md-preview-read-btn" href="/view_uploads/10">c</a>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).expect("base");
        let chapters = chapters_from_doc(&doc, &base).expect("chapters");
        let names: Vec<(&str, &str)> = chapters
            .iter()
            .map(|chapter| (chapter.url.as_str(), chapter.name.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![
                ("/view_uploads/9", "Capítulo único"),
                ("/view_uploads/10", "Lectura 3"),
            ]
        );
    }

    #[test]
    fn status_follows_the_cover_badge_text() {
        let html = r#"<h1 id="md-title">T</h1><div class="md-cover-card__status">En Ongoing</div>"#;
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).expect("base");
        let manga = parse_details(&doc, &base).expect("details");
        assert_eq!(manga.status, STATUS_ONGOING);
    }
}
