#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use chrono::{DateTime, Days, Months, TimeDelta, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://mangalivre.blog";
const SOURCE_ID: i64 = 588_678_420_372_440_028;
const NAME: &str = "Manga Livre Blog";
const DEFAULT_PAGE_SIZE: i64 = 12;

const RATING_MINS: &[(&str, &str)] = &[
    ("Qualquer avaliação", "0"),
    ("1 ou mais", "1"),
    ("2 ou mais", "2"),
    ("3 ou mais", "3"),
    ("4 ou mais", "4"),
    ("5 ou mais", "5"),
    ("6 ou mais", "6"),
    ("7 ou mais", "7"),
    ("8 ou mais", "8"),
    ("9 ou mais", "9"),
    ("10 ou mais", "10"),
];

const SORTS: &[(&str, &str)] = &[
    ("Título", "title"),
    ("Data de adição", "date"),
    ("Avaliação", "rating"),
];

const ORDERS: &[(&str, &str)] = &[("Crescente", "asc"), ("Decrescente", "desc")];

const RATING_POSITION: i32 = 0;
const SORT_POSITION: i32 = 1;
const ORDER_POSITION: i32 = 2;

static NUMBER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\d+").ok());

#[derive(Deserialize)]
struct ChaptersResponse {
    data: ChaptersData,
}

#[derive(Deserialize)]
struct ChaptersData {
    markup: String,
}

struct ChaptersPaging {
    ajax_url: String,
    manga_id: String,
    nonce: String,
    pages: i64,
}

impl ChaptersPaging {
    fn from_container(container: ElementRef<'_>) -> Self {
        let page_size = container
            .attr("data-page-size")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(DEFAULT_PAGE_SIZE);
        let total = container
            .attr("data-total-chapters")
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Self {
            ajax_url: container
                .attr("data-ajax-url")
                .unwrap_or_default()
                .to_owned(),
            manga_id: container
                .attr("data-manga-id")
                .unwrap_or_default()
                .to_owned(),
            nonce: container.attr("data-nonce").unwrap_or_default().to_owned(),
            pages: if page_size <= 0 {
                0
            } else {
                (total + page_size - 1) / page_size
            },
        }
    }

    fn request_url(&self, page: i64) -> Result<String, SourceError> {
        let mut url = Url::parse(&self.ajax_url)
            .map_err(|error| SourceError::Other(format!("invalid ajax url: {error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("action", "slimeread_manga_chapters");
            pairs.append_pair("manga_id", &self.manga_id);
            pairs.append_pair("nonce", &self.nonce);
            pairs.append_pair("page", &page.to_string());
            pairs.append_pair("search", "");
        }
        Ok(url.to_string())
    }
}

pub struct MangaLivreBlog {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

impl MangaLivreBlog {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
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
        let document = Html::parse_document(&response.text());
        let base = Url::parse(&response.url)
            .map_err(|error| SourceError::Other(format!("invalid url: {error}")))?;
        Ok((document, base))
    }

    fn search_url(page: i32, query: &str, filters: &[FilterChange]) -> Result<String, SourceError> {
        let mut url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        if query.is_empty() {
            url.path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?
                .pop_if_empty()
                .push("pesquisa");
        }
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("s", query);
            let rating_min = select_value(filters, RATING_POSITION, RATING_MINS, 0);
            let sort = select_value(filters, SORT_POSITION, SORTS, 0);
            let order = select_value(filters, ORDER_POSITION, ORDERS, 0);
            pairs.append_pair("rating_min", &rating_min);
            pairs.append_pair("sort", &sort);
            pairs.append_pair("order", &order);
            if page > 1 {
                pairs.append_pair("paged", &page.to_string());
            }
        }
        Ok(url.to_string())
    }

    async fn fetch_extra_chapters(
        &self,
        paging: &ChaptersPaging,
        now: i64,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut chapters = Vec::new();
        let mut page = 2;
        while page <= paging.pages {
            let chapters_url = paging.request_url(page)?;
            let response = self
                .net
                .send(Request::get(chapters_url).header("X-Requested-With", "XMLHttpRequest"))
                .await?
                .success()?;
            let parsed: ChaptersResponse = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("json: {error}")))?;
            let fragment = Html::parse_fragment(&parsed.data.markup);
            chapters.extend(parse_chapters(fragment.root_element(), now)?);
            page += 1;
        }
        Ok(chapters)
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
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            out
        },
    )
}

fn clean_thumbnail_url(url: &str) -> String {
    url.replace("-150x150", "")
}

fn select_value(
    filters: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
    default: usize,
) -> String {
    let index = filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(default);
    options
        .get(index)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

fn option_labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

fn manga_from_card(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let link_selector = Selector::parse("h3 a").ok()?;
    let image_selector = Selector::parse("img").ok()?;
    let link = card.select(&link_selector).next()?;
    let thumbnail_url = card
        .select(&image_selector)
        .next()
        .map(|image| abs_url(base, image, "src"))
        .map(|url| clean_thumbnail_url(&url));
    Some(SManga {
        title: Some(jsoup_text(link)),
        url: strip_domain(&abs_url(base, link, "href")),
        thumbnail_url,
        ..SManga::default()
    })
}

fn cards(document: &Html, css: &str, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_selector = selector(css)?;
    Ok(document
        .select(&card_selector)
        .filter_map(|card| manga_from_card(card, base))
        .collect())
}

fn search_cards(document: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let card_selector = selector(".manga-grid.search-results-grid .manga-card")?;
    let image_selector = selector("img")?;
    let title_selector = selector("h3.manga-card-title")?;
    let link_selector = selector("a.manga-card-link")?;
    let mut mangas = Vec::new();
    for card in document.select(&card_selector) {
        let image = card.select(&image_selector).next();
        let Some(title) = image
            .and_then(|image| image.attr("alt"))
            .filter(|alt| !alt.is_empty())
            .map(str::to_owned)
            .or_else(|| card.select(&title_selector).next().map(jsoup_text))
        else {
            continue;
        };
        let Some(link) = card.select(&link_selector).next() else {
            continue;
        };
        mangas.push(SManga {
            title: Some(title),
            url: strip_domain(&abs_url(base, link, "href")),
            thumbnail_url: image
                .map(|image| abs_url(base, image, "src"))
                .map(|url| clean_thumbnail_url(&url)),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn parse_status(status: &str) -> i32 {
    match status {
        "Em Lançamento" | "Em Andamento" => 1,
        "Completo" => 2,
        "Cancelado" => 6,
        "Pausado" | "Hiato" => 5,
        _ => 0,
    }
}

fn parse_details(document: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = document
        .select(&selector("h1.manga-title")?)
        .next()
        .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
    let thumbnail_url = document
        .select(&selector(".manga-cover img")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let description = document
        .select(&selector(".synopsis-content")?)
        .next()
        .map(jsoup_text);
    let genre = document
        .select(&selector(".manga-tags a")?)
        .map(jsoup_text)
        .collect::<Vec<_>>()
        .join(", ");
    let mut details = SManga {
        title: Some(jsoup_text(title)),
        thumbnail_url,
        description,
        genre: Some(genre),
        url: manga_url.to_owned(),
        initialized: true,
        ..SManga::default()
    };
    for item in document.select(&selector(".manga-meta-item")?) {
        let Some(label) = item
            .select(&selector(".meta-label")?)
            .next()
            .map(jsoup_text)
        else {
            continue;
        };
        let Some(value) = item
            .select(&selector(".meta-value")?)
            .next()
            .map(jsoup_text)
        else {
            continue;
        };
        match label.as_str() {
            "Status:" => details.status = parse_status(&value),
            "Autor:" => details.author = Some(value),
            "Artista:" => details.artist = Some(value),
            _ => {}
        }
    }
    Ok(details)
}

fn parse_chapters(element: ElementRef<'_>, now: i64) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = selector(".chapters-list .chapter-item")?;
    let number_selector = selector(".chapter-number")?;
    let link_selector = selector(".chapter-link")?;
    let date_selector = selector(".chapter-date")?;
    let mut chapters = Vec::new();
    for item in element.select(&item_selector) {
        let name = item
            .select(&number_selector)
            .next()
            .map_or_else(|| "Capítulo".to_owned(), jsoup_text);
        let Some(link) = item.select(&link_selector).next() else {
            continue;
        };
        let date = item.select(&date_selector).next().map(jsoup_text);
        chapters.push(SChapter {
            name,
            url: strip_domain(link.attr("href").unwrap_or_default()),
            date_upload: parse_relative_date(date.as_deref(), now),
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_relative_date(date: Option<&str>, now: i64) -> i64 {
    let Some(date) = date.filter(|date| !date.is_empty()) else {
        return 0;
    };
    let Some(number) = NUMBER_RE
        .as_ref()
        .and_then(|re| re.find(date))
        .and_then(|found| found.as_str().parse::<i64>().ok())
    else {
        return 0;
    };
    let Ok(base) = DateTime::<Utc>::from_timestamp_millis(now).ok_or(()) else {
        return 0;
    };
    let lower = date.to_lowercase();
    let shifted = if lower.contains("ano") {
        base.checked_sub_months(Months::new(u32::try_from(number * 12).unwrap_or(u32::MAX)))
    } else if lower.contains("mês") || lower.contains("meses") {
        base.checked_sub_months(Months::new(u32::try_from(number).unwrap_or(u32::MAX)))
    } else if lower.contains("semana") {
        base.checked_sub_days(Days::new(
            u64::try_from(number.saturating_mul(7)).unwrap_or(u64::MAX),
        ))
    } else if lower.contains("dia") {
        base.checked_sub_days(Days::new(u64::try_from(number).unwrap_or(u64::MAX)))
    } else if lower.contains("hora") {
        base.checked_sub_signed(TimeDelta::hours(number))
    } else if lower.contains("minuto") {
        base.checked_sub_signed(TimeDelta::minutes(number))
    } else {
        return 0;
    };
    shifted.map_or(0, |value| value.timestamp_millis())
}

#[async_trait]
impl Source for MangaLivreBlog {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Avaliação Mínima".to_owned(),
                values: option_labels(RATING_MINS),
                default: 0,
            },
            Filter::Select {
                name: "Ordenar por".to_owned(),
                values: option_labels(SORTS),
                default: 0,
            },
            Filter::Select {
                name: "Ordem".to_owned(),
                values: option_labels(ORDERS),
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
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/manga/page/{page}/?ordem=popular"))
            .await?;
        let mangas = cards(
            &document,
            ".manga-archive-grid article.home-manga-card",
            &base,
        )?;
        let has_next_page = document
            .select(&selector(".manga-archive-pagination a.next")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&format!("{BASE_URL}/?atualizacoes={page}"))
            .await?;
        let mangas = cards(
            &document,
            ".home-latest-grid article.home-manga-card",
            &base,
        )?;
        let has_next_page = document
            .select(&selector(".home-latest-pagination span.is-current + a")?)
            .next()
            .is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let (document, base) = self
            .get_doc(&Self::search_url(page, query, filters)?)
            .await?;
        Ok(MangasPage {
            mangas: search_cards(&document, &base)?,
            has_next_page: document
                .select(&selector("a.next.page-numbers")?)
                .next()
                .is_some(),
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let now = (self.now)();
        let (details, parsed_chapters, paging) = {
            let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
            let details = parse_details(&document, &base, &manga.url)?;
            if fetch_chapters {
                match document.select(&selector(".chapters-container")?).next() {
                    Some(container) => (
                        details,
                        parse_chapters(container, now)?,
                        Some(ChaptersPaging::from_container(container)),
                    ),
                    None => (details, Vec::new(), None),
                }
            } else {
                (details, chapters, None)
            }
        };
        let mut chapter_list = parsed_chapters;
        if let Some(paging) = paging {
            chapter_list.extend(self.fetch_extra_chapters(&paging, now).await?);
        }
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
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
        let (document, base) = self.get_doc(&Self::chapter_url(chapter)).await?;
        Ok(document
            .select(&selector(".chapter-image-container img")?)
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
    fn search_urls_use_the_blog_root_or_pesquisa() -> Result<(), SourceError> {
        assert_eq!(
            MangaLivreBlog::search_url(1, "love", &[])?,
            "https://mangalivre.blog/?s=love&rating_min=0&sort=title&order=asc"
        );
        assert_eq!(
            MangaLivreBlog::search_url(2, "love", &[])?,
            "https://mangalivre.blog/?s=love&rating_min=0&sort=title&order=asc&paged=2"
        );
        assert_eq!(
            MangaLivreBlog::search_url(1, "", &[])?,
            "https://mangalivre.blog/pesquisa?s=&rating_min=0&sort=title&order=asc"
        );
        Ok(())
    }

    #[test]
    fn filter_values_fall_back_to_their_defaults() {
        let change = FilterChange {
            position: 0,
            select_state: Some(5),
            ..FilterChange::default()
        };
        assert_eq!(
            select_value(&[change], RATING_POSITION, RATING_MINS, 0),
            "5"
        );
        assert_eq!(select_value(&[], SORT_POSITION, SORTS, 0), "title");
        assert_eq!(select_value(&[], ORDER_POSITION, ORDERS, 0), "asc");
    }

    #[test]
    fn relative_dates_step_back_from_now() {
        let now = 1_796_578_013_800;
        assert_eq!(
            parse_relative_date(Some("há 2 meses"), now),
            1_791_307_613_800
        );
        assert_eq!(
            parse_relative_date(Some("há 3 semanas"), now),
            1_794_763_613_800
        );
        assert_eq!(
            parse_relative_date(Some("há 1 dia"), now),
            1_796_491_613_800
        );
        assert_eq!(
            parse_relative_date(Some("há 2 horas"), now),
            1_796_570_813_800
        );
        assert_eq!(
            parse_relative_date(Some("há 5 minutos"), now),
            1_796_577_713_800
        );
        assert_eq!(parse_relative_date(Some("ontem"), now), 0);
        assert_eq!(parse_relative_date(None, now), 0);
    }

    #[test]
    fn thumbnail_urls_lose_the_small_suffix() {
        assert_eq!(
            clean_thumbnail_url("https://x/cover-150x150.webp"),
            "https://x/cover.webp"
        );
        assert_eq!(
            clean_thumbnail_url("https://x/cover.webp"),
            "https://x/cover.webp"
        );
    }
}
