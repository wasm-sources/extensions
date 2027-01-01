mod markdown;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element, ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://susunova.xyz";
const SOURCE_ID: i64 = 7_992_964_878_104_442_620;

const SORTS: &[(&str, &str); 2] = &[("Popular", "popular"), ("Latest", "latest")];
const GENRES: &[(&str, &str); 28] = &[
    ("All", ""),
    ("Action", "action"),
    ("Adult", "adult"),
    ("Adventure", "adventure"),
    ("Award Winning", "award-winning"),
    ("Comedy", "comedy"),
    ("Drama", "drama"),
    ("Fantasy", "fantasy"),
    ("Hentai", "hentai"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Mature", "mature"),
    ("Mystery", "mystery"),
    ("Psychological", "psychological"),
    ("Reincarnation", "reincarnation"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-fi", "sci-fi"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Smut", "smut"),
    ("Sports", "sports"),
    ("Supernatural", "supernatural"),
    ("Tragedy", "tragedy"),
    ("Yaoi", "yaoi"),
];
const TYPES: &[(&str, &str); 5] = &[
    ("All", ""),
    ("Manga", "Manga"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
    ("Comic", "Comic"),
];
const LANGUAGES: &[(&str, &str); 7] = &[
    ("All", ""),
    ("Indonesia", "indonesia"),
    ("English", "english"),
    ("Japanese", "japanese"),
    ("Korean", "korean"),
    ("Chinese (Simplified)", "chinese_simplified"),
    ("Chinese (Traditional)", "chinese_traditional"),
];
const NATIONS: &[(&str, &str); 6] = &[
    ("All", ""),
    ("Japan", "japan"),
    ("Korea", "korea"),
    ("Indonesia", "indonesia"),
    ("Western", "western"),
    ("China", "china"),
];
const STATUSES: &[(&str, &str); 4] = &[
    ("All", ""),
    ("Ongoing", "ongoing"),
    ("Completed", "completed"),
    ("Hiatus", "hiatus"),
];

static RELATIVE_DATE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(\d+)\s+(second|minute|hour|day|week|month|year)s?\s+ago").ok());
static CHAPTER_NUMBER_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\d+(?:\.\d+)?").ok());

pub struct Susunova {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

#[derive(Default)]
struct Catalog {
    sort: usize,
    genre: usize,
    kind: usize,
    language: usize,
    nation: usize,
    status: usize,
}

impl Catalog {
    fn from_changes(changes: &[FilterChange]) -> Self {
        let mut catalog = Self::default();
        for change in changes {
            let state = change
                .select_state
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0);
            match change.position {
                0 => catalog.sort = state.min(SORTS.len() - 1),
                1 => catalog.genre = state.min(GENRES.len() - 1),
                2 => catalog.kind = state.min(TYPES.len() - 1),
                3 => catalog.language = state.min(LANGUAGES.len() - 1),
                4 => catalog.nation = state.min(NATIONS.len() - 1),
                5 => catalog.status = state.min(STATUSES.len() - 1),
                _ => {}
            }
        }
        catalog
    }

    fn sort(&self) -> &'static str {
        SORTS.get(self.sort).unwrap_or(&SORTS[0]).1
    }

    fn pairs(&self) -> [(&'static str, &'static str); 5] {
        [
            ("genre", GENRES.get(self.genre).unwrap_or(&GENRES[0]).1),
            ("criteria", TYPES.get(self.kind).unwrap_or(&TYPES[0]).1),
            (
                "language",
                LANGUAGES.get(self.language).unwrap_or(&LANGUAGES[0]).1,
            ),
            ("nation", NATIONS.get(self.nation).unwrap_or(&NATIONS[0]).1),
            (
                "status",
                STATUSES.get(self.status).unwrap_or(&STATUSES[0]).1,
            ),
        ]
    }
}

impl Susunova {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Susunova".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Susunova ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn catalog(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let catalog = Catalog::from_changes(filters);
        let mut url = Url::parse(&format!("{BASE_URL}/catalog/manga"))
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("sort", sort);
            pairs.append_pair("page", &page.to_string());
            if !query.is_empty() {
                pairs.append_pair("q", query);
            }
            for (name, value) in catalog.pairs() {
                if !value.is_empty() {
                    pairs.append_pair(name, value);
                }
            }
        }
        let (doc, base) = self.get_doc(url.as_str()).await?;
        catalog_page(&doc, &base)
    }

    async fn fetch_manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        parse_details(&doc, &base, &mut manga)?;
        manga.initialized = true;
        let chapters = parse_chapters(&doc, &base, (self.now)())?;
        Ok(MangaUpdate {
            manga,
            chapters,
            related: None,
        })
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_else(Vec::new, Iterator::collect);
        if segments.first() != Some(&"manga") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/manga/{slug}"),
            ..SManga::default()
        };
        let (doc, base) = self.get_doc(&format!("{BASE_URL}{}", manga.url)).await?;
        let mut manga = manga;
        parse_details(&doc, &base, &mut manga)?;
        Ok(Some(manga))
    }

    async fn fetch_bytes(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for Susunova {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok([
            SORTS.as_slice(),
            GENRES,
            TYPES,
            LANGUAGES,
            NATIONS,
            STATUSES,
        ]
        .iter()
        .zip(["Sort by", "Genre", "Type", "Language", "Nation", "Status"])
        .map(|(options, name)| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        })
        .collect())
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
        self.catalog(page, "", "popular", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.catalog(page, "", "latest", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let catalog = Catalog::from_changes(filters);
        self.catalog(page, query.trim(), catalog.sort(), filters)
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        self.fetch_manga_update(manga, chapters, fetch_details, fetch_chapters)
            .await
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
        let sel = selector("img[alt^=Page]")?;
        Ok(doc
            .select(&sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, image, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::NotFound)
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
        let fetched = self.fetch_bytes(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_bytes(url).await
    }
}

fn catalog_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let card_sel = selector("a[href*=\"/manga/\"]")?;
    let heading_sel = selector("h3")?;
    let image_sel = selector("img")?;
    let mut mangas = Vec::new();
    for card in doc.select(&card_sel) {
        if card.select(&heading_sel).next().is_none() {
            continue;
        }
        mangas.push(parse_card(base, card, &heading_sel, &image_sel)?);
    }
    let has_next_page = doc.select(&selector("a[rel=next]")?).next().is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_card(
    base: &Url,
    card: ElementRef<'_>,
    heading_sel: &Selector,
    image_sel: &Selector,
) -> Result<SManga, SourceError> {
    let title = card
        .select(heading_sel)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing card title".to_owned()))?;
    Ok(SManga {
        title: Some(title),
        url: strip_domain(&abs_url(base, card, "href")),
        thumbnail_url: card
            .select(image_sel)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_details(doc: &Html, base: &Url, manga: &mut SManga) -> Result<(), SourceError> {
    let heading = doc
        .select(&selector("h1")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    manga.title = Some(jsoup_text(heading));
    manga.thumbnail_url = doc
        .select(&selector("img[alt$=cover]")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    manga.author = info_value(doc, "Author")?;

    let genres: Vec<String> = doc
        .select(&selector("div.mt-4.flex-wrap > span.rounded-full")?)
        .map(jsoup_text)
        .collect();
    let genres = genres.join(", ");
    manga.genre = (!genres.is_empty()).then_some(genres);

    let span_sel = selector("span")?;
    let badges: Vec<String> = heading
        .prev_sibling_element()
        .map_or_else(Vec::new, |sibling| {
            sibling
                .select(&span_sel)
                .map(|badge| jsoup_text(badge).to_lowercase())
                .collect()
        });
    manga.status = if badges.iter().any(|badge| badge.contains("ongoing")) {
        1
    } else if badges.iter().any(|badge| badge.contains("completed")) {
        2
    } else if badges.iter().any(|badge| badge.contains("hiatus")) {
        3
    } else {
        0
    };

    let description = doc
        .select(&selector("p.whitespace-pre-line")?)
        .next()
        .map(jsoup_text);
    let alt_titles: Vec<String> = heading
        .next_sibling_element()
        .filter(|sibling| sibling.value().name() == "p")
        .map(jsoup_text)
        .into_iter()
        .collect();
    let mut builder = MarkdownDescription::default();
    builder.description(description.as_deref());
    builder.alt_titles(&alt_titles);
    manga.alt_titles = alt_titles;
    manga.description = builder.build();
    Ok(())
}

fn parse_chapters(doc: &Html, base: &Url, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let sel = selector("div[x-show=\"tab === 'chapters'\"] a[href]")?;
    let name_sel = selector("span.truncate")?;
    let span_sel = selector("span")?;
    let mut chapters = Vec::new();
    for row in doc.select(&sel) {
        let chapter_name = row
            .select(&name_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
        let locked = row.select(&span_sel).any(|span| jsoup_text(span) == "Lock");
        let name = if locked {
            format!("🔒 {chapter_name}")
        } else {
            chapter_name.clone()
        };
        let number_str = CHAPTER_NUMBER_RE
            .as_ref()
            .and_then(|regex| regex.find(&chapter_name))
            .map(|found| found.as_str());
        let chapter_number = number_str
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(-1.0);
        let number = number_str
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
            .map(ext_common::metadata::chapter_number_string);
        let date_upload = row
            .select(&span_sel)
            .find_map(|span| parse_relative_date(&jsoup_text(span), now))
            .unwrap_or(0);
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, row, "href")),
            name,
            chapter_number,
            number,
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn info_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let div_sel = selector("div")?;
    let wanted = label.to_lowercase();
    for div in doc.select(&div_sel) {
        let labelled = div
            .children()
            .filter_map(ElementRef::wrap)
            .filter(|child| child.value().name() == "span")
            .any(|span| own_text(span).to_lowercase().contains(&wanted));
        if !labelled {
            continue;
        }
        if let Some(paragraph) = div
            .children()
            .filter_map(ElementRef::wrap)
            .find(|child| child.value().name() == "p")
        {
            return Ok(Some(jsoup_text(paragraph)));
        }
    }
    Ok(None)
}

fn parse_relative_date(text: &str, now: i64) -> Option<i64> {
    let captures = RELATIVE_DATE_RE.as_ref()?.captures(text)?;
    let amount = captures.get(1)?.as_str().parse::<i64>().ok()?;
    let unit = captures.get(2)?.as_str();
    let milliseconds = match unit {
        "second" => amount.checked_mul(1_000)?,
        "minute" => amount.checked_mul(60_000)?,
        "hour" => amount.checked_mul(3_600_000)?,
        "day" => amount.checked_mul(86_400_000)?,
        "week" => amount.checked_mul(7 * 86_400_000)?,
        "month" => amount.checked_mul(30 * 86_400_000)?,
        _ => amount.checked_mul(365 * 86_400_000)?,
    };
    now.checked_sub(milliseconds)
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(tag) if tag.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(base_el) = doc.select(&sel).next()
        && let Some(href) = base_el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_relative_dates() {
        let now = 1_796_593_061_935;
        assert_eq!(
            parse_relative_date("1 month ago", now),
            Some(now - 2_592_000_000)
        );
        assert_eq!(
            parse_relative_date("2 days ago", now),
            Some(now - 172_800_000)
        );
        assert_eq!(
            parse_relative_date("3 hours ago", now),
            Some(now - 10_800_000)
        );
        assert_eq!(parse_relative_date("Chapter 26", now), None);
    }

    #[test]
    fn builds_the_filter_list() {
        let source = Susunova::new("all", Net::Tape("unused".into()), Arc::new(|| 0));
        let filters = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(source.filters())
            .unwrap();
        assert_eq!(filters.len(), 6);
        assert_eq!(
            *filters.get(1).unwrap(),
            Filter::Select {
                name: "Genre".to_owned(),
                values: GENRES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            }
        );
    }

    #[test]
    fn maps_filter_changes_to_the_catalog() {
        let catalog = Catalog::from_changes(&[
            FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                select_state: Some(5),
                ..FilterChange::default()
            },
        ]);
        assert_eq!(catalog.sort(), "latest");
        assert_eq!(catalog.pairs()[0], ("genre", "comedy"));
        assert_eq!(Catalog::default().pairs()[0], ("genre", ""));
    }

    #[test]
    fn strips_the_domain_from_links() {
        assert_eq!(
            strip_domain("https://susunova.xyz/manga/a?x=1#y"),
            "/manga/a?x=1#y"
        );
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
