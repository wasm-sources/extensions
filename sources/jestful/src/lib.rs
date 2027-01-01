#[cfg(target_arch = "wasm32")]
mod wasm;

mod filters;
mod html;
mod markdown;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{STATUS_VALUES, filter_list, search_state};
use crate::html::{
    abs_url, abs_url_without_domain, doc_base_url, jsoup_text, own_text, parse_selector,
    strip_domain,
};
use crate::markdown::Description;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://jestful.net";
const SOURCE_ID: i64 = 7_655_990_874_385_542_347;
const CHAPTER_ZONE_OFFSET: i32 = 8 * 60 * 60;

pub struct Jestful {
    info: SourceInfo,
    net: Net,
}

impl Jestful {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Jestful".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Jestful ({})", lang.to_uppercase()),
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

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn list_url(page: i32, sort: &str) -> String {
    format!("{BASE_URL}/manga-list.html?page={page}&sort={sort}&sort_type=DESC")
}

fn search_url(page: i32, query: &str, changes: &[FilterChange]) -> String {
    let state = search_state(changes);
    let mut url = format!(
        "{BASE_URL}/manga-list.html?&name={}&page={page}",
        encode_component(query)
    );
    let _formatted = write!(
        url,
        "&sort={}&sort_type={}",
        state.sort_value(),
        state.sort_type()
    );
    for slug in state.included_genres() {
        let _formatted = write!(url, "&include_genres[]={slug}");
    }
    for slug in state.excluded_genres() {
        let _formatted = write!(url, "&exclude_genres[]={slug}");
    }
    if let Some(status) = STATUS_VALUES
        .get(state.status)
        .filter(|status| !status.is_empty())
    {
        let _formatted = write!(url, "&m_status={status}");
    }
    if !state.author.trim().is_empty() {
        let _formatted = write!(url, "&author={}", encode_component(state.author.trim()));
    }
    if !state.group.trim().is_empty() {
        let _formatted = write!(url, "&group={}", encode_component(state.group.trim()));
    }
    url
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

fn parse_mangas_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_selector = parse_selector("article.manga-update-card")?;
    let link_selector = parse_selector("a.update-cover-link")?;
    let title_selector = parse_selector(".update-title a")?;
    let image_selector = parse_selector("img.update-cover-img")?;
    let indicator_selector = parse_selector(".library-sort-page-indicator")?;

    let mut mangas = Vec::new();
    for card in doc.select(&card_selector) {
        let link = card
            .select(&link_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing a.update-cover-link".to_owned()))?;
        let title = card
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .update-title a".to_owned()))?;
        let thumbnail_url = card
            .select(&image_selector)
            .next()
            .map(|image| full_res_cover(&abs_url(base, image, "src")));
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(title),
            thumbnail_url,
            ..SManga::default()
        });
    }

    let has_next_page = doc
        .select(&indicator_selector)
        .next()
        .map(jsoup_text)
        .and_then(|text| page_of(&text))
        .is_some_and(|(page, total)| page < total);
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn page_of(text: &str) -> Option<(u32, u32)> {
    let regex = Regex::new(r"Page (\d+) of (\d+)").ok()?;
    let captures = regex.captures(text)?;
    let page = captures.get(1)?.as_str().parse::<u32>().ok()?;
    let total = captures.get(2)?.as_str().parse::<u32>().ok()?;
    Some((page, total))
}

fn full_res_cover(url: &str) -> String {
    let regex = Regex::new(r"cover\.php\?u=([^&]+)").ok();
    let Some(encoded) = regex
        .as_ref()
        .and_then(|regex| regex.captures(url))
        .and_then(|captures| captures.get(1))
    else {
        return url.to_owned();
    };
    URL_SAFE_NO_PAD
        .decode(encoded.as_str())
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_else(|| url.to_owned())
}

fn meta_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let row_selector = parse_selector(".manga-metadata-grid .meta-row")?;
    let bold_selector = parse_selector("b")?;
    for row in doc.select(&row_selector) {
        let matches = row
            .select(&bold_selector)
            .next()
            .map(jsoup_text)
            .map(|text| text.trim().trim_end_matches(':').to_lowercase())
            .is_some_and(|text| text == label.to_lowercase());
        if !matches {
            continue;
        }
        let text = jsoup_text(row);
        let value = text
            .split_once(':')
            .map_or(text.as_str(), |(_, value)| value)
            .trim();
        return Ok((!value.is_empty()).then(|| value.to_owned()));
    }
    Ok(None)
}

fn alt_titles(doc: &Html) -> Result<Vec<String>, SourceError> {
    let selector = parse_selector(".manga-detail-alt")?;
    let Some(element) = doc.select(&selector).next() else {
        return Ok(Vec::new());
    };
    Ok(own_text(element)
        .split([',', '、'])
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .collect())
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let genre_selector = parse_selector(".genre-tag-pill")?;
    let status_selector = parse_selector(".badge-status")?;
    let poster_selector = parse_selector(".manga-detail-poster img")?;
    let synopsis_selector = parse_selector("#synopsis-content")?;
    let rating_selector = parse_selector(".h0rating")?;
    let votes_selector = parse_selector(".rating-reviews-text")?;

    let genre = doc
        .select(&genre_selector)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let status = match doc
        .select(&status_selector)
        .next()
        .map(jsoup_text)
        .map(|text| text.to_lowercase())
        .as_deref()
    {
        Some("ongoing") => 1,
        Some("completed") => 2,
        _ => 0,
    };
    let thumbnail_url = doc
        .select(&poster_selector)
        .next()
        .map(|image| full_res_cover(&abs_url(base, image, "src")));

    let score = doc
        .select(&rating_selector)
        .next()
        .and_then(|element| element.attr("data-score"))
        .map(str::trim)
        .and_then(|score| score.parse::<f64>().ok());
    let votes = doc
        .select(&votes_selector)
        .next()
        .map(jsoup_text)
        .and_then(|text| votes_of(&text));

    let mut description = Description::default();
    description.description(
        doc.select(&synopsis_selector)
            .next()
            .map(jsoup_text)
            .as_deref(),
    );
    description.rating(score, 5.0, votes);
    let followers_text = meta_value(doc, "Followers")?;
    let magazine = meta_value(doc, "Magazine")?;
    let views_text = meta_value(doc, "Views")?;
    let released = meta_value(doc, "Released")?;
    let alts = alt_titles(doc)?;
    description.field("Followers", followers_text.as_deref());
    description.field("Magazine", magazine.as_deref());
    description.field("Views", views_text.as_deref());
    description.field("Year", released.as_deref());
    description.alt_titles(&alts, "Associated Name(s)");

    let mut extra_info = Vec::new();
    if let Some(value) = magazine {
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Magazine".to_owned(),
            value,
        });
    }
    if let Some(value) = released {
        extra_info.push(ext_common::api::ExtraInfo {
            label: "Year".to_owned(),
            value,
        });
    }

    Ok(SManga {
        author: meta_value(doc, "Author")?,
        artist: meta_value(doc, "Artist")?,
        genre: Some(genre),
        status,
        thumbnail_url,
        description: description.build(),
        stats: ext_common::api::MangaStats {
            views: views_text.as_deref().and_then(parse_count),
            followers: followers_text.as_deref().and_then(parse_count),
            ..Default::default()
        },
        rating: score.and_then(|value| {
            ext_common::metadata::rating_from_scale(
                value,
                5.0,
                votes.and_then(|count| i32::try_from(count).ok()),
            )
        }),
        alt_titles: alts,
        extra_info,
        initialized: true,
        ..SManga::default()
    })
}

fn votes_of(text: &str) -> Option<i64> {
    let regex = Regex::new(r"\d[\d,]*").ok()?;
    let matched = regex.find(text)?.as_str().replace(',', "");
    matched.parse::<i64>().ok()
}

fn parse_count(text: &str) -> Option<i64> {
    let cleaned = text.trim().replace(',', "");
    if cleaned.is_empty() {
        return None;
    }
    let (num_part, multiplier) = match cleaned.chars().last()? {
        'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let parsed = num_part.trim().parse::<f64>().ok()?;
    if !parsed.is_finite() {
        return None;
    }
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "counts fit in i64"
    )]
    Some((parsed * multiplier).round() as i64)
}

fn parse_chapter_date(raw: &str) -> i64 {
    let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S") else {
        return 0;
    };
    FixedOffset::east_opt(CHAPTER_ZONE_OFFSET).map_or(0, |zone| {
        zone.from_local_datetime(&naive)
            .single()
            .map_or(0, |datetime| datetime.timestamp_millis())
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector("a.chapter-card-item")?;
    let name_selector = parse_selector(".chapter-name-text")?;
    let date_selector = parse_selector(".chapter-meta-col span[title]")?;

    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for item in doc.select(&item_selector) {
        let url = abs_url_without_domain(base, item, "href");
        if !seen.insert(url.clone()) {
            continue;
        }
        let name = item
            .select(&name_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .chapter-name-text".to_owned()))?;
        let date_upload = item
            .select(&date_selector)
            .next()
            .and_then(|element| element.attr("title"))
            .map_or(0, parse_chapter_date);
        chapters.push(SChapter {
            url,
            name,
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

#[async_trait]
impl Source for Jestful {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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
        let (doc, base) = self.get_doc(&list_url(page, "views")).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&list_url(page, "last_update")).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&search_url(page, query, filters)).await?;
        parse_mangas_page(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let chapters = parse_chapters(&doc, &base)?;
        let mut details = parse_details(&doc, &base)?;
        details.title.clone_from(&manga.title);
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
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        let image_selector = parse_selector("img.reader-img")?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_use_the_recorded_query() {
        assert_eq!(
            list_url(2, "views"),
            "https://jestful.net/manga-list.html?page=2&sort=views&sort_type=DESC"
        );
    }

    #[test]
    fn search_url_starts_with_the_name_parameter() {
        assert_eq!(
            search_url(1, "love", &[]),
            "https://jestful.net/manga-list.html?&name=love&page=1&sort=last_update&sort_type=DESC"
        );
    }

    #[test]
    fn page_of_reads_the_indicator() {
        assert_eq!(page_of("\nPage 1 of 400 "), Some((1, 400)));
        assert_eq!(page_of("Page 400 of 400"), Some((400, 400)));
        assert_eq!(page_of("no pages"), None);
    }

    #[test]
    fn full_res_cover_decodes_the_cover_parameter() {
        let url = "https://jestful.net/app/manga/themes/modern/cover.php?u=aHR0cHM6Ly9qNC5qZmltdjIueHl6L2ltYWdlcy9hLmpwZw&w=120";
        assert_eq!(full_res_cover(url), "https://j4.jfimv2.xyz/images/a.jpg");
        assert_eq!(
            full_res_cover("https://j4.jfimv2.xyz/images/a.jpg"),
            "https://j4.jfimv2.xyz/images/a.jpg"
        );
        assert_eq!(
            full_res_cover("https://jestful.net/app/manga/themes/modern/cover.php?u=%21"),
            "https://jestful.net/app/manga/themes/modern/cover.php?u=%21"
        );
    }

    #[test]
    fn votes_of_reads_the_first_number() {
        assert_eq!(votes_of("542 reviews"), Some(542));
        assert_eq!(votes_of("1,234 reviews"), Some(1_234));
        assert_eq!(votes_of("no votes"), None);
    }

    #[test]
    fn chapter_dates_use_the_singapore_offset() {
        assert_eq!(parse_chapter_date("2020-10-05 22:10:02"), 1_601_907_002_000);
        assert_eq!(parse_chapter_date("5 years ago"), 0);
    }
}
