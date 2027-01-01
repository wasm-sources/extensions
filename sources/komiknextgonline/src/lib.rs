#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::DateTime;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://komiknextgonline.com";
const SOURCE_ID: i64 = 5_850_393_134_813_310_906;

const CATEGORIES: &[(&str, &str)] = &[
    ("Semua", ""),
    ("Pendidikan", "pendidikan"),
    ("Persahabatan", "persahabatan"),
    ("Anak Islami", "anak-islami"),
    ("Horor dan Misteri", "horor-dan-misteri"),
];

static TITLE_PREFIX_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^#\d+\.\s*").ok());
static COVER_SUFFIX_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\s+cover$").ok());

pub struct KomikNextGOnline {
    info: SourceInfo,
    net: Net,
}

impl KomikNextGOnline {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Komik Next G Online".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Komik Next G Online ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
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

fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
    let invalid = |error: url::ParseError| SourceError::Other(format!("invalid url: {error}"));
    if !query.trim().is_empty() {
        let mut url = Url::parse(BASE_URL).map_err(invalid)?;
        if page > 1 {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .push("page")
                .push(&page.to_string());
        }
        url.query_pairs_mut().append_pair("s", query);
        return Ok(url.to_string());
    }
    let state = filters
        .iter()
        .find(|change| change.position == 1)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    let part = CATEGORIES.get(state).map_or("", |(_, part)| *part);
    let mut url = if part.is_empty() {
        Url::parse(BASE_URL).map_err(invalid)?
    } else {
        Url::parse(&format!("{BASE_URL}/{part}")).map_err(invalid)?
    };
    if page > 1 {
        url.query_pairs_mut()
            .append_pair("comics_paged", &page.to_string());
    }
    Ok(url.to_string())
}

fn parse_popular(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let wrapper_sel = selector("span.comic-thumbnail-wrapper")?;
    let img_sel = selector("img")?;
    let link_sel = selector("a")?;
    let mut mangas = Vec::new();
    for element in doc.select(&wrapper_sel) {
        let image = element
            .select(&img_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic thumbnail".to_owned()))?;
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(replace(
                image.attr("alt").unwrap_or_default(),
                COVER_SUFFIX_RE.as_ref(),
            )),
            thumbnail_url: Some(abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    let next_sel = selector(".nav-previous a")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_search(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector("#left-content ul#comic-list li.comic, #left-content article.comic")?;
    let title_sel = selector(".comic-title, .entry-title")?;
    let link_sel = selector("a")?;
    let img_sel = selector("img")?;
    let mut mangas = Vec::new();
    for element in doc.select(&card_sel) {
        let title = element
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic title".to_owned()))?;
        let link = element
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing comic link".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, link, "href")),
            title: Some(replace(&jsoup_text(title), TITLE_PREFIX_RE.as_ref())),
            thumbnail_url: element
                .select(&img_sel)
                .next()
                .map(|img| abs_url(base, img, "src")),
            ..SManga::default()
        });
    }
    let next_sel = selector("a.next.page-numbers")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn parse_details(doc: &Html, base: &Url) -> Result<(SManga, SChapter), SourceError> {
    let title_sel = selector(r#"meta[property="og:title"]"#)?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing og:title".to_owned()))?;
    let title = title.attr("content").unwrap_or_default();
    let description_sel = selector(r#"meta[property="og:description"]"#)?;
    let description = doc
        .select(&description_sel)
        .next()
        .map(|meta| meta.attr("content").unwrap_or_default().to_owned());
    let image_sel = selector(r#"meta[property="og:image"]"#)?;
    let thumbnail_url = doc
        .select(&image_sel)
        .next()
        .map(|meta| abs_url(base, meta, "content"));
    let manga = SManga {
        title: Some(substring_before(title, " - ")),
        description,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        thumbnail_url,
        ..SManga::default()
    };

    let url_sel = selector(r#"meta[property="og:url"]"#)?;
    let url = doc
        .select(&url_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing og:url".to_owned()))?;
    let date_sel = selector(r#"meta[property="article:published_time"]"#)?;
    let date_upload = doc
        .select(&date_sel)
        .next()
        .and_then(|meta| meta.attr("content"))
        .map_or(0, parse_instant);
    let chapter = SChapter {
        url: strip_domain(&abs_url(base, url, "content")),
        name: "Chapter 1".to_owned(),
        chapter_number: -1.0,
        scanlator: None,
        date_upload,
        memo: serde_json::Map::new(),
        ..Default::default()
    };
    Ok((manga, chapter))
}

fn parse_instant(raw: &str) -> i64 {
    DateTime::parse_from_rfc3339(raw).map_or(0, |date| date.timestamp_millis())
}

fn substring_before(text: &str, marker: &str) -> String {
    text.split_once(marker)
        .map_or_else(|| text.to_owned(), |(before, _)| before.to_owned())
}

fn replace(text: &str, pattern: Option<&Regex>) -> String {
    pattern.map_or_else(|| text.to_owned(), |re| re.replace(text, "").into_owned())
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = percent_decode(parsed.path());
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(&percent_decode(query));
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(&percent_decode(fragment));
            }
            out
        },
    )
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex_val),
                bytes.get(index + 2).copied().and_then(hex_val),
            )
        {
            out.push((high << 4) | low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[async_trait]
impl Source for KomikNextGOnline {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "Filter akan diabaikan jika ada pencarian teks".to_owned(),
            },
            Filter::Select {
                name: "Kategori".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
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
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/comic/page/{page}/"))
            .await?;
        parse_popular(&doc, &base)
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(&search_url(page, query, filters)?).await?;
        parse_search(&doc, &base)
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let (mut details, chapter) = parse_details(&doc, &base)?;
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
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
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let sel = selector("div#spliced-comic img")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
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

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn text_searches_keep_the_base_path_and_page_number() {
        assert_eq!(
            search_url(1, "love", &[]).unwrap(),
            "https://komiknextgonline.com/?s=love"
        );
        assert_eq!(
            search_url(2, "love", &[]).unwrap(),
            "https://komiknextgonline.com/page/2?s=love"
        );
    }

    #[test]
    fn category_searches_use_the_filter_path() {
        assert_eq!(
            search_url(1, "", &[change(1, 2)]).unwrap(),
            "https://komiknextgonline.com/persahabatan"
        );
        assert_eq!(
            search_url(3, "", &[change(1, 4)]).unwrap(),
            "https://komiknextgonline.com/horor-dan-misteri?comics_paged=3"
        );
        assert_eq!(
            search_url(2, "", &[change(1, 0)]).unwrap(),
            "https://komiknextgonline.com/?comics_paged=2"
        );
    }

    #[test]
    fn titles_lose_their_prefix_and_cover_suffix() {
        assert_eq!(
            replace("#12. Belajar Menabung", TITLE_PREFIX_RE.as_ref()),
            "Belajar Menabung"
        );
        assert_eq!(
            replace("Belajar Menabung Cover", COVER_SUFFIX_RE.as_ref()),
            "Belajar Menabung"
        );
        assert_eq!(
            replace("Belajar Menabung", COVER_SUFFIX_RE.as_ref()),
            "Belajar Menabung"
        );
    }

    #[test]
    fn og_titles_keep_the_part_before_the_separator() {
        assert_eq!(
            substring_before(
                "Sahabat dalam Warna - Baca Komik Anak Gratis - Next G",
                " - "
            ),
            "Sahabat dalam Warna"
        );
        assert_eq!(substring_before("No separator", " - "), "No separator");
    }

    #[test]
    fn published_times_parse_to_epoch_millis() {
        assert_eq!(
            parse_instant("2026-12-06T15:54:04+07:00"),
            1_796_547_244_000
        );
        assert_eq!(parse_instant("not-a-date"), 0);
    }
}
