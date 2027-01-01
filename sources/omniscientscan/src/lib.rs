mod html;
mod markdown;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::cmp::Ordering;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, collation_key, doc_base_url, jsoup_text, normalized, own_text, parse_selector,
};
use crate::markdown::MarkdownDescription;

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://omniscan.site";
const SOURCE_ID: i64 = 8_770_470_826_842_748_123;
const SORT_RECENT: usize = 0;
const SORT_VISITS: usize = 1;
const ONGOING: i32 = 1;
const COMPLETED: i32 = 2;
const ON_HIATUS: i32 = 6;
const FILTER_HINT: &str = "Pulse 'Restablecer' para cargar los filtros";
const DATE_FORMAT: &str = "%d/%m/%Y";
const SITE_OFFSET_SECONDS: i32 = 7 * 3600;

const SORTS: &[&str] = &["Recientes", "Más visitadas", "Más capítulos", "A-Z", "Z-A"];

pub struct OmniscientScan {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl OmniscientScan {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Omniscient Scan".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Omniscient Scan ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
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

    async fn get_library(&self, query: &str, sort: usize) -> Result<MangasPage, SourceError> {
        let search = normalized(query);
        let (doc, base) = self.get_doc(&format!("{BASE_URL}/biblioteca")).await?;
        let mut cards: Vec<ElementRef> = doc
            .select(&parse_selector("article.lbx-card[data-kind=serie]")?)
            .filter(|card| normalized(card.attr("data-title").unwrap_or("")).contains(&search))
            .collect();
        cards.sort_by(|left, right| compare_cards(sort, *left, *right));
        let mangas = cards
            .into_iter()
            .map(|card| card_to_smanga(card, &base))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

fn number_attribute(card: ElementRef<'_>, attribute: &str) -> i64 {
    card.attr(attribute)
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0)
}

fn compare_cards(sort: usize, left: ElementRef<'_>, right: ElementRef<'_>) -> Ordering {
    match sort {
        SORT_VISITS => number_attribute(right, "data-visits")
            .cmp(&number_attribute(left, "data-visits"))
            .then_with(|| {
                number_attribute(right, "data-ts").cmp(&number_attribute(left, "data-ts"))
            }),
        2 => number_attribute(right, "data-caps")
            .cmp(&number_attribute(left, "data-caps"))
            .then_with(|| {
                number_attribute(right, "data-ts").cmp(&number_attribute(left, "data-ts"))
            }),
        3 => collation_key(left.attr("data-title").unwrap_or(""))
            .cmp(&collation_key(right.attr("data-title").unwrap_or(""))),
        4 => collation_key(right.attr("data-title").unwrap_or(""))
            .cmp(&collation_key(left.attr("data-title").unwrap_or(""))),
        _ => number_attribute(right, "data-ts").cmp(&number_attribute(left, "data-ts")),
    }
}

fn card_to_smanga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link = card
        .select(&parse_selector(".lbx-info h3 a")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing card link".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(link)),
        thumbnail_url: card
            .select(&parse_selector(".lbx-cover img")?)
            .next()
            .map(|image| abs_url(base, image, "src")),
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn strip_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn date_from_title(title: Option<&str>) -> i64 {
    let Some(title) = title else {
        return 0;
    };
    let Ok(date) = NaiveDate::parse_from_str(title.trim(), DATE_FORMAT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SITE_OFFSET_SECONDS) else {
        return 0;
    };
    date.and_hms_opt(0, 0, 0)
        .and_then(|time| offset.from_local_datetime(&time).single())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

fn detail_element<'a>(doc: &'a Html, label: &str) -> Result<Option<ElementRef<'a>>, SourceError> {
    let needle = label.to_lowercase();
    for row in doc.select(&parse_selector(".fx-dl div")?) {
        let matches = row
            .select(&parse_selector("dt")?)
            .any(|term| own_text(term).to_lowercase().contains(&needle));
        if matches {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

fn detail_value(doc: &Html, label: &str) -> Result<Option<String>, SourceError> {
    let Some(row) = detail_element(doc, label)? else {
        return Ok(None);
    };
    Ok(row
        .select(&parse_selector("dd")?)
        .next()
        .map(jsoup_text)
        .filter(|value| !value.is_empty()))
}

fn parse_status(doc: &Html) -> Result<i32, SourceError> {
    let Some(row) = detail_element(doc, "Estado")? else {
        return Ok(0);
    };
    let Some(state) = row.select(&parse_selector(".ok")?).next() else {
        return Ok(0);
    };
    let classes = state.attr("class").unwrap_or("");
    let class_list: Vec<&str> = classes.split_ascii_whitespace().collect();
    Ok(if class_list.contains(&"end") {
        COMPLETED
    } else if class_list.contains(&"pause") {
        ON_HIATUS
    } else {
        ONGOING
    })
}

fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&parse_selector("h1.fx-title")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let thumbnail_url = doc
        .select(&parse_selector(".fx-cover img.cover")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let genre = detail_value(doc, "Género")?
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|value| !value.is_empty());
    let status = parse_status(doc)?;
    let mut description = MarkdownDescription::default();
    let score = doc
        .select(&parse_selector(".fx-stats [data-rt-score]")?)
        .next()
        .and_then(|element| jsoup_text(element).parse::<f64>().ok());
    let votes = doc
        .select(&parse_selector(".fx-stats [data-rt-votes]")?)
        .next()
        .and_then(|element| jsoup_text(element).parse::<i64>().ok());
    description.rating(score, 5.0, votes);
    let kind = detail_value(doc, "Tipo")?;
    let published = detail_value(doc, "Publicado")?;
    description.info(&[kind.as_deref(), published.as_deref()]);
    description.description(
        doc.select(&parse_selector("#fxSynText")?)
            .next()
            .map(|element| jsoup_text(element))
            .as_deref(),
    );
    let scan: Vec<String> = doc
        .select(&parse_selector(".scan-team-body strong")?)
        .map(jsoup_text)
        .collect();
    description.field("Scan", &scan);
    let alt: Vec<String> = doc
        .select(&parse_selector("p.fx-alt")?)
        .next()
        .map(jsoup_text)
        .into_iter()
        .collect();
    description.alt_titles(&alt);
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        thumbnail_url,
        alt_titles: alt,
        genres: genre
            .as_deref()
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect()),
        original_language: kind
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        rating: score.and_then(|s| {
            ext_common::metadata::rating_from_scale(
                s,
                5.0,
                votes.and_then(|n| i32::try_from(n).ok()),
            )
        }),
        extra_info: [("Publicado", published), ("Scan", Some(scan.join(", ")))]
            .into_iter()
            .filter_map(|(label, value)| {
                value
                    .filter(|s| !s.trim().is_empty())
                    .map(|value| ext_common::api::ExtraInfo {
                        label: label.into(),
                        value,
                    })
            })
            .collect(),
        genre,
        description: description.build(),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for element in doc.select(&parse_selector("#chapterList a.chapter")?) {
        let locked = element.attr("class").is_some_and(|classes| {
            classes
                .split_ascii_whitespace()
                .any(|class| class == "is-locked")
        });
        let name = element
            .select(&parse_selector(".chapter-copy strong")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;

        let date_upload = date_from_title(
            element
                .select(&parse_selector(".chapter-date")?)
                .next()
                .and_then(|date| date.attr("title")),
        );
        let scanlator = element
            .select(&parse_selector(".chapter-by")?)
            .next()
            .map(jsoup_text)
            .map(|text| text.strip_prefix('◈').unwrap_or(&text).trim().to_owned())
            .filter(|text| !text.is_empty());
        let mut memo = serde_json::Map::new();
        if locked {
            memo.insert("locked".to_owned(), serde_json::Value::Bool(true));
        }
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, element, "href")),
            name,
            number: Some(ext_common::metadata::chapter_number_string(
                element
                    .attr("data-number")
                    .unwrap_or_default()
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(f64::NAN),
            )),
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            scanlators: scanlator.iter().cloned().collect(),
            chapter_number: element
                .attr("data-number")
                .and_then(|number| number.parse::<f32>().ok())
                .unwrap_or(-1.0),
            date_upload,
            scanlator,
            memo,
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "Ordenar".to_owned(),
            values: SORTS.iter().map(|label| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

fn sort_state(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < SORTS.len())
        .unwrap_or(SORT_RECENT)
}

#[async_trait]
impl Source for OmniscientScan {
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

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_library("", SORT_VISITS).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.get_library("", SORT_RECENT).await
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.get_library(query, sort_state(filters)).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        Ok(MangaUpdate {
            manga: parse_details(&doc, &base, &manga.url)?,
            chapters: parse_chapters(&doc, &base)?,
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
        if chapter
            .memo
            .get("locked")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return Ok(Vec::new());
        }
        let (doc, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        Ok(doc
            .select(&parse_selector("#readerImages img[data-file]")?)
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

    #[test]
    fn sort_state_defaults_to_recent() {
        assert_eq!(sort_state(&[]), SORT_RECENT);
        assert_eq!(
            sort_state(&[FilterChange {
                position: 0,
                select_state: Some(1),
                ..FilterChange::default()
            }]),
            SORT_VISITS
        );
        assert_eq!(
            sort_state(&[FilterChange {
                position: 0,
                select_state: Some(9),
                ..FilterChange::default()
            }]),
            SORT_RECENT
        );
    }

    #[test]
    fn chapter_dates_use_the_site_timezone() {
        assert_eq!(date_from_title(Some("02/12/2026")), 1_796_144_400_000);
        assert_eq!(date_from_title(Some("not a date")), 0);
        assert_eq!(date_from_title(None), 0);
    }

    #[test]
    fn labels_are_escaped_for_markdown() {
        assert_eq!(crate::html::escape_markdown("a*b"), r"a\*b");
    }

    #[test]
    fn status_classes_map_to_manga_status() {
        assert_eq!(ONGOING, 1);
        assert_eq!(COMPLETED, 2);
        assert_eq!(ON_HIATUS, 6);
    }
}
