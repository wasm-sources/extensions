#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod html;
mod markdown;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use regex::Regex;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{Entry, FeedResponse, SERIES_LABEL, full_size_image};
use crate::html::{
    abs_url, attr_or_none, doc_base_url, info_text, jsoup_text, own_text_or_none, parse_selector,
    text_or_none,
};
use crate::markdown::Description;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://bocchi-manga.blogspot.com";
const SOURCE_ID: i64 = 1_188_327_600_687_907_060;
const PAGE_SIZE: usize = 20;
const CHAPTER_PAGE_SIZE: i32 = 150;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

static ALT_TITLE_SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[,;]\s+").ok());

pub struct BocchiManga {
    info: SourceInfo,
    net: Net,
}

impl BocchiManga {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "BocchiManga".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("BocchiManga ({})", lang.to_uppercase()),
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

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn read_feed(&self, url: &str) -> Result<FeedResponse, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("feed: {error}")))
    }

    async fn fetch_series(
        &self,
        page: i32,
        query: &str,
        labels: &[String],
    ) -> Result<MangasPage, SourceError> {
        let mut terms: Vec<String> = std::iter::once(SERIES_LABEL.to_owned())
            .chain(labels.iter().cloned())
            .map(|label| format!("label:\"{label}\""))
            .collect();
        let trimmed = query.trim();
        if !query.trim().is_empty() {
            terms.push(trimmed.to_owned());
        }
        let start_index = (page - 1) * i32::try_from(PAGE_SIZE).unwrap_or(i32::MAX) + 1;
        let url = format!(
            "{BASE_URL}/feeds/posts/summary?alt=json&q={}&orderby=updated&max-results={}&start-index={start_index}",
            encode_component(&terms.join(" ")),
            PAGE_SIZE + 1,
        );
        let feed = self.read_feed(&url).await?;
        let mangas = feed
            .feed
            .entry
            .iter()
            .take(PAGE_SIZE)
            .map(Entry::to_smanga)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: feed.feed.entry.len() > PAGE_SIZE,
        })
    }

    async fn fetch_chapter_list(&self, label: &str) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut start_index = 1;
        loop {
            let url = format!(
                "{BASE_URL}/feeds/posts/summary/-/{}?alt=json&orderby=published&max-results={CHAPTER_PAGE_SIZE}&start-index={start_index}",
                encode_component(label),
            );
            let feed = self.read_feed(&url).await?;
            for entry in feed.feed.entry.iter().filter(|entry| !entry.is_series()) {
                chapters.push(entry.to_schapter()?);
            }
            start_index = i32::try_from(feed.feed.next_start_index()).unwrap_or(i32::MAX);
            if !feed.feed.has_next_page() {
                break;
            }
        }
        Ok(chapters)
    }
}

fn chapter_label(doc: &Html) -> Result<String, SourceError> {
    let script_selector = parse_selector("div.post-body script")?;
    let script = doc
        .select(&script_selector)
        .find(|element| {
            element
                .text()
                .collect::<String>()
                .contains("label_chapter = ")
        })
        .map(|element| element.text().collect::<String>())
        .ok_or_else(|| SourceError::Other("missing the chapter label script".to_owned()))?;
    label_from_script(&script)
}

fn label_from_script(script: &str) -> Result<String, SourceError> {
    let start = script
        .find("label_chapter")
        .ok_or_else(|| SourceError::Other("missing label_chapter in the script".to_owned()))?;
    let rest = script.get(start..).unwrap_or_default();
    let open = rest
        .find('"')
        .ok_or_else(|| SourceError::Other("missing label_chapter value".to_owned()))?;
    let after = rest.get(open + 1..).unwrap_or_default();
    let close = after
        .find('"')
        .ok_or_else(|| SourceError::Other("unterminated label_chapter value".to_owned()))?;
    Ok(after.get(..close).unwrap_or_default().to_owned())
}

fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(*byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn mobile(url: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}m=1")
}

fn split_alt_titles(raw: &str) -> Vec<String> {
    let parts: Vec<String> = ALT_TITLE_SEPARATOR.as_ref().map_or_else(
        || vec![raw.to_owned()],
        |re| re.split(raw).map(str::to_owned).collect(),
    );
    parts
        .into_iter()
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .collect()
}

fn to_smanga(doc: &Html) -> Result<SManga, SourceError> {
    let info_selector = parse_selector(".hartomy-bookmark-btn")?;
    let body_selector = parse_selector("div.post-body")?;
    let title_selector = parse_selector("h1.entry-judul")?;
    let author_selector = parse_selector(".infonya.author > span, .infoTambahan > .authorKomik")?;
    let artist_selector = parse_selector(".infonya.artist > span, .infoTambahan > .artist")?;
    let genre_selector = parse_selector(".genreManga a[rel=tag]")?;
    let summary_selector = parse_selector(".descManga")?;
    let synopsis_selector = parse_selector("#sinop")?;
    let serial_selector = parse_selector(".infonya.serial > span, .infoTambahan > .serial")?;
    let alt_selector = parse_selector(".judulAlt")?;
    let alt_fallback_selector = parse_selector("#alternateTitle")?;

    let info = doc
        .select(&info_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing .hartomy-bookmark-btn".to_owned()))?;
    let post_body = doc
        .select(&body_selector)
        .next()
        .ok_or_else(|| SourceError::Other("missing div.post-body".to_owned()))?;
    let title = doc
        .select(&title_selector)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing h1.entry-judul".to_owned()))?;

    let mut genres: Vec<String> = attr_or_none(Some(info), "data-type").into_iter().collect();
    for link in doc.select(&genre_selector) {
        genres.push(jsoup_text(link));
    }
    let mut seen = std::collections::HashSet::new();
    genres.retain(|genre| seen.insert(genre.clone()));

    let mut description = Description::default();
    description
        .rating(attr_or_none(Some(info), "data-skor").and_then(|score| score.parse::<f64>().ok()));
    let summary = own_text_or_none(post_body.select(&summary_selector).next())
        .or_else(|| text_or_none(post_body.select(&synopsis_selector).next()));
    description.description(summary.as_deref());
    description.field(
        "Serialization",
        info_text(post_body.select(&serial_selector).next()).as_deref(),
    );
    let alt_raw = own_text_or_none(post_body.select(&alt_selector).next())
        .or_else(|| text_or_none(post_body.select(&alt_fallback_selector).next()));
    let alt_titles = alt_raw.map_or_else(Vec::new, |raw| split_alt_titles(&raw));
    description.alt_titles(&alt_titles);

    let status = match info.attr("data-status") {
        Some("Ongoing") => 1,
        Some("Completed") => 2,
        _ => 0,
    };

    Ok(SManga {
        title: Some(title),
        thumbnail_url: attr_or_none(Some(info), "data-image").map(|url| full_size_image(&url)),
        author: info_text(post_body.select(&author_selector).next()),
        artist: info_text(post_body.select(&artist_selector).next()),
        alt_titles,
        genres: genres.clone(),
        rating: attr_or_none(Some(info), "data-skor")
            .and_then(|s| s.parse().ok())
            .and_then(|score| ext_common::metadata::rating_from_scale(score, 10.0, None)),
        extra_info: [(
            "Serialization",
            info_text(post_body.select(&serial_selector).next()),
        )]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|s| !s.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.to_owned(),
                    value,
                })
        })
        .collect(),
        genre: Some(genres.join(", ")),
        status,
        description: description.build(),
        initialized: true,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for BocchiManga {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_series(page, "", &[]).await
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
        self.fetch_series(page, query, &[]).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, label) = {
            let (doc, _) = self.get_doc(&mobile(&Self::manga_url(&manga))).await?;
            let details = to_smanga(&doc)?;
            let label = if fetch_chapters {
                Some(chapter_label(&doc)?)
            } else {
                None
            };
            (details, label)
        };
        let chapters = match label {
            Some(label) => self.fetch_chapter_list(&label).await?,
            None => chapters,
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
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(&mobile(&Self::chapter_url(chapter))).await?;
        let image_selector = parse_selector("#readarea img")?;
        Ok(doc
            .select(&image_selector)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")).filter(|url| !url.is_empty()),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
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
        self.fetch(&url, progress).await
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch(url, None).await
    }
}

impl BocchiManga {
    async fn fetch(
        &self,
        url: &str,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_component_matches_form_encoding() {
        assert_eq!(
            encode_component("label:\"Series\" love"),
            "label%3A%22Series%22%20love"
        );
        assert_eq!(encode_component("Martial Streamer"), "Martial%20Streamer");
        assert_eq!(encode_component("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn mobile_adds_the_query_parameter() {
        assert_eq!(
            mobile("https://bocchi-manga.blogspot.com/2024/11/x.html"),
            "https://bocchi-manga.blogspot.com/2024/11/x.html?m=1"
        );
        assert_eq!(
            mobile("https://bocchi-manga.blogspot.com/?q=1"),
            "https://bocchi-manga.blogspot.com/?q=1&m=1"
        );
    }

    #[test]
    fn label_from_script_reads_the_value() -> Result<(), SourceError> {
        let script = "var label_chapter = \"Martial Streamer\";\nvar series_link = \"x\";";
        assert_eq!(label_from_script(script)?, "Martial Streamer");
        assert!(label_from_script("var other = 1;").is_err());
        Ok(())
    }

    #[test]
    fn alt_titles_split_on_commas_and_semicolons() {
        assert_eq!(
            split_alt_titles("Murim is On-Air!, 잘 보이는 무림티비; Jal Boineun Murim TV"),
            vec![
                "Murim is On-Air!".to_owned(),
                "잘 보이는 무림티비".to_owned(),
                "Jal Boineun Murim TV".to_owned(),
            ]
        );
        assert_eq!(split_alt_titles(" , "), Vec::<String>::new());
    }
}
