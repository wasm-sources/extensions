#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;

use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;

use crate::dto::FoldersDto;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://doujins.com";
const SOURCE_ID: i64 = 3_733_450_486_998_805_728;
const PAGE_DAYS: i64 = 3;
const HOST_OFFSET_SECONDS: i32 = 7 * 3600;

const SERIES_OPTIONS: &[(&str, &str)] = &[
    ("None", ""),
    (
        "Doujins - Original Series",
        "/doujins-original-series-19934",
    ),
    ("Hentai Magazine Chapters", "/hentai-magazine-chapters-2766"),
    ("Hentai Manga", "/hentai-manga-19"),
    ("Fate Grand Order", "/fate-grand-order-doujins-28615"),
    (
        "CG Sets - Original Series",
        "/cg-sets-original-series-14865",
    ),
    ("Touhou", "/touhou-doujins-7748"),
    ("Naruto", "/naruto-doujins-5761"),
    ("Kantai Collection", "/kantai-collection-doujins-22720"),
    ("Hentai Game CG-Sets", "/hentai-game-cg-sets-2422"),
    ("One Piece", "/one-piece-doujins-6080"),
    ("Granblue Fantasy", "/granblue-fantasy-doujins-28177"),
    ("Azur Lane", "/azur-lane-doujins-34298"),
    ("Sword Art Online", "/sword-art-online-doujins-7246"),
    ("Idolmaster", "/idolmaster-4281"),
    ("My Hero Academia", "/my-hero-academia-doujins-28744"),
    ("Love Live", "/love-live-doujins-21865"),
    ("Pokemon", "/pokemon-doujins-6393"),
    ("Dragon Ball", "/dragon-ball-doujins-1238"),
    ("CGs - Mixed Series", "/cgs-mixed-series-35311"),
    ("Doujins - Mixed Series", "/doujins-mixed-series-20091"),
    ("Hentai Magazine Chapters", "/hentai-magazine-chapters-2766"),
    (
        "Hentai Magazine Chapters - Super-Shorts",
        "/hentai-magazine-chapters-super-shorts-19933",
    ),
    ("Hentai Manga", "/hentai-manga-19"),
];

const PERIOD_OPTIONS: &[(&str, &str)] = &[
    ("This Month", "/top"),
    ("This Year", "/top/year"),
    ("All Time", "/top/all"),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Newest First", ""),
    ("Oldest First", "created_at"),
    ("Alphabetical", "name"),
    ("Rating", "-cached_score"),
    ("Popularity", "-cached_views"),
];

pub struct Doujins {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl Doujins {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Doujins".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Doujins ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn get_page(&self, url: String) -> Result<(Html, String), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok((Html::parse_document(&response.text()), response.url))
    }

    async fn get_document(&self, url: String) -> Result<Html, SourceError> {
        Ok(self.get_page(url).await?.0)
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn latest_url(&self, page: i32) -> String {
        let day = (self.now)().div_euclid(86_400_000);
        let end_day = day + 1 - PAGE_DAYS * i64::from(page - 1);
        let end = end_day.saturating_mul(86_400);
        let start = end_day.saturating_sub(PAGE_DAYS).saturating_mul(86_400);
        format!("{BASE_URL}/folders?start={start}&end={end}")
    }
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split(is_html_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn set_url_without_domain(value: &str) -> String {
    let rest = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    match rest {
        Some(rest) => rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned()),
        None => value.to_owned(),
    }
}

fn option_value(options: &[(&str, &str)], position: i32, changes: &[FilterChange]) -> String {
    let state = changes
        .iter()
        .filter(|change| change.position == position)
        .find_map(|change| {
            change
                .select_state
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn parse_gallery_page(document: &Html) -> Result<MangasPage, SourceError> {
    let pagination = document.select(&selector(".pagination")?).next();
    let cards =
        selector("div:not(.premium-folder) > .thumbnail-doujin a.gallery-visited-from-favorites")?;
    let title_sel = selector("div.title .text")?;
    let artist_sel = selector(".single-line strong")?;
    let image_sel = selector("img")?;
    let mut mangas = Vec::new();
    for anchor in document.select(&cards) {
        let title = anchor
            .select(&title_sel)
            .next()
            .map_or_else(String::new, jsoup_text);
        let parent = anchor
            .parent()
            .and_then(ElementRef::wrap)
            .ok_or_else(|| SourceError::Other("missing card parent".to_owned()))?;
        let sibling = parent
            .next_siblings()
            .find_map(ElementRef::wrap)
            .ok_or_else(|| SourceError::Other("missing card info".to_owned()))?;
        let artist = sibling
            .select(&artist_sel)
            .last()
            .map(jsoup_text)
            .map(|text| {
                text.split_once("Artist: ")
                    .map_or_else(|| text.clone(), |(_, after)| after.to_owned())
            });
        mangas.push(SManga {
            url: set_url_without_domain(anchor.attr("href").unwrap_or_default()),
            title: Some(title),
            artist: artist.clone(),
            author: artist,
            thumbnail_url: anchor
                .select(&image_sel)
                .next()
                .map(|image| image.attr("srcset").map_or_else(String::new, str::to_owned)),
            ..SManga::default()
        });
    }
    let has_next_page = match pagination {
        Some(pagination) => {
            let last = selector("li.page-item:last-child")?;
            !pagination.select(&last).any(|item| {
                item.attr("class")
                    .is_some_and(|class| class.split_ascii_whitespace().any(|c| c == "disabled"))
            })
        }
        None => false,
    };
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn parse_date(date: &str) -> i64 {
    let Some(zone) = FixedOffset::east_opt(HOST_OFFSET_SECONDS) else {
        return 0;
    };
    for suffix in ["th", "st", "nd", "rd"] {
        let format = format!("%B %-d{suffix}, %Y");
        if let Ok(parsed) = NaiveDate::parse_from_str(date, &format)
            && let Some(midnight) = parsed.and_hms_opt(0, 0, 0)
            && let Some(instant) = zone.from_local_datetime(&midnight).single()
        {
            return instant.timestamp_millis();
        }
    }
    0
}

#[async_trait]
impl Source for Doujins {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let select = |name: &str, options: &[(&str, &str)]| Filter::Select {
            name: name.to_owned(),
            values: options
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        };
        Ok(vec![
            Filter::Header {
                name: "Text search ignores series and period filters".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Series filter overrides period filter".to_owned(),
            },
            select("Series", SERIES_OPTIONS),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Period filter only applies at initial page".to_owned(),
            },
            select("Period", PERIOD_OPTIONS),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Sort only works with text search and series filter".to_owned(),
            },
            select("Sort", SORT_OPTIONS),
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let document = self.get_document(format!("{BASE_URL}/top/month")).await?;
        parse_gallery_page(&document)
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let response = self
            .net
            .send(Request::get(self.latest_url(page)))
            .await?
            .success()?;
        let folders: FoldersDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        Ok(MangasPage {
            mangas: folders
                .folders
                .into_iter()
                .map(|folder| {
                    let artist =
                        (!folder.artist_list.is_empty()).then(|| folder.artist_list.clone());
                    SManga {
                        url: set_url_without_domain(&folder.link),
                        title: Some(folder.name),
                        artist: artist.clone(),
                        author: artist,
                        genre: Some(
                            folder
                                .tags
                                .iter()
                                .map(|tag| tag.tag.clone())
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                        thumbnail_url: Some(folder.thumbnail2),
                        ..SManga::default()
                    }
                })
                .collect(),
            has_next_page: true,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let series = option_value(SERIES_OPTIONS, 3, filters);
        let period = option_value(PERIOD_OPTIONS, 6, filters);
        let sort = option_value(SORT_OPTIONS, 9, filters);
        let url = if !query.is_empty() {
            format!(
                "{BASE_URL}/searches?words={}&page={page}&sort={}",
                encode_query(query),
                encode_query(&sort)
            )
        } else if !series.is_empty() {
            format!("{BASE_URL}{series}?sort={}", encode_query(&sort))
        } else {
            format!("{BASE_URL}{period}")
        };
        let document = self.get_document(url).await?;
        parse_gallery_page(&document)
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, response_url) = self.get_page(Self::manga_url(&manga)).await?;
        let title = document
            .select(&selector(".folder-title a")?)
            .next_back()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing .folder-title a".to_owned()))?;
        manga.title = Some(title);
        let artist = document
            .select(&selector(".gallery-artist a")?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        manga.artist = Some(artist.clone());
        manga.author = Some(artist);
        let genre = document
            .select(&selector(".tag-area")?)
            .next()
            .ok_or_else(|| SourceError::Other("missing .tag-area".to_owned()))?
            .select(&selector("a")?)
            .map(jsoup_text)
            .collect::<Vec<_>>()
            .join(", ");
        manga.genre = Some(genre);

        let scanlator = document
            .select(&selector("div.folder-message")?)
            .find(|message| jsoup_text(*message).contains("Translated"))
            .map(jsoup_text)
            .map_or_else(String::new, |text| {
                text.split_once("by:")
                    .map_or_else(|| text.clone(), |(_, after)| after.trim().to_owned())
            });
        let date_text = document
            .select(&selector(".text-md-right.text-sm-left > .folder-message")?)
            .next()
            .map(jsoup_text);
        let date = date_text.map_or(0, |text| {
            let value = text
                .split_once(" • ")
                .map_or(text.as_str(), |(before, _)| before);
            parse_date(value)
        });
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![SChapter {
                url: set_url_without_domain(&response_url),
                name: "Chapter".to_owned(),
                chapter_number: -1.0,
                scanlator: Some(scanlator),
                date_upload: date,
                memo: Map::new(),
                ..Default::default()
            }],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let page_url = Self::chapter_url(chapter);
        let document = self.get_document(page_url.clone()).await?;
        Ok(document
            .select(&selector(".doujin")?)
            .enumerate()
            .map(|(index, element)| {
                let link = element.attr("data-link").unwrap_or_default();
                let file = element.attr("data-file").unwrap_or_default();
                Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: format!("{page_url}{link}"),
                    image_url: Some(file.replace("amp;", "")),
                    music_key: None,
                }
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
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

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'.'
                    | b'_'
                    | b'~'
                    | b'!'
                    | b'$'
                    | b'&'
                    | b'\''
                    | b'('
                    | b')'
                    | b'*'
                    | b'+'
                    | b','
                    | b';'
                    | b'='
                    | b':'
                    | b'@'
                    | b'/'
                    | b'?'
            );
        if keep {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_572_803_956;

    #[test]
    fn latest_pages_cover_three_day_windows() {
        let source = Doujins::new("en", Net::Tape("unused".into()), Arc::new(|| NOW));
        assert_eq!(
            source.latest_url(1),
            "https://doujins.com/folders?start=1796342400&end=1796601600"
        );
        assert_eq!(
            source.latest_url(2),
            "https://doujins.com/folders?start=1796083200&end=1796342400"
        );
    }

    #[test]
    fn dates_use_the_ordinal_suffixes_and_the_recording_zone() {
        assert_eq!(parse_date("November 10th, 2026"), 1_794_243_600_000);
        assert_eq!(parse_date("December 1st, 2026"), 1_796_058_000_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn domains_are_stripped_only_from_absolute_urls() {
        assert_eq!(
            set_url_without_domain("https://doujins.com/hentai-manga/x-1"),
            "/hentai-manga/x-1"
        );
        assert_eq!(
            set_url_without_domain("idolmaster-doujins-4286?x=18"),
            "idolmaster-doujins-4286?x=18"
        );
    }
}
